//! The web UI and its REST API (`/cmd/<command>`), compatible with the
//! bundled `html/` front end and the Home Assistant custom component.
//!
//! With `Password` set, the UI shows a login form (cookie session); API
//! clients send the password in a `Password` header, and the page can be
//! opened with `?Password=...`.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, RawQuery, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use indexmap::IndexMap;
use log::{debug, error, info, warn};
use serde_json::{json, Value};
use tower_http::services::ServeDir;

use crate::config::{Config, ShutterConfig};
use crate::health::{Health, Probe};
use crate::receiver::UnknownRemotes;
use crate::rts::button_name;
use crate::scheduler::{Params, Schedule};
use crate::shutter::Shutter;
use crate::telemetry::{self, source, Kind, Val};
use crate::util::{int_of_float, parse_hex_id};

pub const SESSION_COOKIE: &str = "pi_somfy_session";

const COMMANDS: [&str; 19] = [
    "up",
    "down",
    "stop",
    "program",
    "press",
    "getConfig",
    "getStatus",
    "setPosition",
    "addSchedule",
    "editSchedule",
    "deleteSchedule",
    "addShutter",
    "editShutter",
    "deleteShutter",
    "setLocation",
    "getUnheardRemotes",
    "assignRemote",
    "unassignRemote",
    "setIntermediatePosition",
];

/// Read-only commands the web UI polls; every other command needs the
/// password, when one is configured.
const OPEN_COMMANDS: [&str; 2] = ["getConfig", "getUnheardRemotes"];

pub struct WebState {
    pub config: Arc<Config>,
    pub shutter: Arc<Shutter>,
    pub schedule: Arc<Schedule>,
    pub unknown_remotes: Option<UnknownRemotes>,
    pub html_dir: PathBuf,
    pub health: Arc<Health>,
    sessions: Mutex<HashSet<String>>,
}

fn error_json(message: &str) -> Value {
    json!({"status": "ERROR", "message": message})
}

fn ok() -> Value {
    json!({"status": "OK"})
}

impl WebState {
    pub fn new(
        config: Arc<Config>,
        shutter: Arc<Shutter>,
        schedule: Arc<Schedule>,
        unknown_remotes: Option<UnknownRemotes>,
        html_dir: PathBuf,
    ) -> Self {
        Self {
            config,
            shutter,
            schedule,
            unknown_remotes,
            html_dir,
            health: Arc::new(Health::new()),
            sessions: Mutex::new(HashSet::new()),
        }
    }

    /// Report this health state on the probe endpoints.
    pub fn with_health(mut self, health: Arc<Health>) -> Self {
        self.health = health;
        self
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn has_session(&self, headers: &HeaderMap) -> bool {
        let sessions = self.sessions();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .any(|(name, value)| name == SESSION_COOKIE && sessions.contains(value))
    }

    /// `query`: check the `Password` URL parameter instead of the header.
    pub fn validate_password(&self, headers: &HeaderMap, query: Option<&Params>) -> bool {
        let password = &self.config.settings.password;
        if password.is_empty() || self.has_session(headers) {
            return true;
        }
        let given = match query {
            Some(params) => params.get("Password").map(str::to_string),
            None => headers.get("Password").and_then(|v| v.to_str().ok()).map(str::to_string),
        };
        if given.as_deref() != Some(password.as_str()) {
            debug!("received invalid password");
            return false;
        }
        true
    }

    fn new_session(&self) -> String {
        let token: String = rand::random::<[u8; 32]>().iter().map(|b| format!("{b:02x}")).collect();
        self.sessions().insert(token.clone());
        token
    }

    /// Run one API command (blocking: shutter moves can take a while).
    pub fn dispatch(&self, command: &str, p: &Params) -> Result<Value> {
        match command {
            "up" => self.shutter_action(p, "rise", |s, id| s.rise(id)),
            "down" => self.shutter_action(p, "lower", |s, id| s.lower(id)),
            "stop" => self.shutter_action(p, "stop", |s, id| s.stop(id)),
            "program" => self.shutter_action(p, "program", |s, id| s.program(id)),
            "press" => {
                let id = p.get_str("shutter");
                let buttons = p.get_int("buttons");
                let long_press = p.get("longPress") == Some("true");
                debug!("{} press buttons: \"{buttons}\" shutter \"{id}\"", if long_press { "long" } else { "short" });
                if !self.config.has_shutter(&id) {
                    return Ok(error_json("Shutter does not exist"));
                }
                self.shutter.press_buttons(&id, (buttons & 0xF) as u8, long_press)?;
                Ok(ok())
            }
            "setLocation" => {
                let (lat, lng) = (p.get_str("lat"), p.get_str("lng"));
                debug!("set Location: {lat} / {lng}");
                let (Ok(lat), Ok(lng)) = (lat.trim().parse::<f64>(), lng.trim().parse::<f64>()) else {
                    return Ok(error_json("Latitude and longitude must be numbers"));
                };
                self.config.set_location(lat, lng);
                self.schedule.set_update_time();
                Ok(ok())
            }
            "addShutter" => self.add_shutter(p),
            "editShutter" => self.edit_shutter(p),
            "deleteShutter" => self.delete_shutter(p),
            "addSchedule" => {
                debug!("create new schedule");
                self.schedule.add_schedule(p)
            }
            "editSchedule" => {
                let id = p.get_str("id");
                debug!("change schedule: {id}");
                self.schedule.edit_schedule(&id, p)
            }
            "deleteSchedule" => {
                let id = p.get_str("id");
                debug!("delete schedule: {id}");
                Ok(self.schedule.delete_schedule(&id))
            }
            "getConfig" => Ok(self.get_config()),
            "getUnheardRemotes" => Ok(self.get_unheard_remotes()),
            "assignRemote" => self.assign_remote(p),
            "unassignRemote" => self.unassign_remote(p),
            "setIntermediatePosition" => self.set_intermediate_position(p),
            "getStatus" => Ok(self.get_status()),
            "setPosition" => {
                let id = p.get_str("shutter");
                let position = p.get_int("position");
                debug!("setPosition shutter \"{id}\" to {position}");
                if !self.config.has_shutter(&id) {
                    return Ok(error_json("Shutter does not exist"));
                }
                if !(0..=100).contains(&position) {
                    return Ok(error_json("Position must be between 0 and 100"));
                }
                self.shutter.move_to(&id, position as i32)?;
                Ok(ok())
            }
            other => Err(anyhow!("Unknown Command: {other}")),
        }
    }

    fn shutter_action(
        &self,
        p: &Params,
        verb: &str,
        action: impl FnOnce(&Arc<Shutter>, &str) -> Result<()>,
    ) -> Result<Value> {
        let id = p.get_str("shutter");
        debug!("{verb} shutter \"{id}\"");
        if !self.config.has_shutter(&id) {
            return Ok(error_json("Shutter does not exist"));
        }
        action(&self.shutter, &id)?;
        Ok(ok())
    }

    fn add_shutter(&self, p: &Params) -> Result<Value> {
        let name = p.get_str("name");
        let duration = p.get_str("duration");
        debug!("add shutter: {name}");
        if self.config.data().shutters_by_name.contains_key(&name) {
            return Ok(error_json("Name is not unique"));
        }
        if name.contains(',') {
            return Ok(error_json("New name can not contain SPACES or COMMAS"));
        }
        let Some(seconds) = int_of_float(&duration) else {
            return Ok(error_json("seconds must be a number (may contain decimals)"));
        };
        let base = parse_hex_id(&self.config.settings.rts_address)
            .ok_or_else(|| anyhow!("invalid RTS_Address {}", self.config.settings.rts_address))?;
        let id = {
            let data = self.config.data();
            let used: HashSet<u32> = data.shutters.keys().filter_map(|k| parse_hex_id(k)).collect();
            let mut candidate = base + 1;
            while used.contains(&candidate) {
                candidate += 1;
            }
            format!("0x{candidate:02x}")
        };
        debug!("got a new shutter id: {id}");
        self.config.write_value("Shutters", &id, &format!("{name},True,{duration}"));
        self.config.write_value("ShutterRollingCodes", &id, "1");
        self.config.write_value("ShutterIntermediatePositions", &id, "None");
        let mut data = self.config.data_mut();
        data.shutters_by_name.insert(name.clone(), id.clone());
        data.shutters.insert(
            id.clone(),
            ShutterConfig {
                name,
                code: 1,
                duration,
                duration_down: seconds,
                duration_up: seconds,
                intermediate_position: None,
            },
        );
        Ok(json!({"status": "OK", "id": id}))
    }

    fn edit_shutter(&self, p: &Params) -> Result<Value> {
        let id = p.get_str("id");
        let name = p.get_str("name");
        let duration = p.get_str("duration");
        debug!("edit shutter: {id} / {name}");
        let mut data = self.config.data_mut();
        let Some(current) = data.shutters.get(&id).cloned() else {
            return Ok(error_json("Shutter does not exist"));
        };
        let seconds = int_of_float(&duration);
        if name == current.name && seconds == Some(current.duration_down) {
            return Ok(json!({"status": "OK", "nameChanged": false})); // nothing changed
        }
        if name != current.name && data.shutters_by_name.contains_key(&name) {
            return Ok(error_json("Name is not unique"));
        }
        if name.contains(',') {
            return Ok(error_json("New name can not contain COMMAS"));
        }
        let Some(seconds) = seconds else {
            return Ok(error_json("seconds must be a number (may contain decimals)"));
        };
        let name_changed = name != current.name;
        self.config.write_value("Shutters", &id, &format!("{name},True,{duration}"));
        data.shutters_by_name.shift_remove(&current.name);
        data.shutters_by_name.insert(name.clone(), id.clone());
        let s = data.shutters.get_mut(&id).expect("checked above");
        s.name = name;
        s.duration = duration;
        s.duration_down = seconds;
        s.duration_up = seconds;
        Ok(json!({"status": "OK", "nameChanged": name_changed}))
    }

    fn delete_shutter(&self, p: &Params) -> Result<Value> {
        let id = p.get_str("id");
        debug!("delete shutter: {id}");
        let mut data = self.config.data_mut();
        let Some(current) = data.shutters.get(&id).cloned() else {
            return Ok(error_json("Shutter does not exist"));
        };
        self.config.write_value("Shutters", &id, &format!("{},False,{}", current.name, current.duration));
        data.shutters_by_name.shift_remove(&current.name);
        data.shutters.shift_remove(&id);
        Ok(ok())
    }

    pub fn get_config(&self) -> Value {
        let data = self.config.data().clone();
        let mut shutters = serde_json::Map::new();
        let mut durations = serde_json::Map::new();
        let mut movement_states = serde_json::Map::new();
        let mut positions = serde_json::Map::new();
        let mut intermediate = serde_json::Map::new();
        for (id, s) in &data.shutters {
            shutters.insert(id.clone(), json!(s.name));
            durations.insert(id.clone(), json!(s.duration_down));
            movement_states.insert(id.clone(), json!(self.shutter.get_movement_state(id).map(|m| m.as_str())));
            positions.insert(id.clone(), json!(self.shutter.get_display_position(id)));
            intermediate.insert(id.clone(), json!(s.intermediate_position));
        }
        let obj = json!({
            "Latitude": data.latitude,
            "Longitude": data.longitude,
            "Shutters": shutters,
            "ShutterDurations": durations,
            "Schedule": self.schedule.get_schedule_as_dict(),
            "PhysicalRemotes": data.physical_remotes,
            "MovementStates": movement_states,
            "Positions": positions,
            "ShutterIntermediatePositions": intermediate,
        });
        debug!("getConfig called, sending: {obj}");
        obj
    }

    fn get_unheard_remotes(&self) -> Value {
        // Oldest to newest; keep only the most recent press per address.
        let mut remotes: IndexMap<String, Value> = IndexMap::new();
        if let Some(queue) = &self.unknown_remotes {
            for r in queue.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                remotes.insert(
                    r.address.clone(),
                    json!({
                        "address": r.address,
                        "button": r.button,
                        "buttonName": button_name(r.button),
                        "rollingCode": r.rolling_code,
                    }),
                );
            }
        }
        json!({"status": "OK", "remotes": remotes.into_values().collect::<Vec<_>>()})
    }

    fn assign_remote(&self, p: &Params) -> Result<Value> {
        let address = p.get_str("address").trim().to_lowercase();
        let shutter_ids = p.get_all("shutterIds[]");
        if address.is_empty() {
            return Ok(error_json("Address is required"));
        }
        if shutter_ids.is_empty() {
            return Ok(error_json("Select at least one shutter"));
        }
        let unknown: Vec<String> = {
            let data = self.config.data();
            shutter_ids.iter().filter(|s| !data.shutters.contains_key(*s)).cloned().collect()
        };
        if !unknown.is_empty() {
            return Ok(error_json(&format!("Unknown shutter(s): {}", unknown.join(", "))));
        }
        self.config.write_value("PhysicalRemotes", &address, &shutter_ids.join(","));
        self.config.data_mut().physical_remotes.insert(address, shutter_ids);
        Ok(ok())
    }

    fn unassign_remote(&self, p: &Params) -> Result<Value> {
        let address = p.get_str("address").trim().to_lowercase();
        if !self.config.data().physical_remotes.contains_key(&address) {
            return Ok(error_json("Remote is not assigned"));
        }
        if !self.config.remove_value("PhysicalRemotes", &address) {
            return Ok(error_json("Failed to update config file"));
        }
        self.config.data_mut().physical_remotes.shift_remove(&address);
        Ok(ok())
    }

    fn set_intermediate_position(&self, p: &Params) -> Result<Value> {
        let id = p.get_str("shutter");
        if !self.config.has_shutter(&id) {
            return Ok(error_json("Shutter does not exist"));
        }
        let raw = p.get_str("position");
        let raw = raw.trim();
        let position = if raw.is_empty() {
            None
        } else {
            match raw.parse::<i32>() {
                Err(_) => return Ok(error_json("Position must be a whole number between 0 and 100")),
                Ok(v) if !(0..=100).contains(&v) => return Ok(error_json("Position must be between 0 and 100")),
                Ok(v) => Some(v),
            }
        };
        let text = position.map(|v| v.to_string()).unwrap_or_else(|| "None".into());
        self.config.write_value("ShutterIntermediatePositions", &id, &text);
        if let Some(s) = self.config.data_mut().shutters.get_mut(&id) {
            s.intermediate_position = position;
        }
        Ok(json!({"status": "OK", "intermediatePosition": position}))
    }

    pub fn get_status(&self) -> Value {
        let shutters_cfg = self.config.data().shutters.clone();
        let mut shutters = serde_json::Map::new();
        for (id, s) in &shutters_cfg {
            shutters.insert(
                id.clone(),
                json!({
                    "name": s.name,
                    "position": self.shutter.get_display_position(id),
                    "durationUp": s.duration_up,
                    "durationDown": s.duration_down,
                    "movementState": self.shutter.get_movement_state(id).map(|m| m.as_str()),
                }),
            );
        }
        json!({"status": "OK", "shutters": shutters})
    }
}

async fn no_cache(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-store, must-revalidate, public, max-age=0"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::EXPIRES, HeaderValue::from_static("0"));
    response
}

async fn html_file(path: PathBuf, status: StatusCode) -> Response {
    match tokio::fs::read(&path).await {
        Ok(bytes) => (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], bytes).into_response(),
        Err(e) => {
            error!("cannot read {}: {e}", path.display());
            (StatusCode::NOT_FOUND, "Not Found").into_response()
        }
    }
}

fn redirect(location: &str) -> Response {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, location)
        .body(Body::empty())
        .expect("valid response")
}

async fn main_page(
    State(st): State<Arc<WebState>>,
    headers: HeaderMap,
    uri: Uri,
    RawQuery(query): RawQuery,
) -> Response {
    let params = Params::parse(query.as_deref().unwrap_or(""), &[]);
    if !st.validate_password(&headers, Some(&params)) {
        return html_file(st.html_dir.join("error.html"), StatusCode::UNAUTHORIZED).await;
        // login form
    }
    debug!("{uri}");
    html_file(st.html_dir.join("index.html"), StatusCode::OK).await
}

async fn login(State(st): State<Arc<WebState>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, body: Bytes) -> Response {
    // Relative redirects keep a path prefix such as Home Assistant ingress.
    let params = Params::parse("", &body);
    let password = &st.config.settings.password;
    if !password.is_empty() && params.get("password") != Some(password.as_str()) {
        warn!("Web login failed from {}", addr.ip());
        return redirect("./?failed");
    }
    let token = st.new_session();
    let mut response = redirect("./");
    let cookie = format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict");
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

/// API commands that operate a shutter (counted as `somfy.commands`).
const SHUTTER_COMMANDS: [&str; 6] = ["up", "down", "stop", "program", "press", "setPosition"];

async fn command(
    state: State<Arc<WebState>>,
    Path(command): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    query: RawQuery,
    body: Bytes,
) -> Response {
    let known = COMMANDS.contains(&command.as_str());
    let response = command_inner(state, command.clone(), method, uri, headers, query, body).await;
    // Unknown names are not used as attribute values (unbounded cardinality).
    telemetry::record_http(if known { &command } else { "unknown" }, response.status().as_u16());
    response
}

async fn command_inner(
    State(st): State<Arc<WebState>>,
    command: String,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    debug!("{uri} ( {method} ): command={command}");
    if !COMMANDS.contains(&command.as_str()) {
        warn!("UNKNOWN COMMAND {command}");
        return (StatusCode::BAD_REQUEST, format!("Error: Unknown Command: {command}")).into_response();
    }
    let is_form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.starts_with("application/x-www-form-urlencoded"))
        .unwrap_or(false);
    let params = Params::parse(query.as_deref().unwrap_or(""), if is_form { &body } else { &[] });
    if !OPEN_COMMANDS.contains(&command.as_str()) && !st.validate_password(&headers, None) {
        return json_response(&error_json("Invalid password. Reload the page to log in."));
    }
    info!("processing Command \"{command}\" with parameters: {:?}", params.0);
    let st2 = st.clone();
    let cmd = command.clone();
    let span_name = format!("{method} /cmd/{command}");
    let path = uri.path().to_string();
    let run = move || {
        let attrs = [
            ("http.request.method", Val::from(method.as_str())),
            ("url.path", Val::from(&path)),
            ("somfy.command", Val::from(&cmd)),
            ("shutter.id", Val::from(params.get("shutter").unwrap_or_default())),
        ];
        let result = telemetry::span(span_name, Kind::Server, &attrs, || st2.dispatch(&cmd, &params));
        if SHUTTER_COMMANDS.contains(&cmd.as_str()) {
            telemetry::record_command(source::WEB, &cmd, result.is_ok());
        }
        result
    };
    match tokio::task::spawn_blocking(run).await {
        Ok(Ok(value)) => json_response(&value),
        Ok(Err(e)) => {
            error!("Error in Process Command: {command}: {e:#}");
            (StatusCode::BAD_REQUEST, "Error: Exception occurred").into_response()
        }
        Err(e) => {
            error!("Error in Process Command: {command}: {e}");
            (StatusCode::BAD_REQUEST, "Error: Exception occurred").into_response()
        }
    }
}

fn json_response(value: &Value) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], value.to_string()).into_response()
}

/// 200 or 503 with the JSON report. Open without password: the report holds
/// no configuration, only component states.
pub fn probe_response(health: &Health, probe: Probe) -> Response {
    let (ok, body) = health.check(probe);
    if !ok {
        debug!("{} failed: {body}", probe.path());
    }
    let status = if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

async fn startupz(State(st): State<Arc<WebState>>) -> Response {
    probe_response(&st.health, Probe::Startup)
}

async fn livez(State(st): State<Arc<WebState>>) -> Response {
    probe_response(&st.health, Probe::Live)
}

async fn readyz(State(st): State<Arc<WebState>>) -> Response {
    probe_response(&st.health, Probe::Ready)
}

pub fn router(state: Arc<WebState>) -> Router {
    let static_files = ServeDir::new(&state.html_dir).append_index_html_on_directories(false);
    Router::new()
        .route("/", get(main_page))
        .route("/login", post(login))
        .route("/startupz", get(startupz))
        .route("/livez", get(livez))
        .route("/healthz", get(livez))
        .route("/readyz", get(readyz))
        .route("/cmd/{command}", get(command).post(command))
        .fallback_service(static_files)
        .layer(axum::middleware::map_response(no_cache))
        .with_state(state)
}

/// Serve until `shutdown` resolves.
pub async fn serve(
    state: Arc<WebState>,
    port: u16,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    info!("Starting WebServer on Port {port}");
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| anyhow!("cannot listen on port {port}: {e}"))?;
    // Bound: start-up is complete (the services were started before).
    state.health.mark_started();
    info!("Start-up complete");
    axum::serve(listener, router(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await?;
    info!("Stopping WebServer");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shutter::tests::{fixture, Fixture, SID};

    fn state(f: &Fixture) -> WebState {
        let schedule = Arc::new(Schedule::new(f.config.clone()));
        WebState::new(f.config.clone(), f.shutter.clone(), schedule, None, PathBuf::from("html"))
    }

    fn params(pairs: &[(&str, &str)]) -> Params {
        Params(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    #[test]
    fn shutter_commands() {
        let f = fixture(Some(50), None, 1, false);
        let st = state(&f);
        assert_eq!(st.dispatch("up", &params(&[("shutter", SID)])).unwrap(), ok());
        assert_eq!(st.dispatch("up", &params(&[("shutter", "0x1")])).unwrap()["status"], "ERROR");
        assert_eq!(
            st.dispatch("setPosition", &params(&[("shutter", SID), ("position", "120")])).unwrap()["status"],
            "ERROR"
        );
        assert_eq!(f.sent.lock().unwrap().len(), 1);
        let status = st.get_status();
        assert_eq!(status["shutters"][SID]["movementState"], "opening");
    }

    #[test]
    fn add_edit_delete_shutter() {
        let f = fixture(None, None, 1, false);
        let st = state(&f);
        let r = st.dispatch("addShutter", &params(&[("name", "Office"), ("duration", "12.5")])).unwrap();
        assert_eq!(r, json!({"status": "OK", "id": "0x279622"})); // 0x279621 is taken
        assert_eq!(
            st.dispatch("addShutter", &params(&[("name", "Office"), ("duration", "5")])).unwrap()["message"],
            "Name is not unique"
        );
        assert_eq!(
            st.dispatch("addShutter", &params(&[("name", "A,B"), ("duration", "5")])).unwrap()["status"],
            "ERROR"
        );
        assert_eq!(
            st.dispatch("addShutter", &params(&[("name", "X"), ("duration", "abc")])).unwrap()["status"],
            "ERROR"
        );

        let r =
            st.dispatch("editShutter", &params(&[("id", "0x279622"), ("name", "Office"), ("duration", "12")])).unwrap();
        assert_eq!(r, json!({"status": "OK", "nameChanged": false}));
        let r =
            st.dispatch("editShutter", &params(&[("id", "0x279622"), ("name", "Study"), ("duration", "15")])).unwrap();
        assert_eq!(r, json!({"status": "OK", "nameChanged": true}));

        let config = st.get_config();
        assert_eq!(config["Shutters"]["0x279622"], "Study");
        assert_eq!(config["ShutterDurations"]["0x279622"], 15);

        assert_eq!(st.dispatch("deleteShutter", &params(&[("id", "0x279622")])).unwrap(), ok());
        let reloaded = Config::load(f.config.path()).unwrap();
        assert!(!reloaded.data().shutters.contains_key("0x279622"));
        assert!(std::fs::read_to_string(f.config.path()).unwrap().contains("0x279622 = Study,False,15"));
    }

    #[test]
    fn remotes_and_intermediate_positions() {
        let f = fixture(None, None, 1, false);
        let st = state(&f);
        let r = st.dispatch("assignRemote", &params(&[("address", " 0x27ABCD "), ("shutterIds[]", SID)])).unwrap();
        assert_eq!(r, ok());
        assert_eq!(st.get_config()["PhysicalRemotes"]["0x27abcd"], json!([SID]));
        assert_eq!(
            st.dispatch("assignRemote", &params(&[("address", "0x1"), ("shutterIds[]", "0x9")])).unwrap()["status"],
            "ERROR"
        );
        assert_eq!(st.dispatch("unassignRemote", &params(&[("address", "0x27abcd")])).unwrap(), ok());
        assert_eq!(st.dispatch("unassignRemote", &params(&[("address", "0x27abcd")])).unwrap()["status"], "ERROR");

        let r = st.dispatch("setIntermediatePosition", &params(&[("shutter", SID), ("position", "35")])).unwrap();
        assert_eq!(r, json!({"status": "OK", "intermediatePosition": 35}));
        let r = st.dispatch("setIntermediatePosition", &params(&[("shutter", SID), ("position", "")])).unwrap();
        assert_eq!(r, json!({"status": "OK", "intermediatePosition": null}));
        assert_eq!(
            st.dispatch("setIntermediatePosition", &params(&[("shutter", SID), ("position", "x")])).unwrap()["status"],
            "ERROR"
        );
    }

    #[test]
    fn probes_report_503_until_ready() {
        let health = Health::new();
        health.register("MQTT", std::time::Duration::from_secs(60), true);
        assert_eq!(probe_response(&health, Probe::Startup).status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(probe_response(&health, Probe::Live).status(), StatusCode::OK);
        health.mark_started();
        assert_eq!(probe_response(&health, Probe::Startup).status(), StatusCode::OK);
        assert_eq!(probe_response(&health, Probe::Ready).status(), StatusCode::SERVICE_UNAVAILABLE);
        health.set_ready("MQTT", true, "connected");
        assert_eq!(probe_response(&health, Probe::Ready).status(), StatusCode::OK);
    }

    #[test]
    fn password_checks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.conf");
        std::fs::write(&path, "[General]\nPassword = s3cret\n").unwrap();
        let config = Arc::new(Config::load(&path).unwrap());
        let f = fixture(None, None, 1, false);
        let st =
            WebState::new(config.clone(), f.shutter.clone(), Arc::new(Schedule::new(config)), None, PathBuf::new());
        let mut headers = HeaderMap::new();
        assert!(!st.validate_password(&headers, None));
        headers.insert("Password", HeaderValue::from_static("s3cret"));
        assert!(st.validate_password(&headers, None));
        assert!(st.validate_password(&HeaderMap::new(), Some(&params(&[("Password", "s3cret")]))));
        let token = st.new_session();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&format!("a=b; {SESSION_COOKIE}={token}")).unwrap());
        assert!(st.validate_password(&headers, None));
    }
}
