//! somfy2mqtt — operate Somfy RTS shutters from a Raspberry Pi.
//!
//! Rust port of the Python Pi-Somfy / somfy2mqtt project. The crate is split
//! the same way the Python modules were:
//!
//! * [`config`] — `operateShutters.conf` loading and in-place editing
//! * [`shutter`] — RTS frame encoding, rolling codes and the position model
//! * [`scheduler`] — clock / sunrise / sunset based automation
//! * [`mqtt`] — MQTT bridge with Home Assistant discovery
//! * [`webserver`] — REST API and the bundled web UI
//! * [`receiver`] — CC1101 receiver that tracks physical Somfy remotes
//! * [`reload`] — a reload when the config file changes
//! * [`rf`] / [`gpio`] — transmitter backends (raw 433 MHz or CC1101) on top of
//!   pigpiod, rgpiod (remote Pi) or the Linux GPIO character device (Pi 5)

pub mod config;
pub mod gpio;
pub mod health;
pub mod ini;
pub mod logging;
pub mod mqtt;
pub mod receiver;
pub mod reload;
pub mod rf;
pub mod rts;
pub mod scheduler;
pub mod shutdown;
pub mod shutter;
pub mod sun;
pub mod telemetry;
pub mod util;
pub mod webserver;

/// The configuration file shipped with the project, used to seed a missing
/// config file on first start.
pub const DEFAULT_CONFIG: &str = include_str!("../defaultConfig.conf");
