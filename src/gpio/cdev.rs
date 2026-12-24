//! The local Pi through the Linux GPIO character device, in Rust (`gpiocdev`):
//! every model, Pi 1 to 5 (ADR-15). No daemon and no C library. The
//! waveforms are software-timed, like lgpio's `tx_wave` that the Python
//! version used on a Pi 5, at real-time priority when that is allowed, so
//! other work on the Pi does not stretch a pulse.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gpiocdev::line::{EdgeDetection, EdgeKind, Value};
use gpiocdev::Request;
use log::debug;

use super::bitbang::{self, PinIo};
use super::{EdgeCallback, RxHardware, SpiBus, SpiPins, WaveOutput};
use crate::rts::{merge_pulses, Pulse};

const CONSUMER: &str = "somfy2mqtt";

fn value(level: bool) -> Value {
    if level {
        Value::Active
    } else {
        Value::Inactive
    }
}

/// SCHED_FIFO priority while a frame is sent: above every normal task, below
/// the interrupt threads of the kernel (50), so a single-core Pi still runs.
const REALTIME_PRIORITY: i32 = 40;

/// Real-time priority for the calling thread until it is dropped, when the
/// process may have it (root, or CAP_SYS_NICE); otherwise nothing changes.
struct Realtime {
    previous: Option<(i32, libc::sched_param)>,
}

impl Realtime {
    fn raise() -> Realtime {
        // SAFETY: plain calls on the calling thread with valid pointers.
        unsafe {
            let thread = libc::pthread_self();
            let mut policy = 0;
            let mut param: libc::sched_param = std::mem::zeroed();
            if libc::pthread_getschedparam(thread, &mut policy, &mut param) != 0 {
                return Realtime { previous: None };
            }
            let mut realtime: libc::sched_param = std::mem::zeroed();
            realtime.sched_priority = REALTIME_PRIORITY;
            match libc::pthread_setschedparam(thread, libc::SCHED_FIFO, &realtime) {
                0 => Realtime { previous: Some((policy, param)) },
                error => {
                    debug!("no real-time priority for sending (error {error}): timing may vary on a busy Pi");
                    Realtime { previous: None }
                }
            }
        }
    }
}

impl Drop for Realtime {
    fn drop(&mut self) {
        if let Some((policy, param)) = self.previous {
            // SAFETY: restores what pthread_getschedparam returned.
            unsafe {
                libc::pthread_setschedparam(libc::pthread_self(), policy, &param);
            }
        }
    }
}

/// Sleep until `deadline`, spinning for the last stretch for accuracy.
fn wait_until(deadline: Instant) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let remaining = deadline - now;
        if remaining > Duration::from_millis(2) {
            std::thread::sleep(remaining - Duration::from_millis(1));
        } else {
            std::hint::spin_loop();
        }
    }
}

pub struct CdevWave {
    chip: PathBuf,
    gpio: u32,
    request: Option<Request>,
}

impl CdevWave {
    pub fn new(chip: PathBuf, gpio: u32) -> Self {
        Self { chip, gpio, request: None }
    }

    /// Claim the line as a low output once and keep the claim: releasing it
    /// would hand it back as a floating input, which makes the 433 MHz module
    /// transmit continuously (issue #154).
    fn claim(&mut self) -> Result<&Request> {
        if self.request.is_none() {
            let req = Request::builder()
                .on_chip(&self.chip)
                .with_consumer(CONSUMER)
                .with_line(self.gpio)
                .as_output(Value::Inactive)
                .request()
                .with_context(|| format!("cannot claim GPIO {} on {}", self.gpio, self.chip.display()))?;
            self.request = Some(req);
        }
        Ok(self.request.as_ref().expect("claimed"))
    }
}

impl WaveOutput for CdevWave {
    fn set_idle_low(&mut self) -> Result<()> {
        let gpio = self.gpio;
        self.claim()?.set_value(gpio, Value::Inactive)?;
        Ok(())
    }

    fn send(&mut self, pulses: &[Pulse]) -> Result<()> {
        let gpio = self.gpio;
        let merged = merge_pulses(pulses);
        let req = self.claim()?;
        let _realtime = Realtime::raise();
        let mut deadline = Instant::now();
        for p in &merged {
            req.set_value(gpio, value(p.high))?;
            deadline += Duration::from_micros(p.us as u64);
            wait_until(deadline);
        }
        req.set_value(gpio, Value::Inactive)?;
        Ok(())
    }
}

pub struct CdevRx {
    chip: PathBuf,
    spi: Request,
    pins: SpiPins,
    edges: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

impl CdevRx {
    pub fn open(chip: PathBuf, pins: SpiPins) -> Result<CdevRx> {
        let spi = Request::builder()
            .on_chip(&chip)
            .with_consumer(CONSUMER)
            .with_line(pins.sck)
            .as_output(Value::Inactive)
            .with_line(pins.mosi)
            .as_output(Value::Inactive)
            .with_line(pins.csn)
            .as_output(Value::Active)
            .with_line(pins.miso)
            .as_input()
            .request()
            .with_context(|| format!("cannot claim the SPI GPIOs on {}", chip.display()))?;
        Ok(CdevRx { chip, spi, pins, edges: None })
    }
}

impl PinIo for CdevRx {
    fn write(&mut self, gpio: u32, level: u8) -> Result<()> {
        self.spi.set_value(gpio, value(level != 0))?;
        Ok(())
    }

    fn read(&mut self, gpio: u32) -> Result<u8> {
        Ok((self.spi.value(gpio)? == Value::Active) as u8)
    }
}

impl SpiBus for CdevRx {
    fn xfer(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let pins = self.pins;
        bitbang::xfer(self, &pins, data)
    }
}

impl RxHardware for CdevRx {
    fn spi(&mut self) -> &mut dyn SpiBus {
        self
    }

    fn start_edges(&mut self, gpio: u32, glitch_us: u32, mut on_edge: EdgeCallback) -> Result<()> {
        // Kernel timestamps in ns; the debounce period acts as glitch filter.
        let req = Request::builder()
            .on_chip(&self.chip)
            .with_consumer(CONSUMER)
            .with_line(gpio)
            .as_input()
            .with_edge_detection(EdgeDetection::BothEdges)
            .with_debounce_period(Duration::from_micros(glitch_us as u64))
            .request()
            .with_context(|| format!("cannot watch GPIO {gpio} on {}", self.chip.display()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new().name("gpio-edges".into()).spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match req.wait_edge_event(Duration::from_millis(100)) {
                    Ok(false) => continue,
                    Ok(true) => match req.read_edge_event() {
                        Ok(event) => {
                            let level = (event.kind == EdgeKind::Rising) as u8;
                            on_edge(level, event.timestamp_ns / 1000);
                        }
                        Err(e) => debug!("gpio edge read failed: {e}"),
                    },
                    Err(e) => {
                        debug!("gpio edge wait failed: {e}");
                        break;
                    }
                }
            }
        })?;
        self.edges = Some((stop, thread));
        Ok(())
    }

    fn close(&mut self) {
        if let Some((stop, thread)) = self.edges.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        // The SPI lines are released when the request is dropped.
    }
}
