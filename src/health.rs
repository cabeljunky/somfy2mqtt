//! Health state for startup, liveness and readiness probes.
//!
//! Every long-running service registers a component and sends heartbeats
//! from its main loop. The web server reports the state on:
//!
//! * `/startupz` — 200 once start-up has finished (config, GPIO, services,
//!   web server bound).
//! * `/livez` (also `/healthz`) — 200 while every component keeps beating:
//!   a hung thread makes the process "dead" so it gets restarted. External
//!   systems (MQTT broker, remote Pi) never affect liveness.
//! * `/readyz` — 200 when started and every component that is required for
//!   readiness reports ready (e.g. MQTT connected when `-mqtt` is given).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Startup,
    Live,
    Ready,
}

impl Probe {
    pub fn parse(name: &str) -> Option<Probe> {
        match name {
            "startup" | "startupz" => Some(Probe::Startup),
            "live" | "liveness" | "livez" | "healthz" => Some(Probe::Live),
            "ready" | "readiness" | "readyz" => Some(Probe::Ready),
            _ => None,
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Probe::Startup => "/startupz",
            Probe::Live => "/livez",
            Probe::Ready => "/readyz",
        }
    }
}

#[derive(Debug, Clone)]
struct Component {
    last_beat: Instant,
    /// Longest expected gap between heartbeats; longer means hung.
    max_silence: Duration,
    /// Whether `/readyz` depends on `ready`.
    required_for_ready: bool,
    ready: bool,
    detail: String,
}

pub struct Health {
    start: Instant,
    started: AtomicBool,
    components: Mutex<IndexMap<String, Component>>,
}

impl Default for Health {
    fn default() -> Self {
        Self::new()
    }
}

impl Health {
    pub fn new() -> Self {
        Self { start: Instant::now(), started: AtomicBool::new(false), components: Mutex::new(IndexMap::new()) }
    }

    fn components(&self) -> std::sync::MutexGuard<'_, IndexMap<String, Component>> {
        self.components.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a component; it starts out not ready.
    pub fn register(&self, name: &str, max_silence: Duration, required_for_ready: bool) {
        self.components().insert(
            name.to_string(),
            Component {
                last_beat: Instant::now(),
                max_silence,
                required_for_ready,
                ready: false,
                detail: "starting".into(),
            },
        );
    }

    /// A component that stopped on purpose (e.g. receiver disabled).
    pub fn deregister(&self, name: &str) {
        self.components().shift_remove(name);
    }

    pub fn beat(&self, name: &str) {
        if let Some(c) = self.components().get_mut(name) {
            c.last_beat = Instant::now();
        }
    }

    pub fn set_ready(&self, name: &str, ready: bool, detail: impl Into<String>) {
        if let Some(c) = self.components().get_mut(name) {
            c.last_beat = Instant::now();
            c.ready = ready;
            c.detail = detail.into();
        }
    }

    pub fn mark_started(&self) {
        self.started.store(true, Ordering::SeqCst);
    }

    pub fn is_started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }

    /// `(name, alive, ready)` per component, for metrics.
    pub fn snapshot(&self) -> Vec<(String, bool, bool)> {
        let now = Instant::now();
        self.components()
            .iter()
            .map(|(name, c)| (name.clone(), now.saturating_duration_since(c.last_beat) <= c.max_silence, c.ready))
            .collect()
    }

    /// Evaluate a probe: `(ok, JSON report)`.
    pub fn check(&self, probe: Probe) -> (bool, Value) {
        self.check_at(probe, Instant::now())
    }

    fn check_at(&self, probe: Probe, now: Instant) -> (bool, Value) {
        let started = self.is_started();
        let mut live = true;
        let mut ready = started;
        let mut report = serde_json::Map::new();
        for (name, c) in self.components().iter() {
            let silence = now.saturating_duration_since(c.last_beat);
            let alive = silence <= c.max_silence;
            live &= alive;
            if c.required_for_ready {
                ready &= alive && c.ready;
            }
            report.insert(
                name.clone(),
                json!({
                    "alive": alive,
                    "ready": c.ready,
                    "requiredForReady": c.required_for_ready,
                    "lastHeartbeatSeconds": (silence.as_secs_f64() * 10.0).round() / 10.0,
                    "detail": c.detail,
                }),
            );
        }
        let ok = match probe {
            Probe::Startup => started,
            Probe::Live => live,
            Probe::Ready => ready && live,
        };
        let body = json!({
            "status": if ok { "OK" } else { "ERROR" },
            "started": started,
            "live": live,
            "ready": ready && live,
            "uptimeSeconds": now.saturating_duration_since(self.start).as_secs(),
            "components": report,
        });
        (ok, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_then_ready() {
        let h = Health::new();
        h.register("MQTT", Duration::from_secs(30), true);
        h.register("Receiver", Duration::from_secs(30), false);
        assert!(!h.check(Probe::Startup).0);
        assert!(h.check(Probe::Live).0);
        assert!(!h.check(Probe::Ready).0);
        h.mark_started();
        assert!(h.check(Probe::Startup).0);
        assert!(!h.check(Probe::Ready).0, "MQTT not connected yet");
        h.set_ready("MQTT", true, "connected");
        let (ok, body) = h.check(Probe::Ready);
        assert!(ok);
        assert_eq!(body["components"]["MQTT"]["detail"], "connected");
        h.set_ready("MQTT", false, "broker unreachable");
        assert!(!h.check(Probe::Ready).0);
        assert!(h.check(Probe::Live).0, "external outages never kill liveness");
    }

    #[test]
    fn missing_heartbeat_fails_liveness() {
        let h = Health::new();
        h.register("Scheduler", Duration::from_secs(10), false);
        h.mark_started();
        let later = Instant::now() + Duration::from_secs(11);
        assert!(!h.check_at(Probe::Live, later).0);
        assert!(!h.check_at(Probe::Ready, later).0);
        assert_eq!(h.check_at(Probe::Live, later).1["components"]["Scheduler"]["alive"], false);
        h.deregister("Scheduler");
        assert!(h.check_at(Probe::Live, later).0);
    }

    #[test]
    fn probe_names() {
        assert_eq!(Probe::parse("ready"), Some(Probe::Ready));
        assert_eq!(Probe::parse("healthz"), Some(Probe::Live));
        assert_eq!(Probe::parse("x"), None);
        assert_eq!(Probe::Startup.path(), "/startupz");
    }
}
