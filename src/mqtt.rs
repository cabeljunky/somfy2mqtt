//! MQTT bridge with Home Assistant discovery.
//!
//! Topics (unchanged from the Python version):
//!
//! * `somfy/<id>/command` ← `OPEN` / `CLOSE` / `STOP`
//! * `somfy/<id>/set_position` ← 0-100
//! * `somfy/<id>/position` → 0-100 (retained)
//! * `somfy/<id>/state` → `open` / `closed` / `opening` / `closing` / `stopped` (retained)
//! * `somfy/bridge/availability` → `online` / `offline` (retained, LWT)
//! * `homeassistant/cover/<bridge>_<id>/config` and
//!   `homeassistant/binary_sensor/<bridge>/connectivity/config` (discovery,
//!   after the rules of Home Assistant 2026.12: ADR-28)
//! * `homeassistant/status` ← `online`: Home Assistant (re)started, so the
//!   discovery and the states are published again

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use log::{error, info};
use rumqttc::{Client, ConnectReturnCode, Connection, Event, LastWill, MqttOptions, Packet, QoS, RecvTimeoutError};
use serde_json::{json, Value};

use crate::config::Config;
use crate::health::Health;
use crate::shutdown::Shutdown;
use crate::shutter::Shutter;
use crate::telemetry::{self, source, Kind, Val};
use crate::util::{local_ip, slugify, title_case};

pub const TOPIC_PREFIX: &str = "somfy";
pub const AVAILABILITY_TOPIC: &str = "somfy/bridge/availability";
/// The birth and last will of Home Assistant.
pub const HA_STATUS_TOPIC: &str = "homeassistant/status";

/// Where the discovery comes from: recommended by Home Assistant.
fn origin() -> Value {
    json!({
        "name": "somfy2mqtt",
        "sw_version": env!("CARGO_PKG_VERSION"),
        "support_url": "https://github.com/cabeljunky/somfy2mqtt"
    })
}

fn availability() -> Value {
    json!([{
        "topic": AVAILABILITY_TOPIC,
        "payload_available": "online",
        "payload_not_available": "offline"
    }])
}

/// Home Assistant discovery for one cover.
pub fn cover_discovery(
    shutter_name: &str,
    shutter_id: &str,
    bridge_id: &str,
    web_url: Option<&str>,
) -> (String, Value) {
    let display_name = title_case(&shutter_name.replace('_', " "));
    let unique_id = format!("{bridge_id}_{shutter_id}");
    let topic = format!("homeassistant/cover/{unique_id}/config");
    let mut payload = json!({
        // the main feature of its device: the friendly name is the device's,
        // "Somfy Living Room", not "Somfy Living Room Living Room"
        "name": null,
        "default_entity_id": format!("cover.{}", slugify(shutter_name)),
        "unique_id": unique_id,
        "device_class": "shutter",
        "command_topic": format!("{TOPIC_PREFIX}/{shutter_id}/command"),
        "set_position_topic": format!("{TOPIC_PREFIX}/{shutter_id}/set_position"),
        "position_topic": format!("{TOPIC_PREFIX}/{shutter_id}/position"),
        "state_topic": format!("{TOPIC_PREFIX}/{shutter_id}/state"),
        "payload_open": "OPEN",
        "payload_close": "CLOSE",
        "payload_stop": "STOP",
        "state_open": "open",
        "state_opening": "opening",
        "state_closing": "closing",
        "state_closed": "closed",
        "state_stopped": "stopped",
        "position_open": 100,
        "position_closed": 0,
        "availability": availability(),
        "origin": origin(),
        "device": {
            "identifiers": [unique_id],
            "name": format!("Somfy {display_name}"),
            "model": "RTS Shutter",
            "manufacturer": "Somfy",
            "via_device": bridge_id
        }
    });
    if let Some(url) = web_url {
        payload["device"]["configuration_url"] = json!(url);
    }
    (topic, payload)
}

/// Home Assistant discovery for the bridge itself (a connectivity sensor the
/// covers link to via `via_device`).
pub fn bridge_discovery(bridge_id: &str, web_url: Option<&str>) -> (String, Value) {
    let topic = format!("homeassistant/binary_sensor/{bridge_id}/connectivity/config");
    let mut payload = json!({
        "name": "Connectivity",
        "default_entity_id": format!("binary_sensor.{bridge_id}_connectivity"),
        "unique_id": format!("{bridge_id}_connectivity"),
        "device_class": "connectivity",
        "entity_category": "diagnostic",
        "state_topic": AVAILABILITY_TOPIC,
        "payload_on": "online",
        "payload_off": "offline",
        // no availability: on the same topic it made the sensor unavailable
        // instead of off, so it never showed the bridge offline
        "origin": origin(),
        "device": {
            "identifiers": [bridge_id],
            "name": "Pi-Somfy Bridge",
            "model": "Pi-Somfy RTS Gateway",
            "manufacturer": "Nickduino"
        }
    });
    if let Some(url) = web_url {
        payload["device"]["configuration_url"] = json!(url);
    }
    (topic, payload)
}

/// The retained state published for a settled position.
pub fn state_for_position(level: i32) -> &'static str {
    if level >= 100 {
        "open"
    } else if level <= 0 {
        "closed"
    } else {
        "stopped"
    }
}

fn publish(client: &Client, topic: &str, payload: impl Into<String>) {
    let payload = payload.into();
    info!("MQTT publish: {topic} = {payload}");
    if let Err(e) = client.try_publish(topic, QoS::AtMostOnce, true, payload) {
        error!("MQTT publish to {topic} failed: {e}");
    }
}

fn publish_position(client: &Client, shutter_id: &str, level: i32) {
    info!("Shutter {shutter_id} position changed to {level}");
    publish(client, &format!("{TOPIC_PREFIX}/{shutter_id}/position"), level.to_string());
    publish(client, &format!("{TOPIC_PREFIX}/{shutter_id}/state"), state_for_position(level));
}

/// Health component name. The network loop wakes every second; a failed
/// connect waits up to 10 s.
pub const HEALTH_NAME: &str = "MQTT";
const MAX_SILENCE: Duration = Duration::from_secs(60);

pub struct Mqtt {
    config: Arc<Config>,
    shutter: Arc<Shutter>,
    shutdown: Arc<Shutdown>,
    health: Arc<Health>,
    bridge_id: String,
    web_url: Option<String>,
    connected: Arc<AtomicBool>,
}

impl Mqtt {
    pub fn new(config: Arc<Config>, shutter: Arc<Shutter>, shutdown: Arc<Shutdown>, health: Arc<Health>) -> Mqtt {
        // Required for readiness: the bridge is useless without the broker.
        health.register(HEALTH_NAME, MAX_SILENCE, true);
        let bridge_id = slugify(&config.settings.mqtt_client_id);
        let web_url = local_ip().map(|ip| format!("http://{ip}:{}", config.settings.http_port));
        Mqtt { config, shutter, shutdown, health, bridge_id, web_url, connected: Arc::new(AtomicBool::new(false)) }
    }

    pub fn start(self) -> std::io::Result<JoinHandle<()>> {
        std::thread::Builder::new().name("MQTT".into()).spawn(move || self.run())
    }

    fn on_connect(&self, client: &Client) {
        info!("Connected to MQTT");
        self.connected.store(true, Ordering::SeqCst);
        let s = &self.config.settings;
        self.health.set_ready(HEALTH_NAME, true, format!("connected to {}:{}", s.mqtt_server, s.mqtt_port));
        let shutters = self.config.data().shutters_by_id();
        for (name, id) in &shutters {
            info!("Subscribing: {name}");
            for topic in [format!("{TOPIC_PREFIX}/{id}/command"), format!("{TOPIC_PREFIX}/{id}/set_position")] {
                if let Err(e) = client.try_subscribe(topic, QoS::AtMostOnce) {
                    error!("MQTT subscribe failed: {e}");
                }
            }
        }

        if self.config.settings.enable_discovery {
            if let Err(e) = client.try_subscribe(HA_STATUS_TOPIC, QoS::AtMostOnce) {
                error!("MQTT subscribe failed: {e}");
            }
            // Clear old-format entries to prevent duplicate entities.
            for (_, id) in &shutters {
                publish(client, &format!("homeassistant/cover/{id}/config"), "");
            }
        }
        self.announce(client);
    }

    /// The discovery, then the states: after a connect, and when Home
    /// Assistant (re)starts.
    fn announce(&self, client: &Client) {
        let shutters = self.config.data().shutters_by_id();
        if self.config.settings.enable_discovery {
            info!("Publishing Home Assistant MQTT discovery");
            let (topic, payload) = bridge_discovery(&self.bridge_id, self.web_url.as_deref());
            publish(client, &topic, payload.to_string());
            for (name, id) in &shutters {
                let (topic, payload) = cover_discovery(name, id, &self.bridge_id, self.web_url.as_deref());
                publish(client, &topic, payload.to_string());
            }
        }
        publish(client, AVAILABILITY_TOPIC, "online");
        for (_, id) in &shutters {
            if let Some(position) = self.shutter.get_position(id) {
                publish_position(client, id, position);
            }
        }
    }

    fn on_message(&self, topic: &str, payload: &[u8]) {
        let msg = String::from_utf8_lossy(payload).to_string();
        info!("MQTT received: {topic} = {msg}");
        let parts: Vec<&str> = topic.split('/').collect();
        if parts.len() != 3 || parts[0] != TOPIC_PREFIX {
            error!("Unexpected topic format: {topic}");
            return;
        }
        let (shutter_id, action) = (parts[1].to_string(), parts[2]);
        telemetry::record_mqtt(if matches!(action, "command" | "set_position") { action } else { "unknown" });
        let id = shutter_id.clone();
        let shutter = self.shutter.clone();
        let command: Box<dyn FnOnce() -> anyhow::Result<()> + Send> = match (action, msg.as_str()) {
            ("command", "OPEN") => Box::new(move || shutter.rise(&shutter_id)),
            ("command", "CLOSE") => Box::new(move || shutter.lower(&shutter_id)),
            ("command", "STOP") => Box::new(move || shutter.stop(&shutter_id)),
            ("command", other) => {
                error!("Unknown command payload: {other}");
                return;
            }
            ("set_position", value) => match value.trim().parse::<i32>() {
                Ok(target) => Box::new(move || shutter.move_to(&shutter_id, target)),
                Err(e) => {
                    error!("Exception in receiveMessageFromMQTT: {e}");
                    return;
                }
            },
            _ => {
                error!("Unknown topic action: {topic}");
                return;
            }
        };
        // Partial moves block for the travel time: run them off the network
        // loop so keep-alives continue.
        let topic = topic.to_string();
        let name = if action == "set_position" { "set_position".to_string() } else { msg.to_lowercase() };
        let spawned = std::thread::Builder::new().name("MQTT-command".into()).spawn(move || {
            let attrs = [
                ("messaging.system", Val::from("mqtt")),
                ("messaging.destination.name", Val::from(&topic)),
                ("shutter.id", Val::from(&id)),
            ];
            let result = telemetry::span(format!("mqtt {name}"), Kind::Consumer, &attrs, command);
            telemetry::record_command(source::MQTT, &name, result.is_ok());
            if let Err(e) = result {
                error!("Exception in receiveMessageFromMQTT: {e:#}");
            }
        });
        if let Err(e) = spawned {
            error!("cannot start command thread: {e}");
        }
    }

    fn run(self) {
        info!("Starting MQTT thread");
        let s = &self.config.settings;
        let mut options = MqttOptions::new(s.mqtt_client_id.clone(), s.mqtt_server.clone(), s.mqtt_port);
        options.set_keep_alive(Duration::from_secs(60));
        options.set_max_packet_size(256 * 1024, 256 * 1024);
        if !s.mqtt_password.trim().is_empty() {
            options.set_credentials(s.mqtt_user.clone(), s.mqtt_password.clone());
        }
        // The broker publishes "offline" on an unexpected disconnect.
        options.set_last_will(LastWill::new(AVAILABILITY_TOPIC, "offline", QoS::AtMostOnce, true));
        let (client, connection) = Client::new(options, 1000);

        let c = client.clone();
        self.shutter.register_callback(Box::new(move |id, level| publish_position(&c, id, level)));
        let c = client.clone();
        self.shutter.register_movement_callback(Box::new(move |id, state| {
            info!("Shutter {id} movement state: {}", state.as_str());
            publish(&c, &format!("{TOPIC_PREFIX}/{id}/state"), state.as_str());
        }));

        info!("Connecting to MQTT broker at {}:{}", s.mqtt_server, s.mqtt_port);
        let mut connection = connection;
        let mut attempts = 0u64;
        while !self.shutdown.is_set() {
            self.health.beat(HEALTH_NAME);
            match connection.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(Event::Incoming(Packet::ConnAck(ack)))) => {
                    if ack.code == ConnectReturnCode::Success {
                        attempts = 0;
                        self.on_connect(&client);
                    } else {
                        error!("MQTT connection failed (rc={:?})", ack.code);
                        self.connected.store(false, Ordering::SeqCst);
                        self.health.set_ready(HEALTH_NAME, false, format!("connection refused: {:?}", ack.code));
                    }
                }
                Ok(Ok(Event::Incoming(Packet::Publish(p)))) if p.topic == HA_STATUS_TOPIC => {
                    if ha_started(&p.payload) {
                        info!("Home Assistant started: publishing the discovery and the states again");
                        self.announce(&client);
                    }
                }
                Ok(Ok(Event::Incoming(Packet::Publish(p)))) => self.on_message(&p.topic, &p.payload),
                Ok(Ok(Event::Incoming(Packet::Disconnect))) => {
                    self.connected.store(false, Ordering::SeqCst);
                    self.health.set_ready(HEALTH_NAME, false, "disconnected by broker");
                    info!("Disconnected from MQTT");
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    attempts += 1;
                    self.health.set_ready(HEALTH_NAME, false, format!("broker unreachable: {e}"));
                    if self.connected.swap(false, Ordering::SeqCst) {
                        info!("Disconnected from MQTT: {e}");
                    } else {
                        info!("MQTT connect attempt {attempts} failed: {e}");
                    }
                    // rumqttc reconnects on the next poll
                    self.shutdown.wait(Duration::from_secs(if attempts == 1 { 5 } else { 10 }));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }

        // Clean shutdown: say goodbye, flush, disconnect.
        if self.connected.load(Ordering::SeqCst) {
            let _ = client.try_publish(AVAILABILITY_TOPIC, QoS::AtMostOnce, true, "offline");
            flush(&mut connection, Duration::from_secs(1));
            let _ = client.disconnect();
            flush(&mut connection, Duration::from_millis(500));
        }
        error!("MQTT thread stopped");
    }
}

/// The birth message of Home Assistant: it (re)started and needs the
/// discovery and the states again.
fn ha_started(payload: &[u8]) -> bool {
    payload == b"online"
}

fn flush(connection: &mut Connection, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        match connection.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(_)) | Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_payloads() {
        let (topic, payload) =
            cover_discovery("living_room", "0x279621", "somfy_mqtt_bridge", Some("http://1.2.3.4:80"));
        assert_eq!(topic, "homeassistant/cover/somfy_mqtt_bridge_0x279621/config");
        assert_eq!(payload["name"], Value::Null, "the main feature: the name of the device");
        assert_eq!(payload["device"]["name"], "Somfy Living Room");
        assert_eq!(payload["default_entity_id"], "cover.living_room");
        assert_eq!(payload["command_topic"], "somfy/0x279621/command");
        assert_eq!(payload["device"]["via_device"], "somfy_mqtt_bridge");
        assert_eq!(payload["device"]["configuration_url"], "http://1.2.3.4:80");
        // key order matches the Python payload
        let keys: Vec<&String> = payload.as_object().unwrap().keys().take(4).collect();
        assert_eq!(keys, ["name", "default_entity_id", "unique_id", "device_class"]);

        let (topic, payload) = bridge_discovery("somfy_mqtt_bridge", None);
        assert_eq!(topic, "homeassistant/binary_sensor/somfy_mqtt_bridge/connectivity/config");
        assert!(payload["device"].get("configuration_url").is_none());
    }

    /// The rules of the MQTT discovery of Home Assistant 2026.12 (ADR-28).
    #[test]
    fn discovery_follows_home_assistant() {
        let (_, cover) = cover_discovery("living_room", "0x279621", "somfy_mqtt_bridge", None);
        let (_, bridge) = bridge_discovery("somfy_mqtt_bridge", None);
        for payload in [&cover, &bridge] {
            assert!(payload.get("object_id").is_none(), "object_id is gone: default_entity_id");
            assert_eq!(payload["origin"]["name"], "somfy2mqtt");
            assert_eq!(payload["origin"]["sw_version"], env!("CARGO_PKG_VERSION"));
            assert!(payload["origin"]["support_url"].as_str().unwrap().starts_with("https://"));
        }
        let availability = cover["availability"].as_array().expect("availability is a list");
        assert_eq!(availability.len(), 1);
        assert_eq!(availability[0]["topic"], AVAILABILITY_TOPIC);
        assert_eq!(bridge["default_entity_id"], "binary_sensor.somfy_mqtt_bridge_connectivity");
        assert!(bridge.get("availability").is_none(), "the connectivity shows off, not unavailable");
        assert_eq!(bridge["state_topic"], AVAILABILITY_TOPIC);
        // the topics stay those of the Python version (ADR-1)
        for (key, topic) in [
            ("command_topic", "somfy/0x279621/command"),
            ("set_position_topic", "somfy/0x279621/set_position"),
            ("position_topic", "somfy/0x279621/position"),
            ("state_topic", "somfy/0x279621/state"),
        ] {
            assert_eq!(cover[key], topic);
        }
    }

    #[test]
    fn home_assistant_birth_announces_again() {
        assert!(ha_started(b"online"));
        assert!(!ha_started(b"offline"));
        assert!(!ha_started(b""));
    }

    #[test]
    fn position_states() {
        assert_eq!(state_for_position(100), "open");
        assert_eq!(state_for_position(0), "closed");
        assert_eq!(state_for_position(42), "stopped");
    }
}
