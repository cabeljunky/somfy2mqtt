//! RF transmitter backends, selected with `RFBackend` in the config:
//!
//! * `raw_433` (default) — a 433.42 MHz ASK/OOK module keyed by a GPIO.
//! * `cc1101` — an E07-M1101D-SMA / CC1101 module over SPI, in asynchronous
//!   transmit mode with the same waveform driven into GDO0 (= `TXGPIO`).

#[cfg(target_os = "linux")]
pub mod cc1101;
pub mod raw433;

use anyhow::{bail, Result};

use crate::config::Settings;
use crate::gpio::{open_wave_output, GpioBackend};

pub use raw433::Raw433Transmitter;

pub trait Transmitter: Send {
    /// Fails when a remote Pi cannot be reached; called before a rolling code
    /// is used up.
    fn prepare(&mut self) -> Result<()> {
        Ok(())
    }
    /// Drive the data line low (at start-up, and before CC1101 transmits).
    fn set_idle_low(&mut self) -> Result<()>;
    /// Send an obfuscated frame `repetition` times (at least once).
    fn transmit(&mut self, frame: &[u8; 7], repetition: u32) -> Result<()>;
}

pub const DEFAULT_TXGPIO: i64 = 4;

/// The configured TX GPIO, validated (Python `Raw433Config`).
pub fn tx_gpio(settings: &Settings) -> Result<u32> {
    let gpio = settings.tx_gpio.unwrap_or(DEFAULT_TXGPIO);
    if !(0..=27).contains(&gpio) {
        bail!("TXGPIO {gpio} is invalid; valid Pi GPIO numbers are 0–27");
    }
    Ok(gpio as u32)
}

pub fn create_transmitter(settings: &Settings, backend: &GpioBackend) -> Result<Box<dyn Transmitter>> {
    let backend_name = settings.rf_backend.trim().to_lowercase();
    if backend.is_remote_gpio() && backend_name == "cc1101" {
        bail!(
            "RFBackend = cc1101 cannot be combined with GPIOHost: the CC1101 \
             transmitter needs the local SPI bus. Use RFBackend = raw_433."
        );
    }
    let raw = Raw433Transmitter::new(open_wave_output(backend, tx_gpio(settings)?)?);
    match backend_name.as_str() {
        "raw_433" => Ok(Box::new(raw)),
        "cc1101" => {
            #[cfg(target_os = "linux")]
            {
                let config = cc1101::Cc1101Config::from_settings(&settings.cc1101)?;
                Ok(Box::new(cc1101::Cc1101Transmitter::new(config, raw)))
            }
            #[cfg(not(target_os = "linux"))]
            {
                drop(raw);
                bail!("RFBackend = cc1101 needs Linux spidev")
            }
        }
        other => bail!(
            "Unknown RFBackend value '{other}' in operateShutters.conf. Valid values are: \
             raw_433 (default, no extra hardware) or cc1101 (E07-M1101D-SMA module, see README §2.2)."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn txgpio_is_validated() {
        let mut s = Settings::default();
        assert_eq!(tx_gpio(&s).unwrap(), 4);
        s.tx_gpio = Some(28);
        assert!(tx_gpio(&s).is_err());
    }

    #[test]
    fn unknown_backend_and_remote_cc1101_are_rejected() {
        let mut s = Settings { rf_backend: "foo".into(), ..Default::default() };
        assert!(create_transmitter(&s, &GpioBackend::Null).is_err());
        s.rf_backend = "cc1101".into();
        let remote = GpioBackend::Rgpio { host: "pi".into(), port: 8889 };
        let err = create_transmitter(&s, &remote).err().unwrap().to_string();
        assert!(err.contains("GPIOHost"), "{err}");
    }
}
