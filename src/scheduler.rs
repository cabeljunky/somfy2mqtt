//! Automated operations: [`Event`] (one schedule row), [`Schedule`] (the set
//! of events, persisted in `[Scheduler]`) and [`Scheduler`] (the thread that
//! runs them at clock times or relative to sunrise / sunset).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, Timelike};
use indexmap::IndexMap;
use log::{debug, error, info, warn};
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{Config, ScheduleRow};
use crate::health::Health;
use crate::shutdown::Shutdown;
use crate::shutter::Shutter;
use crate::sun::sunrise_sunset;
use crate::telemetry::{self, source, Kind, Val};

pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RepeatValue {
    /// `YYYY/MM/DD` for `once`
    Date(String),
    /// Weekday names for `weekday`
    Weekdays(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// `active`, `paused` or `deleted`
    pub active: String,
    /// `once` or `weekday`
    pub repeat_type: String,
    pub repeat_value: RepeatValue,
    /// `clock` or `astro`
    pub time_type: String,
    /// `HH:MM`, or `sunrise` / `sunset` with an optional `+MIN` / `-MIN`
    pub time_value: String,
    /// `up`, `down` or `stop`, optionally followed by a target position
    pub shutter_action: String,
    pub shutter_ids: Vec<String>,
}

fn parse_clock(value: &str) -> Option<NaiveTime> {
    let (h, m) = value.trim().split_once(':')?;
    let h: u32 = h.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    NaiveTime::from_hms_opt(h, m, 0)
}

/// Minutes offset of an astro time value, e.g. `sunset-15` → -15.
fn astro_offset(value: &str, base: &str) -> Option<i64> {
    let rest = value.strip_prefix(base)?;
    if rest.is_empty() {
        return Some(0);
    }
    rest.parse::<i64>().ok()
}

impl Event {
    pub fn new(
        active: &str,
        repeat_type: &str,
        repeat_value: RepeatValue,
        time_type: &str,
        time_value: &str,
        shutter_action: &str,
        shutter_ids: Vec<String>,
    ) -> Result<Event> {
        if !matches!(active, "active" | "paused" | "deleted") {
            bail!("{active} is not a valid value for ACTIVE.");
        }
        match (repeat_type, &repeat_value) {
            ("weekday", RepeatValue::Weekdays(days)) => {
                if !days.iter().all(|d| WEEKDAYS.contains(&d.as_str())) {
                    bail!("{days:?} is not a valid value for REPEATVALUE (weekday).");
                }
            }
            ("once", RepeatValue::Date(date)) => {
                if NaiveDate::parse_from_str(date, "%Y/%m/%d").is_err() {
                    bail!("{date} is not a valid value for REPEATVALUE (once).");
                }
            }
            ("weekday" | "once", other) => bail!("{other:?} is not a valid value for REPEATVALUE."),
            _ => bail!("{repeat_type} is not a valid value for REPEATTYPE."),
        }
        match time_type {
            "clock" => {
                if parse_clock(time_value).is_none() {
                    bail!("{time_value} is not a valid value for TIMEVALUE (clock).");
                }
            }
            "astro" => {
                // Like the original: "sunset", or "sunset+N"/"sunset-N" with N != 0
                let parts: Vec<&str> = time_value.split(['+', '-']).collect();
                let base_ok = matches!(parts[0], "sunset" | "sunrise");
                let offset_ok = parts.len() == 1 || parts[1].parse::<i64>().map(|n| n != 0).unwrap_or(false);
                if !(base_ok && offset_ok) {
                    bail!("{time_value} is not a valid value for TIMEVALUE (astro).");
                }
            }
            _ => bail!("{time_type} is not a valid value for TIMETYPE."),
        }
        if !(shutter_action.starts_with("up")
            || shutter_action.starts_with("down")
            || shutter_action.starts_with("stop"))
        {
            bail!("{shutter_action} is not a valid value for ACTION.");
        }
        Ok(Event {
            active: active.into(),
            repeat_type: repeat_type.into(),
            repeat_value,
            time_type: time_type.into(),
            time_value: time_value.into(),
            shutter_action: shutter_action.into(),
            shutter_ids,
        })
    }

    fn from_row(row: &ScheduleRow) -> Result<Event> {
        let repeat_value = if row.repeat_type == "weekday" {
            RepeatValue::Weekdays(row.repeat_value.split('|').map(str::to_string).collect())
        } else {
            RepeatValue::Date(row.repeat_value.clone())
        };
        Event::new(
            &row.active,
            &row.repeat_type,
            repeat_value,
            &row.time_type,
            &row.time_value,
            &row.shutter_action,
            row.shutter_ids.split('|').map(str::to_string).collect(),
        )
    }

    /// The local time of day this event runs at on a day with the given
    /// sunrise and sunset, or `None` when the sun does not rise / set.
    pub fn time_of_day(&self, sunrise: Option<NaiveTime>, sunset: Option<NaiveTime>) -> Option<NaiveTime> {
        let shift = |t: NaiveTime, minutes: i64| t.overflowing_add_signed(chrono::Duration::minutes(minutes)).0;
        if self.time_type == "clock" {
            parse_clock(&self.time_value)
        } else if let Some(offset) = astro_offset(&self.time_value, "sunrise") {
            sunrise.map(|t| shift(t, offset))
        } else if let Some(offset) = astro_offset(&self.time_value, "sunset") {
            sunset.map(|t| shift(t, offset))
        } else {
            None
        }
    }

    fn runs_on(&self, weekday: &str, date: &str) -> bool {
        self.active == "active"
            && match &self.repeat_value {
                RepeatValue::Weekdays(days) => self.repeat_type == "weekday" && days.iter().any(|d| d == weekday),
                RepeatValue::Date(d) => self.repeat_type == "once" && d == date,
            }
    }
}

/// Form parameters as Flask's `request.values` would give them.
#[derive(Debug, Default, Clone)]
pub struct Params(pub Vec<(String, String)>);

impl Params {
    pub fn parse(query: &str, body: &[u8]) -> Params {
        let mut pairs: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        pairs.extend(form_urlencoded::parse(body).into_owned());
        Params(pairs)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn get_str(&self, key: &str) -> String {
        self.get(key).unwrap_or_default().to_string()
    }

    pub fn get_all(&self, key: &str) -> Vec<String> {
        self.0.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect()
    }

    /// `params.get(key, 0, type=int)`: 0 when missing or not an integer.
    pub fn get_int(&self, key: &str) -> i64 {
        self.get(key).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }

    fn require(&self, key: &str) -> Result<String> {
        self.get(key).map(str::to_string).ok_or_else(|| anyhow!("missing parameter '{key}'"))
    }
}

pub struct Schedule {
    config: Arc<Config>,
    events: Mutex<IndexMap<String, Event>>,
    update_time: AtomicI64,
}

impl Schedule {
    pub fn new(config: Arc<Config>) -> Schedule {
        let s = Schedule { config, events: Mutex::new(IndexMap::new()), update_time: AtomicI64::new(0) };
        s.set_update_time();
        s
    }

    fn events(&self) -> std::sync::MutexGuard<'_, IndexMap<String, Event>> {
        self.events.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add_event(&self, id: String, event: Event) {
        let mut events = self.events();
        if events.contains_key(&id) {
            error!("Event ID is not unique: {id}");
        }
        events.insert(id, event);
        drop(events);
        self.set_update_time();
    }

    pub fn get_new_id(&self) -> i64 {
        self.events().keys().filter_map(|k| k.parse::<i64>().ok()).max().map(|m| m + 1).unwrap_or(1)
    }

    fn add_repeat_event_by_sun(
        &self,
        base: &str,
        shutter_ids: Vec<String>,
        action: &str,
        delay: i64,
        weekdays: &[&str],
    ) {
        let time_value = match delay {
            d if d > 0 => format!("{base}+{d}"),
            d if d < 0 => format!("{base}{d}"),
            _ => base.to_string(),
        };
        let days = RepeatValue::Weekdays(weekdays.iter().map(|d| d.to_string()).collect());
        match Event::new("active", "weekday", days, "astro", &time_value, action, shutter_ids) {
            Ok(evt) => self.add_event(self.get_new_id().to_string(), evt),
            Err(e) => error!("Failed to add event: {e}"),
        }
    }

    pub fn add_repeat_event_by_sunrise(&self, shutter_ids: Vec<String>, action: &str, delay: i64, weekdays: &[&str]) {
        self.add_repeat_event_by_sun("sunrise", shutter_ids, action, delay, weekdays);
    }

    pub fn add_repeat_event_by_sunset(&self, shutter_ids: Vec<String>, action: &str, delay: i64, weekdays: &[&str]) {
        self.add_repeat_event_by_sun("sunset", shutter_ids, action, delay, weekdays);
    }

    pub fn load_schedule_from_config(&self) -> Result<()> {
        debug!("Loading Schedule from Config File");
        let rows: Vec<(String, ScheduleRow)> =
            self.config.data().schedule.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (id, row) in rows {
            debug!("Loading Schedule {id}");
            let evt = Event::from_row(&row).map_err(|e| anyhow!("schedule {id}: {e}"))?;
            self.add_event(id, evt);
        }
        Ok(())
    }

    /// The row described by web UI parameters (validated).
    fn row_from_params(params: &Params) -> Result<(ScheduleRow, Event)> {
        let active = params.require("active")?;
        let repeat_type = params.require("repeatType")?;
        let (repeat_str, repeat_value) = if repeat_type == "once" {
            let date = params.require("repeatValue")?;
            (date.clone(), RepeatValue::Date(date))
        } else {
            let days = params.get_all("repeatValue[]");
            if days.is_empty() {
                bail!("missing parameter 'repeatValue[]'");
            }
            (days.join("|"), RepeatValue::Weekdays(days))
        };
        let time_type = params.require("timeType")?;
        let time_value = params.require("timeValue")?;
        let shutter_action = params.require("shutterAction")?;
        let shutter_ids = params.get_all("shutterIds[]");
        if shutter_ids.is_empty() {
            bail!("missing parameter 'shutterIds[]'");
        }
        let event = Event::new(
            &active,
            &repeat_type,
            repeat_value,
            &time_type,
            &time_value,
            &shutter_action,
            shutter_ids.clone(),
        )?;
        let row = ScheduleRow {
            active,
            repeat_type,
            repeat_value: repeat_str,
            time_type,
            time_value,
            shutter_action,
            shutter_ids: shutter_ids.join("|"),
        };
        Ok((row, event))
    }

    pub fn add_schedule(&self, params: &Params) -> Result<Value> {
        let id = self.get_new_id().to_string();
        let (row, event) = Self::row_from_params(params)?;
        self.config.write_value("Scheduler", &id, &row.to_config_value());
        self.config.data_mut().schedule.insert(id.clone(), row);
        self.add_event(id.clone(), event);
        Ok(json!({"status": "OK", "id": id}))
    }

    pub fn edit_schedule(&self, id: &str, params: &Params) -> Result<Value> {
        if !self.events().contains_key(id) || !self.config.data().schedule.contains_key(id) {
            return Ok(json!({"status": "ERROR", "message": "Schedule does not exist"}));
        }
        let (row, event) = Self::row_from_params(params)?;
        self.config.write_value("Scheduler", id, &row.to_config_value());
        self.config.data_mut().schedule.insert(id.to_string(), row);
        self.events().shift_remove(id);
        self.add_event(id.to_string(), event);
        Ok(json!({"status": "OK"}))
    }

    pub fn delete_schedule(&self, id: &str) -> Value {
        let row = self.config.data().schedule.get(id).cloned();
        let (Some(row), true) = (row, self.events().contains_key(id)) else {
            return json!({"status": "ERROR", "message": "Schedule does not exist"});
        };
        let deleted = ScheduleRow { active: "deleted".into(), ..row };
        self.config.write_value("Scheduler", id, &deleted.to_config_value());
        self.config.data_mut().schedule.shift_remove(id);
        self.events().shift_remove(id);
        self.set_update_time();
        json!({"status": "OK"})
    }

    pub fn snapshot(&self) -> Vec<(String, Event)> {
        self.events().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn get_schedule_as_dict(&self) -> Value {
        let mut obj = serde_json::Map::new();
        for (id, evt) in self.events().iter() {
            if evt.active != "deleted" {
                obj.insert(
                    id.clone(),
                    json!({
                        "active": evt.active,
                        "repeatType": evt.repeat_type,
                        "repeatValue": evt.repeat_value,
                        "timeType": evt.time_type,
                        "timeValue": evt.time_value,
                        "shutterIds": evt.shutter_ids,
                        "shutterAction": evt.shutter_action,
                    }),
                );
            }
        }
        Value::Object(obj)
    }

    pub fn set_update_time(&self) {
        // Nanoseconds, so two changes within one second are both noticed.
        let now = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
        self.update_time.fetch_max(now, Ordering::SeqCst);
    }

    pub fn get_update_time(&self) -> i64 {
        self.update_time.load(Ordering::SeqCst)
    }
}

/// What to do at one time of day.
#[derive(Debug, Clone, PartialEq)]
pub struct DueAction {
    pub shutter_ids: Vec<String>,
    pub action: String,
}

/// Today's remaining events grouped by `HH:MM` (Python `updateSchedule`).
pub fn plan_day(
    events: &[(String, Event)],
    weekday: &str,
    date: &str,
    now: NaiveTime,
    sunrise: Option<NaiveTime>,
    sunset: Option<NaiveTime>,
) -> IndexMap<String, Vec<DueAction>> {
    let mut plan: IndexMap<String, Vec<DueAction>> = IndexMap::new();
    for (id, event) in events {
        if !event.runs_on(weekday, date) {
            continue;
        }
        let Some(time) = event.time_of_day(sunrise, sunset) else {
            warn!("Schedule {id}: no sunrise/sunset today at this location, skipped");
            continue;
        };
        if time > now {
            let key = format!("{:02}:{:02}", time.hour(), time.minute());
            plan.entry(key)
                .or_default()
                .push(DueAction { shutter_ids: event.shutter_ids.clone(), action: event.shutter_action.clone() });
        }
    }
    plan
}

/// `up`, `down` or `stop` (bounded, for metric attributes).
pub fn action_verb(action: &str) -> &'static str {
    ["up", "down", "stop"].into_iter().find(|v| action.starts_with(v)).unwrap_or("unknown")
}

/// Optional target position after `up` / `down`, e.g. `up 40`.
fn target_position(action: &str, verb: &str) -> Option<i32> {
    let rest = action[verb.len()..].trim();
    let value: i32 = rest.parse().ok()?;
    (0 < value && value < 100).then_some(value)
}

/// Run one due action on one shutter (Python `Scheduler.run` inner loop).
pub fn run_action(
    shutter: &Arc<Shutter>,
    shutter_id: &str,
    action: &str,
    send_repeat: u32,
    pause: &dyn Fn(),
) -> Result<()> {
    info!("Send action \"{action}\" to shutterId \"{shutter_id}\" at {}", Local::now().format("%Y/%m/%d %H:%M:%S"));
    let position = || shutter.get_position(shutter_id).unwrap_or(0);
    if action.starts_with("up") {
        match target_position(action, "up") {
            Some(target) if position() < target => shutter.rise_partial(shutter_id, target)?,
            Some(_) => warn!(
                "Send action \"{action}\" to shutterId \"{shutter_id}\" was canceled! Shutter was already at same or above requested position"
            ),
            None => {
                for _ in 0..send_repeat {
                    shutter.rise(shutter_id)?;
                    pause();
                }
            }
        }
    } else if action.starts_with("down") {
        match target_position(action, "down") {
            Some(target) if position() > target => shutter.lower_partial(shutter_id, target)?,
            Some(_) => warn!(
                "Send action \"{action}\" to shutterId \"{shutter_id}\" was canceled! Shutter was already at same or below requested position"
            ),
            None => {
                for _ in 0..send_repeat {
                    shutter.lower(shutter_id)?;
                    pause();
                }
            }
        }
    } else if action.starts_with("stop") {
        shutter.stop(shutter_id)?;
    }
    Ok(())
}

pub struct Scheduler {
    schedule: Arc<Schedule>,
    shutter: Arc<Shutter>,
    config: Arc<Config>,
    shutdown: Arc<Shutdown>,
    health: Arc<Health>,
}

/// Health component name. The loop beats at least once a minute; actions
/// (partial moves, repeated sends) may take a few minutes more.
pub const HEALTH_NAME: &str = "Scheduler";
const MAX_SILENCE: Duration = Duration::from_secs(600);

impl Scheduler {
    pub fn new(
        schedule: Arc<Schedule>,
        shutter: Arc<Shutter>,
        config: Arc<Config>,
        shutdown: Arc<Shutdown>,
        health: Arc<Health>,
    ) -> Self {
        health.register(HEALTH_NAME, MAX_SILENCE, false);
        Self { schedule, shutter, config, shutdown, health }
    }

    pub fn start(self) -> std::io::Result<JoinHandle<()>> {
        std::thread::Builder::new().name("Scheduler".into()).spawn(move || self.run())
    }

    fn update_schedule(&self) -> IndexMap<String, Vec<DueAction>> {
        let now = Local::now();
        let (lat, lng) = {
            let d = self.config.data();
            (d.latitude, d.longitude)
        };
        let (sunrise, sunset) = sunrise_sunset(now.date_naive(), lat, lng);
        let weekday = WEEKDAYS[now.weekday().num_days_from_monday() as usize];
        let date = now.format("%Y/%m/%d").to_string();
        let fmt = |t: Option<NaiveTime>| t.map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_else(|| "-".into());
        info!("Today is {date}, a {weekday}, Sunrise is at {} and Sunset is at {}", fmt(sunrise), fmt(sunset));
        let plan = plan_day(&self.schedule.snapshot(), weekday, &date, now.time(), sunrise, sunset);
        debug!("{plan:?}");
        plan
    }

    fn run(self) {
        let mut weekday = Local::now().weekday();
        let mut last_update = 0i64;
        let mut plan: IndexMap<String, Vec<DueAction>> = IndexMap::new();
        let shutdown = self.shutdown.clone();
        let pause = move || {
            shutdown.wait(Duration::from_secs(5));
        };
        self.health.set_ready(HEALTH_NAME, true, "running");
        while !self.shutdown.is_set() {
            self.health.beat(HEALTH_NAME);
            let update_time = self.schedule.get_update_time();
            let today = Local::now().weekday();
            if last_update < update_time || weekday != today {
                plan = self.update_schedule();
                weekday = today;
                last_update = update_time;
            }

            let now = Local::now();
            let now_str = format!("{:02}:{:02}", now.hour(), now.minute());
            let due: Vec<String> = plan.keys().filter(|t| t.as_str() <= now_str.as_str()).cloned().collect();
            for time in &due {
                for action in plan.get(time).into_iter().flatten() {
                    for shutter_id in &action.shutter_ids {
                        let verb = action_verb(&action.action);
                        let attrs = [
                            ("shutter.id", Val::from(shutter_id)),
                            ("somfy.schedule.time", Val::from(time)),
                            ("somfy.action", Val::from(&action.action)),
                        ];
                        let result = telemetry::span(format!("schedule {verb}"), Kind::Internal, &attrs, || {
                            run_action(
                                &self.shutter,
                                shutter_id,
                                &action.action,
                                self.config.settings.send_repeat,
                                &pause,
                            )
                        });
                        telemetry::record_command(source::SCHEDULE, verb, result.is_ok());
                        if let Err(e) = result {
                            error!("Error: cannot open {shutter_id}");
                            error!("{e:#}");
                        }
                        self.health.beat(HEALTH_NAME);
                    }
                }
            }
            for time in &due {
                plan.shift_remove(time);
            }
            if !due.is_empty() {
                debug!("{plan:?}");
            }
            let wait = 60 - Local::now().second().min(59) as u64;
            self.shutdown.wait(Duration::from_secs(wait));
        }
        error!("Received Signal to shut down Scheduler thread");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shutter::tests::{fixture, SID};

    fn days(list: &[&str]) -> RepeatValue {
        RepeatValue::Weekdays(list.iter().map(|d| d.to_string()).collect())
    }

    fn ev(time_type: &str, time_value: &str, action: &str) -> Result<Event> {
        Event::new("active", "weekday", days(&["Mon"]), time_type, time_value, action, vec![SID.into()])
    }

    #[test]
    fn accepts_valid_values() {
        assert!(ev("clock", "07:30", "up").is_ok());
        assert!(ev("clock", "7:5", "down 40").is_ok());
        assert!(ev("astro", "sunrise", "stop").is_ok());
        assert!(ev("astro", "sunset-15", "down").is_ok());
        assert!(ev("astro", "sunrise+30", "up").is_ok());
        assert!(Event::new("paused", "once", RepeatValue::Date("2024/01/31".into()), "clock", "12:00", "up", vec![])
            .is_ok());
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(Event::new("on", "weekday", days(&["Mon"]), "clock", "07:30", "up", vec![]).is_err());
        assert!(Event::new("active", "daily", days(&["Mon"]), "clock", "07:30", "up", vec![]).is_err());
        assert!(Event::new("active", "weekday", days(&["Monday"]), "clock", "07:30", "up", vec![]).is_err());
        assert!(Event::new("active", "once", RepeatValue::Date("2024-01-31".into()), "clock", "07:30", "up", vec![])
            .is_err());
        assert!(ev("clock", "25:00", "up").is_err());
        assert!(ev("solar", "07:30", "up").is_err());
        assert!(ev("astro", "noon", "up").is_err());
        assert!(ev("astro", "sunset+0", "up").is_err());
        assert!(ev("astro", "sunset+abc", "up").is_err());
        assert!(ev("clock", "07:30", "open").is_err());
    }

    fn schedule_params(extra: &[(&str, &str)]) -> Params {
        let mut p = vec![
            ("active", "active"),
            ("repeatType", "weekday"),
            ("repeatValue[]", "Mon"),
            ("repeatValue[]", "Fri"),
            ("timeType", "clock"),
            ("timeValue", "07:30"),
            ("shutterAction", "up"),
            ("shutterIds[]", SID),
        ];
        p.extend_from_slice(extra);
        Params(p.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    #[test]
    fn add_edit_delete_persist() {
        let f = fixture(None, None, 1, false);
        let schedule = Schedule::new(f.config.clone());
        let r = schedule.add_schedule(&schedule_params(&[])).unwrap();
        assert_eq!(r, json!({"status": "OK", "id": "1"}));
        assert_eq!(schedule.get_new_id(), 2);
        let dict = schedule.get_schedule_as_dict();
        assert_eq!(dict["1"]["repeatValue"], json!(["Mon", "Fri"]));
        assert_eq!(dict["1"]["shutterIds"], json!([SID]));

        // reload from the file
        let reloaded = Config::load(f.config.path()).unwrap();
        assert_eq!(reloaded.data().schedule["1"].repeat_value, "Mon|Fri");
        let again = Schedule::new(Arc::new(reloaded));
        again.load_schedule_from_config().unwrap();
        assert_eq!(again.snapshot()[0].1, schedule.snapshot()[0].1);

        let mut p = schedule_params(&[]);
        p.0.retain(|(k, _)| k != "timeValue");
        p.0.push(("timeValue".into(), "08:00".into()));
        assert_eq!(schedule.edit_schedule("1", &p).unwrap(), json!({"status": "OK"}));
        assert_eq!(schedule.snapshot()[0].1.time_value, "08:00");

        assert_eq!(schedule.edit_schedule("9", &p).unwrap()["status"], "ERROR");
        assert_eq!(schedule.delete_schedule("9")["status"], "ERROR");
        assert_eq!(schedule.delete_schedule("1"), json!({"status": "OK"}));
        assert!(schedule.snapshot().is_empty());
        let text = std::fs::read_to_string(f.config.path()).unwrap();
        assert!(text.contains("1 = deleted,weekday,Mon|Fri,clock,08:00,up,0x279621"));
    }

    #[test]
    fn invalid_schedule_is_not_persisted() {
        let f = fixture(None, None, 1, false);
        let schedule = Schedule::new(f.config.clone());
        let mut p = schedule_params(&[]);
        p.0.retain(|(k, _)| k != "shutterAction");
        p.0.push(("shutterAction".into(), "open".into()));
        assert!(schedule.add_schedule(&p).is_err());
        assert!(!std::fs::read_to_string(f.config.path()).unwrap().contains("[Scheduler]"));
    }

    #[test]
    fn sun_helpers_encode_the_delay() {
        let f = fixture(None, None, 1, false);
        let schedule = Schedule::new(f.config.clone());
        schedule.add_repeat_event_by_sunrise(vec![SID.into()], "up", 10, &WEEKDAYS);
        schedule.add_repeat_event_by_sunset(vec![SID.into()], "down", -5, &WEEKDAYS);
        schedule.add_repeat_event_by_sunset(vec![SID.into()], "down", 0, &WEEKDAYS);
        let values: Vec<String> = schedule.snapshot().into_iter().map(|(_, e)| e.time_value).collect();
        assert_eq!(values, vec!["sunrise+10", "sunset-5", "sunset"]);
    }

    #[test]
    fn plans_events_due_later_today_grouped_by_time() {
        let t = |s| NaiveTime::parse_from_str(s, "%H:%M").unwrap();
        let events = vec![
            ("1".to_string(), ev("clock", "07:30", "up").unwrap()),
            ("2".to_string(), ev("clock", "06:00", "up").unwrap()), // already passed
            ("3".to_string(), ev("astro", "sunset-30", "down").unwrap()),
            ("4".to_string(), ev("clock", "21:00", "stop").unwrap()),
            ("5".to_string(), Event::new("paused", "weekday", days(&["Mon"]), "clock", "08:00", "up", vec![]).unwrap()),
            ("6".to_string(), Event::new("active", "weekday", days(&["Tue"]), "clock", "08:00", "up", vec![]).unwrap()),
            (
                "7".to_string(),
                Event::new(
                    "active",
                    "once",
                    RepeatValue::Date("2024/01/01".into()),
                    "clock",
                    "07:30",
                    "down",
                    vec!["0x1".into()],
                )
                .unwrap(),
            ),
        ];
        let plan = plan_day(&events, "Mon", "2024/01/01", t("07:00"), Some(t("08:12")), Some(t("21:30")));
        assert_eq!(plan.keys().collect::<Vec<_>>(), vec!["07:30", "21:00"]);
        assert_eq!(plan["07:30"].len(), 2);
        assert_eq!(plan["21:00"].len(), 2);
        // no sunset (polar day): astro event skipped
        let plan = plan_day(&events, "Mon", "2024/01/02", t("07:00"), None, None);
        assert_eq!(plan.keys().collect::<Vec<_>>(), vec!["07:30", "21:00"]);
        assert_eq!(plan["21:00"].len(), 1);
    }

    #[test]
    fn action_verbs_are_bounded() {
        assert_eq!(action_verb("up 40"), "up");
        assert_eq!(action_verb("down"), "down");
        assert_eq!(action_verb("stop"), "stop");
        assert_eq!(action_verb("dance"), "unknown");
    }

    #[test]
    fn dispatches_due_actions() {
        let f = fixture(Some(20), None, 1, false);
        let none = || {};
        run_action(&f.shutter, SID, "up 50", 2, &none).unwrap();
        assert_eq!(f.shutter.get_position(SID), Some(50));
        run_action(&f.shutter, SID, "up 40", 2, &none).unwrap(); // already above: canceled
        assert_eq!(f.sent.lock().unwrap().len(), 2);
        run_action(&f.shutter, SID, "down", 2, &none).unwrap(); // repeated SendRepeat times
        assert_eq!(f.sent.lock().unwrap().len(), 4);
        assert!(run_action(&f.shutter, "0xunknown", "stop", 1, &none).is_err());
    }
}
