//! CC1101 transmitter backend (`RFBackend = cc1101`): an E07-M1101D-SMA or
//! any CC1101 breakout on the Pi's hardware SPI (`/dev/spidevB.D`).
//!
//! For every transmission the radio is reset and configured (the same steps
//! as the python-cc1101 package the Python version used), put into
//! asynchronous serial TX mode at 433.42 MHz, and the RTS waveform is driven
//! into GDO0 by the raw 433 transmitter.

use std::os::fd::AsRawFd;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use spidev::{SpiModeFlags, Spidev, SpidevOptions, SpidevTransfer};

use super::{Raw433Transmitter, Transmitter};
use crate::config::Cc1101Settings;

const CRYSTAL_HZ: f64 = 26e6;
const SPI_MAX_SPEED_HZ: u32 = 55_700;

const WRITE_BURST: u8 = 0x40;
const READ_SINGLE: u8 = 0x80;
const READ_BURST: u8 = 0xC0;

const SRES: u8 = 0x30;
const STX: u8 = 0x35;
const SIDLE: u8 = 0x36;

const IOCFG0: u8 = 0x02;
const PKTCTRL0: u8 = 0x08;
const FREQ2: u8 = 0x0D;
const MDMCFG4: u8 = 0x10;
const MDMCFG3: u8 = 0x11;
const MDMCFG2: u8 = 0x12;
const MCSM0: u8 = 0x18;
const FREND0: u8 = 0x22;
const PATABLE: u8 = 0x3E;

const PARTNUM: u8 = 0x30;
const VERSION: u8 = 0x31;
const MARCSTATE: u8 = 0x35;

const SUPPORTED_PARTNUM: u8 = 0;
const SUPPORTED_VERSIONS: [u8; 2] = [0x04, 0x14];
const MARCSTATE_IDLE: u8 = 0x01;

const MODULATION_ASK_OOK: u8 = 0b011;
const TRANSCEIVE_FIFO: u8 = 0b00;
const TRANSCEIVE_ASYNC: u8 = 0b11;
const SYMBOL_RATE_BAUD: f64 = 1562.5;

#[derive(Debug, Clone)]
pub struct Cc1101Config {
    pub frequency_mhz: f64,
    pub spi_bus: u32,
    pub spi_device: u32,
    pub output_power: u8,
    pub transmit_settle_seconds: f64,
}

impl Cc1101Config {
    pub fn from_settings(s: &Cc1101Settings) -> Result<Self> {
        if !(400.0..=500.0).contains(&s.frequency_mhz) {
            bail!("CC1101Frequency {} MHz out of range; expected 400–500 MHz (Somfy RTS uses 433.42)", s.frequency_mhz);
        }
        if !(0..=255).contains(&s.output_power) {
            bail!("CC1101OutputPower {:#x} out of range; expected 0x00–0xFF", s.output_power);
        }
        if !(0.0..=1.0).contains(&s.transmit_settle_seconds) {
            bail!("CC1101TransmitSettleSeconds {} out of range; expected 0.0–1.0 s", s.transmit_settle_seconds);
        }
        Ok(Self {
            frequency_mhz: s.frequency_mhz,
            spi_bus: s.spi_bus,
            spi_device: s.spi_device,
            output_power: s.output_power as u8,
            transmit_settle_seconds: s.transmit_settle_seconds,
        })
    }

    fn device_path(&self) -> String {
        format!("/dev/spidev{}.{}", self.spi_bus, self.spi_device)
    }
}

/// Register value for a symbol rate: `(mantissa, exponent)`, datasheet §12.
pub fn symbol_rate_registers(baud: f64) -> (u8, u8) {
    let mut exponent = ((baud / CRYSTAL_HZ).log2() + 20.0).floor() as i32;
    let mut mantissa = (baud * 2f64.powi(28) / CRYSTAL_HZ / 2f64.powi(exponent) - 256.0).round() as i32;
    if mantissa == 256 {
        exponent += 1;
        mantissa = 0;
    }
    (mantissa as u8, exponent as u8)
}

/// FREQ2..FREQ0 for a carrier frequency, datasheet §21.
pub fn frequency_registers(hz: f64) -> [u8; 3] {
    let word = (hz / (CRYSTAL_HZ / 65536.0)).round() as u32;
    [(word >> 16) as u8, (word >> 8) as u8, word as u8]
}

struct Radio {
    spi: Spidev,
}

impl Radio {
    fn open(config: &Cc1101Config) -> Result<Radio> {
        let path = config.device_path();
        let mut spi = Spidev::open(&path)
            .with_context(|| format!("Could not access {path}. Enable SPI (dtparam=spi=on) and check permissions"))?;
        // advisory, exclusive, non-blocking lock, released when closed
        if unsafe { libc::flock(spi.inner().as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            bail!("{path} is in use by another process");
        }
        spi.configure(
            &SpidevOptions::new()
                .bits_per_word(8)
                .max_speed_hz(SPI_MAX_SPEED_HZ)
                .mode(SpiModeFlags::SPI_MODE_0)
                .build(),
        )?;
        let mut radio = Radio { spi };
        radio.strobe(SRES)?;
        radio.verify_chip()?;
        radio.configure_defaults()?;
        let state = radio.read_status(MARCSTATE)?;
        if state != MARCSTATE_IDLE {
            bail!("expected marcstate idle (actual: 0x{state:02x})");
        }
        Ok(radio)
    }

    fn xfer(&mut self, tx: &[u8]) -> Result<Vec<u8>> {
        let mut rx = vec![0u8; tx.len()];
        {
            let mut transfer = SpidevTransfer::read_write(tx, &mut rx);
            self.spi.transfer(&mut transfer)?;
        }
        Ok(rx)
    }

    fn strobe(&mut self, cmd: u8) -> Result<()> {
        self.xfer(&[cmd]).map(drop)
    }

    fn read_reg(&mut self, addr: u8) -> Result<u8> {
        Ok(self.xfer(&[addr | READ_SINGLE, 0])?[1])
    }

    fn read_status(&mut self, addr: u8) -> Result<u8> {
        Ok(self.xfer(&[addr | READ_BURST, 0])?[1])
    }

    fn write_burst(&mut self, addr: u8, values: &[u8]) -> Result<()> {
        let mut tx = vec![addr | WRITE_BURST];
        tx.extend_from_slice(values);
        self.xfer(&tx).map(drop)
    }

    fn update_reg(&mut self, addr: u8, keep_mask: u8, bits: u8) -> Result<()> {
        let value = (self.read_reg(addr)? & keep_mask) | bits;
        self.write_burst(addr, &[value])
    }

    fn verify_chip(&mut self) -> Result<()> {
        let partnum = self.read_status(PARTNUM)?;
        if partnum != SUPPORTED_PARTNUM {
            bail!("unexpected chip part number {partnum} (expected: {SUPPORTED_PARTNUM})");
        }
        let version = self.read_status(VERSION)?;
        if !SUPPORTED_VERSIONS.contains(&version) {
            let mut msg = format!("Unsupported chip version 0x{version:02x} (expected one of [0x04, 0x14])");
            if version == 0 {
                msg.push_str(
                    ". Please verify that all required pins are connected and that you \
                     selected the correct SPI bus and chip select line.",
                );
            }
            return Err(anyhow!(msg));
        }
        Ok(())
    }

    fn configure_defaults(&mut self) -> Result<()> {
        self.update_reg(MDMCFG2, 0b1000_1111, MODULATION_ASK_OOK << 4)?; // OOK
        self.update_reg(FREND0, 0b1111_1000, 1)?; // PA index 1 for '1'
        self.update_reg(PKTCTRL0, 0b1011_1111, 0)?; // no data whitening
        self.write_burst(MCSM0, &[0b01_0100])?; // calibrate on IDLE -> RX/TX
        self.write_burst(IOCFG0, &[0x01])?;
        Ok(())
    }

    fn set_transceive_mode(&mut self, mode: u8) -> Result<()> {
        self.update_reg(PKTCTRL0, !0b0011_0000, mode << 4)
    }

    fn configure_transmission(&mut self, config: &Cc1101Config) -> Result<()> {
        self.write_burst(FREQ2, &frequency_registers(config.frequency_mhz * 1e6))?;
        let (mantissa, exponent) = symbol_rate_registers(SYMBOL_RATE_BAUD);
        self.write_burst(MDMCFG3, &[mantissa])?;
        self.update_reg(MDMCFG4, 0b1111_0000, exponent)?;
        // OOK: PATABLE index 0 = off for '0', index 1 = power for '1'
        self.update_reg(FREND0, 0b1111_1000, 1)?;
        self.write_burst(PATABLE, &[0, config.output_power])?;
        Ok(())
    }
}

pub struct Cc1101Transmitter {
    config: Cc1101Config,
    waveform: Raw433Transmitter,
}

impl Cc1101Transmitter {
    pub fn new(config: Cc1101Config, waveform: Raw433Transmitter) -> Self {
        Self { config, waveform }
    }

    fn transmit_inner(&mut self, frame: &[u8; 7], repetition: u32) -> Result<()> {
        let mut radio = Radio::open(&self.config)?;
        radio.configure_transmission(&self.config)?;
        radio.set_transceive_mode(TRANSCEIVE_ASYNC)?;
        radio.strobe(STX)?;
        if self.config.transmit_settle_seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(self.config.transmit_settle_seconds));
        }
        // Back to IDLE even when the waveform fails, or the PA keeps transmitting.
        let result = self.waveform.transmit(frame, repetition);
        let idle = radio.strobe(SIDLE).and_then(|_| radio.set_transceive_mode(TRANSCEIVE_FIFO));
        result.and(idle)
    }
}

impl Transmitter for Cc1101Transmitter {
    fn set_idle_low(&mut self) -> Result<()> {
        self.waveform.set_idle_low()
    }

    fn transmit(&mut self, frame: &[u8; 7], repetition: u32) -> Result<()> {
        self.set_idle_low()?;
        self.transmit_inner(frame, repetition).map_err(|e| anyhow!("CC1101 transmit failed: {e:#}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_values_match_python_cc1101() {
        // 433.42 MHz -> FREQ = 0x10AB85
        assert_eq!(frequency_registers(433.42e6), [0x10, 0xAB, 0x85]);
        // 1562.5 baud -> DRATE_E = 5, DRATE_M = 0xF8 (python-cc1101 math)
        let (m, e) = symbol_rate_registers(1562.5);
        assert_eq!((m, e), (0xF8, 5));
        let real = (256.0 + m as f64) * 2f64.powi(e as i32) * CRYSTAL_HZ / 2f64.powi(28);
        assert!((real - 1562.5).abs() < 5.0, "{m} {e} {real}");
    }
}
