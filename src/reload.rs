//! Reload when the config file changes (ADR-27).
//!
//! The service looks at `operateShutters.conf` every few seconds. A change
//! that this process did not make itself (its own writes, such as the rolling
//! code before every frame, never count) is a reload once the file stayed the
//! same for one more look and loads without an error. A broken file is
//! reported once and not used: the running app goes on.

use std::sync::atomic::{AtomicBool, Ordering};

use log::{error, info};

use crate::config::Config;

/// How often the file is looked at.
pub const INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Ask for a reload after the shutdown (a config change or SIGHUP).
pub fn request() {
    REQUESTED.store(true, Ordering::Relaxed);
}

/// Whether a reload was asked for.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

/// What one look at the file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Look {
    /// No change by someone else, or one that is still being written.
    Wait,
    /// A change that stayed and loads: reload now.
    Reload,
}

/// The state between the looks at the file.
#[derive(Default)]
pub struct Watcher {
    /// The fingerprint of a change seen at the last look.
    candidate: Option<u64>,
    /// The fingerprint of a change that did not load; reported once.
    rejected: Option<u64>,
}

impl Watcher {
    pub fn look(&mut self, config: &Config) -> Look {
        let Some(now) = config.changed_on_disk() else {
            self.candidate = None;
            return Look::Wait;
        };
        if self.candidate != Some(now) {
            // new, or still being written: look again before trusting it
            self.candidate = Some(now);
            return Look::Wait;
        }
        if self.rejected == Some(now) {
            return Look::Wait;
        }
        match Config::load(config.path()) {
            Ok(_) => {
                info!("{} was changed: reloading", config.path().display());
                Look::Reload
            }
            Err(e) => {
                error!("{} was changed, but cannot be loaded, so it is not used: {e:#}", config.path().display());
                self.rejected = Some(now);
                Look::Wait
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::sample_config;
    use std::fs;

    #[test]
    fn own_writes_never_reload() {
        let (_dir, cfg) = sample_config();
        let mut w = Watcher::default();
        let id = cfg.data().shutters.keys().next().unwrap().clone();
        for code in 1..4 {
            cfg.set_code(&id, code).unwrap();
            assert_eq!(w.look(&cfg), Look::Wait);
        }
    }

    #[test]
    fn a_change_that_stays_and_loads_reloads() {
        let (_dir, cfg) = sample_config();
        let mut w = Watcher::default();
        let text = fs::read_to_string(cfg.path()).unwrap();
        fs::write(cfg.path(), text.replace("SendRepeat = 3", "SendRepeat = 2")).unwrap();
        assert_eq!(w.look(&cfg), Look::Wait, "first seen: maybe still being written");
        assert_eq!(w.look(&cfg), Look::Reload);
    }

    #[test]
    fn a_change_that_does_not_load_is_not_used() {
        let (_dir, cfg) = sample_config();
        let mut w = Watcher::default();
        let text = fs::read_to_string(cfg.path()).unwrap();
        let broken = text.replace("[ShutterRollingCodes]", "[NoRollingCodes]");
        assert_ne!(broken, text);
        fs::write(cfg.path(), &broken).unwrap();
        assert_eq!(w.look(&cfg), Look::Wait);
        assert_eq!(w.look(&cfg), Look::Wait, "broken: the running app goes on");
        assert_eq!(w.look(&cfg), Look::Wait);
        fs::write(cfg.path(), text.replace("SendRepeat = 3", "SendRepeat = 2")).unwrap();
        assert_eq!(w.look(&cfg), Look::Wait);
        assert_eq!(w.look(&cfg), Look::Reload, "fixed: now it reloads");
    }
}
