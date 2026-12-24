//! GPIO access for the transmitter and the receiver.
//!
//! Backends (ADR-15):
//!
//! * **cdev** — the Linux GPIO character device, in Rust (`gpiocdev`), for the
//!   local Pi: every model, Pi 1 to 5. No daemon and no C library.
//!   Software-timed waveforms, at real-time priority when allowed.
//! * **pigpio** — `pigpiod` over its TCP socket protocol (Pi 1-4), only when
//!   asked for: `SOMFY_GPIO=pigpio` (the local daemon, started if needed),
//!   `PIGPIO_ADDR` / `PIGPIO_PORT`, or `GPIOHost` with `GPIOLibrary = pigpio`.
//!   DMA-timed waveforms.
//! * **rgpio** — `rgpiod` over its TCP socket protocol, for `GPIOHost` with
//!   `GPIOLibrary = rgpio` (any Pi including the Pi 5).
//! * **null** — no GPIO at all (development on a non-Linux machine, CI,
//!   `SOMFY_GPIO=none`); commands are logged but nothing is transmitted.

pub mod bitbang;
#[cfg(target_os = "linux")]
pub mod cdev;
pub mod pi_model;
pub mod pigpio;
pub mod rgpio;

use std::fmt;
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use log::{error, info};

use crate::config::Settings;
use crate::logging::console;
use crate::rts::Pulse;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub const DEFAULT_PIGPIO_PORT: u16 = 8888;
pub const DEFAULT_RGPIO_PORT: u16 = 8889;

/// Drives the transmitter's data line.
pub trait WaveOutput: Send {
    /// Called before a rolling code is used up: fails when a remote Pi cannot
    /// be reached, so commands sent while it is offline do not move the code
    /// out of the shutter's window.
    fn prepare(&mut self) -> Result<()> {
        Ok(())
    }
    /// Drive the line low. An undriven line makes a 433 MHz module transmit
    /// continuously (issue #154).
    fn set_idle_low(&mut self) -> Result<()>;
    /// Play the waveform and return when it has been sent; the line is left
    /// low.
    fn send(&mut self, pulses: &[Pulse]) -> Result<()>;
}

/// A byte-wise full-duplex SPI transfer.
pub trait SpiBus: Send {
    fn xfer(&mut self, data: &[u8]) -> Result<Vec<u8>>;
}

/// `(level, timestamp_us)` for every edge on the receiver's data line.
pub type EdgeCallback = Box<dyn FnMut(u8, u64) + Send>;

/// The receiver's hardware: bit-banged SPI to the CC1101 plus edge events.
pub trait RxHardware: Send {
    fn spi(&mut self) -> &mut dyn SpiBus;
    fn start_edges(&mut self, gpio: u32, glitch_us: u32, on_edge: EdgeCallback) -> Result<()>;
    /// Whether the link to a remote Pi still works (always true locally).
    fn alive(&mut self) -> bool {
        true
    }
    /// Release everything; errors are ignored (the link may be gone).
    fn close(&mut self);
}

#[derive(Debug, Clone, Copy)]
pub struct SpiPins {
    pub sck: u32,
    pub mosi: u32,
    pub miso: u32,
    pub csn: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GpioBackend {
    /// `remote_gpio`: configured with `GPIOHost` (the link is checked before
    /// each command). `local`: the daemon on this machine, which is started
    /// when it is not running.
    Pigpio {
        host: String,
        port: u16,
        remote_gpio: bool,
        local: bool,
    },
    Rgpio {
        host: String,
        port: u16,
    },
    Cdev {
        chip: PathBuf,
    },
    Null,
}

impl GpioBackend {
    /// Configured with `GPIOHost`.
    pub fn is_remote_gpio(&self) -> bool {
        matches!(self, GpioBackend::Pigpio { remote_gpio: true, .. } | GpioBackend::Rgpio { .. })
    }
}

impl fmt::Display for GpioBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpioBackend::Pigpio { host, port, .. } => write!(f, "pigpiod at {host}:{port}"),
            GpioBackend::Rgpio { host, port } => write!(f, "rgpiod at {host}:{port}"),
            GpioBackend::Cdev { chip } => write!(f, "{}", chip.display()),
            GpioBackend::Null => write!(f, "no GPIO (development mode)"),
        }
    }
}

/// `PIGPIO_ADDR` / `PIGPIO_PORT` from the environment.
pub fn pigpio_target() -> Result<(Option<String>, Option<u16>)> {
    let host = std::env::var("PIGPIO_ADDR").ok().map(|h| h.trim().to_string()).filter(|h| !h.is_empty());
    let port = match std::env::var("PIGPIO_PORT").ok().map(|p| p.trim().to_string()) {
        Some(p) if !p.is_empty() => {
            let port: u32 = p.parse().map_err(|_| anyhow!("PIGPIO_PORT must be a number"))?;
            if !(1..=65535).contains(&port) {
                bail!("PIGPIO_PORT must be between 1 and 65535");
            }
            Some(port as u16)
        }
        _ => None,
    };
    Ok((host, port))
}

/// Whether `PIGPIO_ADDR` points at another machine.
pub fn uses_remote_pigpio(host: Option<&str>) -> bool {
    match host {
        None => false,
        Some(h) if h.eq_ignore_ascii_case("localhost") => false,
        Some(h) => match h.parse::<IpAddr>() {
            Ok(ip) => !ip.is_loopback(),
            Err(_) => true,
        },
    }
}

/// What the environment says about the GPIO, apart from the config file.
#[derive(Debug, Clone, Default)]
pub struct GpioEnv {
    /// `SOMFY_GPIO`: `cdev`, `pigpio` or `none`; unset or empty: automatic.
    pub somfy_gpio: Option<String>,
    /// `PIGPIO_ADDR` / `PIGPIO_PORT`: a pigpiod to use.
    pub pigpio_addr: Option<String>,
    pub pigpio_port: Option<u16>,
    /// Whether this is Linux, which has the GPIO character device.
    pub linux: bool,
}

impl GpioEnv {
    pub fn from_process() -> Result<GpioEnv> {
        let (pigpio_addr, pigpio_port) = pigpio_target()?;
        Ok(GpioEnv {
            somfy_gpio: std::env::var("SOMFY_GPIO").ok(),
            pigpio_addr,
            pigpio_port,
            linux: cfg!(target_os = "linux"),
        })
    }
}

/// Pick the backend from the configuration and the machine we run on.
pub fn select_backend(settings: &Settings) -> Result<GpioBackend> {
    select_backend_with(settings, &GpioEnv::from_process()?)
}

/// In this order: `SOMFY_GPIO=none` (or `GPIOLibrary = none` without a
/// `GPIOHost`) runs without GPIO: everything works, nothing is transmitted (CI,
/// containers on a non-Pi host, MQTT / web UI development). `GPIOHost` uses
/// that Pi. `SOMFY_GPIO=pigpio`, `PIGPIO_ADDR` or `PIGPIO_PORT` use pigpiod.
/// Otherwise Linux uses the GPIO character device on every Pi (ADR-15).
pub fn select_backend_with(settings: &Settings, env: &GpioEnv) -> Result<GpioBackend> {
    let none = |v: &str| v.trim().eq_ignore_ascii_case("none");
    let wanted = env.somfy_gpio.as_deref().map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty());
    match wanted.as_deref() {
        None | Some("none" | "cdev" | "pigpio") => {}
        Some(other) => bail!("SOMFY_GPIO = '{other}': use cdev, pigpio or none"),
    }
    if wanted.as_deref() == Some("none") || (settings.remote_host().is_none() && none(&settings.gpio_library)) {
        return Ok(GpioBackend::Null);
    }
    if let Some(host) = settings.remote_host() {
        let library = settings.gpio_library.trim().to_lowercase();
        return match library.as_str() {
            "pigpio" => Ok(GpioBackend::Pigpio {
                host: host.to_string(),
                port: settings.gpio_port.unwrap_or(DEFAULT_PIGPIO_PORT),
                remote_gpio: true,
                local: false,
            }),
            "rgpio" => Ok(GpioBackend::Rgpio {
                host: host.to_string(),
                port: settings.gpio_port.unwrap_or(DEFAULT_RGPIO_PORT),
            }),
            other => bail!(
                "Unknown GPIOLibrary value '{other}' in operateShutters.conf. \
                 Valid values are: pigpio or rgpio."
            ),
        };
    }
    let pigpio = wanted.as_deref() == Some("pigpio") || env.pigpio_addr.is_some() || env.pigpio_port.is_some();
    if wanted.as_deref() == Some("cdev") || (!pigpio && env.linux) {
        if !env.linux {
            bail!("SOMFY_GPIO = cdev: the GPIO character device is only available on Linux");
        }
        return Ok(GpioBackend::Cdev { chip: PathBuf::new() });
    }
    if !pigpio {
        return Ok(GpioBackend::Null);
    }
    let remote = uses_remote_pigpio(env.pigpio_addr.as_deref());
    Ok(GpioBackend::Pigpio {
        host: env.pigpio_addr.clone().unwrap_or_else(|| "localhost".into()),
        port: env.pigpio_port.unwrap_or(DEFAULT_PIGPIO_PORT),
        remote_gpio: false,
        local: !remote,
    })
}

/// Open a TCP connection with the usual timeouts.
pub fn connect_tcp(host: &str, port: u16, read_timeout: Option<Duration>) -> std::io::Result<TcpStream> {
    let mut last_error = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                stream.set_read_timeout(read_timeout)?;
                stream.set_write_timeout(Some(IO_TIMEOUT))?;
                return Ok(stream);
            }
            Err(e) => last_error = Some(e),
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other(format!("cannot resolve {host}"))))
}

/// Make sure the GPIO backend is usable (Python `startGPIO`). For the
/// character device this also finds the gpiochip of the header.
pub fn start_gpio(backend: &mut GpioBackend) -> Result<()> {
    match backend {
        GpioBackend::Null => {
            info!("No GPIO backend (development mode or GPIOLibrary/SOMFY_GPIO = none): commands are logged, not transmitted");
            console("No GPIO: running in development mode, nothing is transmitted.");
            Ok(())
        }
        GpioBackend::Rgpio { host, port } => {
            let mut conn = rgpio::RgpioConn::connect(host, *port)
                .map_err(|e| remote_error(&format!("rgpiod at {host}:{port}"), e))?;
            let handle = conn.open_header()?;
            let _ = conn.gpiochip_close(handle);
            conn.close();
            let msg = format!("Remote GPIO: using rgpiod at {host}:{port}");
            info!("{msg}");
            console(msg);
            Ok(())
        }
        GpioBackend::Pigpio { host, port, remote_gpio: true, .. } => {
            pigpio::PigpioConn::connect(host, *port)
                .map_err(|e| remote_error(&format!("pigpiod at {host}:{port}"), e))?;
            let msg = format!("Remote GPIO: using pigpiod at {host}:{port}");
            info!("{msg}");
            console(msg);
            Ok(())
        }
        GpioBackend::Pigpio { host, port, local, .. } => {
            if !*local {
                info!("Using remote pigpio daemon at {host}:{port}");
            }
            if pigpio::PigpioConn::connect(host, *port).is_ok() {
                info!("pigpio daemon is available.");
                console("pigpio daemon is available.");
                return Ok(());
            }
            if !*local {
                let msg = "Could not connect to the configured remote pigpio daemon.";
                error!("{msg}");
                bail!(msg);
            }
            info!("Starting local pigpiod.");
            let output = std::process::Command::new("pigpiod").arg("-l").output();
            match output {
                Ok(out) if out.status.success() => {}
                Ok(out) => {
                    let detail = String::from_utf8_lossy(&out.stdout).trim().to_string()
                        + String::from_utf8_lossy(&out.stderr).trim();
                    let detail = if detail.is_empty() { out.status.to_string() } else { detail };
                    let msg = format!("Unable to start pigpiod: {detail}");
                    error!("{msg}");
                    bail!(msg);
                }
                Err(e) => {
                    let msg = format!("Could not connect to pigpio: {e}");
                    error!("{msg}");
                    bail!(msg);
                }
            }
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(100));
                if pigpio::PigpioConn::connect(host, *port).is_ok() {
                    info!("pigpiod started successfully.");
                    console("pigpiod started successfully.");
                    return Ok(());
                }
            }
            let msg = "pigpiod started but the pigpio connection could not be established.";
            error!("{msg}");
            bail!(msg)
        }
        GpioBackend::Cdev { chip } => {
            #[cfg(target_os = "linux")]
            {
                let mut denied = None;
                for candidate in pi_model::header_chip_candidates() {
                    let access = std::fs::OpenOptions::new().read(true).write(true).open(&candidate);
                    if matches!(&access, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied) {
                        info!("gpiochip: no access to {}", candidate.display());
                        denied.get_or_insert(candidate);
                        continue;
                    }
                    match gpiocdev::chip::Chip::from_path(&candidate) {
                        Ok(_) => {
                            let msg =
                                format!("GPIO: using {} (GPIO character device, no pigpiod)", candidate.display());
                            info!("{msg}");
                            console(msg);
                            *chip = candidate;
                            return Ok(());
                        }
                        Err(e) => info!("gpiochip: could not open {}: {e}", candidate.display()),
                    }
                }
                let msg = no_usable_chip(denied.as_deref());
                error!("gpiochip: {msg}");
                bail!(msg)
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = chip;
                bail!("the GPIO character device is only available on Linux")
            }
        }
    }
}

/// Why no gpiochip could be used, and how to get access when that was it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // the character device is Linux only
pub(crate) fn no_usable_chip(denied: Option<&std::path::Path>) -> String {
    match denied {
        Some(path) => format!(
            "no access to {0}: run as root, or give the user the group of the device (stat -c %g {0}; \
             docker run --group-add, Kubernetes supplementalGroups)",
            path.display()
        ),
        None => "no usable gpiochip found".to_string(),
    }
}

fn remote_error(what: &str, e: impl fmt::Display) -> anyhow::Error {
    let msg = format!("Remote GPIO: cannot reach {what}: {e}");
    error!("{msg}");
    anyhow!(msg)
}

/// The transmitter's data line on `backend`.
pub fn open_wave_output(backend: &GpioBackend, gpio: u32) -> Result<Box<dyn WaveOutput>> {
    Ok(match backend {
        GpioBackend::Pigpio { host, port, remote_gpio, .. } => {
            Box::new(pigpio::PigpioWave::new(host.clone(), *port, gpio, *remote_gpio))
        }
        GpioBackend::Rgpio { host, port } => Box::new(rgpio::RgpioWave::new(host.clone(), *port, gpio)),
        #[cfg(target_os = "linux")]
        GpioBackend::Cdev { chip } => Box::new(cdev::CdevWave::new(chip.clone(), gpio)),
        #[cfg(not(target_os = "linux"))]
        GpioBackend::Cdev { .. } => bail!("the GPIO character device is only available on Linux"),
        GpioBackend::Null => Box::new(NullWave),
    })
}

/// The receiver's hardware on `backend`.
pub fn open_rx_hardware(backend: &GpioBackend, pins: SpiPins) -> Result<Box<dyn RxHardware>> {
    match backend {
        GpioBackend::Pigpio { host, port, .. } => Ok(Box::new(pigpio::PigpioRx::open(host, *port, pins)?)),
        GpioBackend::Rgpio { host, port } => Ok(Box::new(rgpio::RgpioRx::open(host, *port, pins)?)),
        #[cfg(target_os = "linux")]
        GpioBackend::Cdev { chip } => Ok(Box::new(cdev::CdevRx::open(chip.clone(), pins)?)),
        #[cfg(not(target_os = "linux"))]
        GpioBackend::Cdev { .. } => bail!("the GPIO character device is only available on Linux"),
        GpioBackend::Null => bail!("no GPIO available on this platform"),
    }
}

/// Development stand-in: logs what would have been sent.
pub struct NullWave;

impl WaveOutput for NullWave {
    fn set_idle_low(&mut self) -> Result<()> {
        Ok(())
    }

    fn send(&mut self, pulses: &[Pulse]) -> Result<()> {
        let total: u64 = pulses.iter().map(|p| p.us as u64).sum();
        log::debug!("(no GPIO) would send {} pulses, {} ms", pulses.len(), total / 1000);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_pigpio_detection() {
        assert!(!uses_remote_pigpio(None));
        assert!(!uses_remote_pigpio(Some("localhost")));
        assert!(!uses_remote_pigpio(Some("127.0.0.1")));
        assert!(!uses_remote_pigpio(Some("::1")));
        assert!(uses_remote_pigpio(Some("192.168.1.5")));
        assert!(uses_remote_pigpio(Some("pi.local")));
    }

    fn linux() -> GpioEnv {
        GpioEnv { linux: true, ..Default::default() }
    }

    fn gpio(value: &str) -> GpioEnv {
        GpioEnv { somfy_gpio: Some(value.into()), ..linux() }
    }

    #[test]
    fn gpio_host_selects_remote_backend() {
        let mut s = Settings { gpio_host: Some(" 10.0.0.2 ".into()), ..Default::default() };
        assert_eq!(
            select_backend_with(&s, &linux()).unwrap(),
            GpioBackend::Pigpio { host: "10.0.0.2".into(), port: 8888, remote_gpio: true, local: false }
        );
        // GPIOHost wins over the choice for the local Pi
        assert!(select_backend_with(&s, &gpio("cdev")).unwrap().is_remote_gpio());
        s.gpio_library = "rgpio".into();
        s.gpio_port = Some(9000);
        assert_eq!(
            select_backend_with(&s, &linux()).unwrap(),
            GpioBackend::Rgpio { host: "10.0.0.2".into(), port: 9000 }
        );
        s.gpio_library = "wiringpi".into();
        assert!(select_backend_with(&s, &linux()).is_err());
    }

    #[test]
    fn every_local_pi_uses_the_rust_character_device() {
        let s = Settings::default();
        let cdev = GpioBackend::Cdev { chip: PathBuf::new() };
        // Pi 1 to 5 alike: no pigpiod unless asked for
        assert_eq!(select_backend_with(&s, &linux()).unwrap(), cdev);
        assert_eq!(select_backend_with(&s, &gpio(" CDEV ")).unwrap(), cdev);
        assert_eq!(select_backend_with(&s, &gpio("")).unwrap(), cdev);
        // not on a Mac: there is no character device
        assert_eq!(select_backend_with(&s, &GpioEnv::default()).unwrap(), GpioBackend::Null);
        assert!(select_backend_with(
            &s,
            &GpioEnv { somfy_gpio: Some("cdev".into()), linux: false, ..Default::default() }
        )
        .is_err());
        assert!(select_backend_with(&s, &gpio("lgpio")).is_err());
    }

    #[test]
    fn pigpiod_only_when_asked_for() {
        let s = Settings::default();
        let local = GpioBackend::Pigpio { host: "localhost".into(), port: 8888, remote_gpio: false, local: true };
        assert_eq!(select_backend_with(&s, &gpio("pigpio")).unwrap(), local);
        let addr = GpioEnv { pigpio_addr: Some("192.168.1.5".into()), pigpio_port: Some(9999), ..linux() };
        assert_eq!(
            select_backend_with(&s, &addr).unwrap(),
            GpioBackend::Pigpio { host: "192.168.1.5".into(), port: 9999, remote_gpio: false, local: false }
        );
        // also on a Mac, to the pigpiod of a Pi
        assert!(matches!(
            select_backend_with(&s, &GpioEnv { linux: false, ..addr }).unwrap(),
            GpioBackend::Pigpio { .. }
        ));
        // SOMFY_GPIO=cdev wins over PIGPIO_ADDR
        let both = GpioEnv { somfy_gpio: Some("cdev".into()), pigpio_addr: Some("localhost".into()), ..linux() };
        assert_eq!(select_backend_with(&s, &both).unwrap(), GpioBackend::Cdev { chip: PathBuf::new() });
    }

    #[test]
    fn a_gpiochip_without_access_says_how_to_get_it() {
        let msg = no_usable_chip(Some(std::path::Path::new("/dev/gpiochip0")));
        assert!(msg.contains("no access to /dev/gpiochip0"), "{msg}");
        assert!(msg.contains("--group-add") && msg.contains("supplementalGroups"), "{msg}");
        assert_eq!(no_usable_chip(None), "no usable gpiochip found");
    }

    #[test]
    fn none_runs_without_gpio() {
        let mut s = Settings::default();
        assert_eq!(select_backend_with(&s, &gpio("NONE")).unwrap(), GpioBackend::Null);
        s.gpio_library = " none ".into();
        assert_eq!(select_backend_with(&s, &linux()).unwrap(), GpioBackend::Null);
        // SOMFY_GPIO=none wins over a remote Pi; GPIOLibrary = none with a
        // GPIOHost is an unknown remote library.
        s.gpio_host = Some("10.0.0.2".into());
        assert_eq!(select_backend_with(&s, &gpio("none")).unwrap(), GpioBackend::Null);
        assert!(select_backend_with(&s, &linux()).is_err());
        assert!(!GpioBackend::Null.is_remote_gpio());
    }
}
