//! A process-wide shutdown flag that threads can sleep on, the equivalent of
//! the Python `threading.Event` shutdown flags.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Shutdown {
    flag: Mutex<bool>,
    cv: Condvar,
}

impl Shutdown {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self) {
        *self.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }

    pub fn is_set(&self) -> bool {
        *self.flag.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sleep for `timeout` or until shutdown is triggered. Returns `true` when
    /// shutdown was triggered.
    pub fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut flag = self.flag.lock().unwrap_or_else(|e| e.into_inner());
        while !*flag {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            flag = self.cv.wait_timeout(flag, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
        *flag
    }
}
