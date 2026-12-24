//! Somfy RTS receiver: configures a CC1101 for 433.42 MHz OOK reception over
//! bit-banged SPI, decodes physical remote presses from the demodulated data
//! on GDO0, and updates the shutter position model.
//!
//! Enabled when `RXGPIO` is set. A TX-pause gate drops edges while we
//! transmit ourselves, and frames from our own addresses are dropped as a
//! second line of defence. Remotes are mapped to shutters in
//! `[PhysicalRemotes]`; unknown remotes are kept for the pairing UI.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use log::{debug, error, info, warn};

use crate::config::Config;
use crate::gpio::{open_rx_hardware, GpioBackend, RxHardware, SpiBus, SpiPins};
use crate::health::Health;
use crate::logging::console;
use crate::rts::{button_name, PressTracker, RtsDecoder, RtsFrame};
use crate::shutdown::Shutdown;
use crate::shutter::Shutter;
use crate::telemetry::{self, Kind, Val};

const REMOTE_CHECK: Duration = Duration::from_secs(10);
const REMOTE_RETRY: Duration = Duration::from_secs(30);
const GLITCH_US: u32 = 150;
const UNKNOWN_REMOTES_MAX: usize = 32;

pub const DEFAULT_SPI_SCK: u32 = 21;
pub const DEFAULT_SPI_MOSI: u32 = 20;
pub const DEFAULT_SPI_MISO: u32 = 19;
pub const DEFAULT_SPI_CSN: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct UnknownRemote {
    pub address: String,
    pub button: u8,
    pub rolling_code: u16,
}

/// Presses from remotes not in `[PhysicalRemotes]`, oldest first.
pub type UnknownRemotes = Arc<Mutex<VecDeque<UnknownRemote>>>;

// ── CC1101 receive configuration ────────────────────────────────────────────

const SRES: u8 = 0x30;
const SRX: u8 = 0x34;
const SIDLE: u8 = 0x36;
const READ: u8 = 0x80;
const STATUS: u8 = 0xC0; // burst bit selects the status-register space
const REG_PARTNUM: u8 = 0x30;
const REG_VERSION: u8 = 0x31;
const REG_RSSI: u8 = 0x34;
const REG_MARCSTATE: u8 = 0x35;
const MARCSTATE_RX: u8 = 0x0D;

/// 26 MHz crystal, 433.42 MHz ASK/OOK, asynchronous serial data out on GDO0,
/// ~100 kHz bandwidth, full LNA/DVGA gain (capping the gain killed all
/// reception on the reference hardware). Validated on real hardware.
pub const CC1101_RX_CONFIG: [(u8, u8, &str); 31] = [
    (0x00, 0x2E, "IOCFG2   GDO2 high impedance (unused, not wired)"),
    (0x02, 0x0D, "IOCFG0   GDO0 = asynchronous serial RX data"),
    (0x06, 0x00, "PKTLEN   unused in infinite-length async mode"),
    (0x07, 0x04, "PKTCTRL1 no address check, no status append"),
    (0x08, 0x32, "PKTCTRL0 asynchronous serial mode, no CRC, infinite length"),
    (0x09, 0x00, "ADDR     unused (no address check)"),
    (0x0A, 0x00, "CHANNR   channel 0, no channel hopping"),
    (0x0B, 0x06, "FSCTRL1  IF = 26MHz*6/2^10 = 152 kHz"),
    (0x0D, 0x10, "FREQ2    FREQ=0x10AB85 = round(433.42MHz * 2^16 / 26MHz)"),
    (0x0E, 0xAB, "FREQ1    -> carrier 433.419995 MHz"),
    (0x0F, 0x85, "FREQ0"),
    (0x10, 0xC7, "MDMCFG4  RX BW 26MHz/(8*(4+0)*2^3) = 101.6 kHz; DRATE_E=7"),
    (0x11, 0x93, "MDMCFG3  DRATE_M=0x93, paired with DRATE_E=7 above"),
    (0x12, 0x3C, "MDMCFG2  DC-blocking filter on, ASK/OOK, MANCHESTER_EN=1, SYNC_MODE=100"),
    (0x13, 0x02, "MDMCFG1  no FEC, minimal preamble (irrelevant in async mode)"),
    (0x14, 0xF8, "MDMCFG0  channel spacing (irrelevant, no channel hopping)"),
    (0x15, 0x47, "DEVIATN  frequency deviation (FSK-only, irrelevant for OOK)"),
    (0x18, 0x18, "MCSM0    auto-calibrate synthesizer on IDLE->RX"),
    (0x19, 0x16, "FOCCFG   frequency offset compensation"),
    (0x1A, 0x1C, "BSCFG    bit synchronization config"),
    (0x1B, 0x03, "AGCCTRL2 full LNA/DVGA gain, 33 dB magnitude target"),
    (0x1C, 0x00, "AGCCTRL1 no relative carrier-sense thresholds"),
    (0x1D, 0x91, "AGCCTRL0 OOK decision boundary 8 dB above noise floor, 16-sample window"),
    (0x21, 0x56, "FREND1   RX front end"),
    (0x22, 0x11, "FREND0   OOK PA table index 1 (TX side unused here)"),
    (0x23, 0xE9, "FSCAL3   frequency synthesizer calibration"),
    (0x24, 0x2A, "FSCAL2   same"),
    (0x25, 0x00, "FSCAL1   same"),
    (0x26, 0x1F, "FSCAL0   same"),
    (0x29, 0x59, "FSTEST"),
    (0x2C, 0x81, "TEST2    RX BW >= 325 kHz value (datasheet threshold)"),
];

/// The two TEST registers that complete the configuration.
const CC1101_RX_CONFIG_TAIL: [(u8, u8, &str); 2] = [
    (0x2D, 0x35, "TEST1    same threshold basis as TEST2"),
    (0x2E, 0x09, "TEST0    VCO selection calibration disabled"),
];

fn rx_config() -> impl Iterator<Item = &'static (u8, u8, &'static str)> {
    CC1101_RX_CONFIG.iter().chain(CC1101_RX_CONFIG_TAIL.iter())
}

/// One-time CC1101 set-up. Proves the radio is there and configured: the
/// version is read, every register write is read back and the RX state is
/// verified — a mis-wired SPI otherwise degrades silently into a deaf
/// receiver.
pub struct Cc1101Rx<'a> {
    spi: &'a mut dyn SpiBus,
}

impl<'a> Cc1101Rx<'a> {
    pub fn new(spi: &'a mut dyn SpiBus) -> Self {
        Self { spi }
    }

    fn strobe(&mut self, cmd: u8) -> Result<u8> {
        let status = self.spi.xfer(&[cmd])?[0];
        if status & 0x80 != 0 {
            bail!("CC1101 status byte 0x{status:02X} reports chip not ready after strobe 0x{cmd:02X}");
        }
        Ok(status)
    }

    fn write_reg(&mut self, addr: u8, value: u8) -> Result<()> {
        self.spi.xfer(&[addr, value]).map(drop)
    }

    fn read_reg(&mut self, addr: u8) -> Result<u8> {
        Ok(self.spi.xfer(&[addr | READ, 0])?[1])
    }

    fn read_status(&mut self, addr: u8) -> Result<u8> {
        Ok(self.spi.xfer(&[addr | STATUS, 0])?[1])
    }

    pub fn configure(&mut self) -> Result<()> {
        self.spi.xfer(&[SRES])?;
        std::thread::sleep(Duration::from_millis(10));

        let partnum = self.read_status(REG_PARTNUM)?;
        let version = self.read_status(REG_VERSION)?;
        if version == 0x00 || version == 0xFF {
            bail!(
                "CC1101 not responding (PARTNUM=0x{partnum:02X} VERSION=0x{version:02X}) — MISO stuck; \
                 check wiring/power. Match module pins by silkscreen label (MOSI may be printed SI, MISO SO)."
            );
        }
        info!("CC1101 detected: PARTNUM=0x{partnum:02X} VERSION=0x{version:02X} (genuine chips report 0x00/0x14; clones vary)");

        for &(addr, value, _) in rx_config() {
            self.write_reg(addr, value)?;
        }
        let mut mismatches = Vec::new();
        for &(addr, value, note) in rx_config() {
            let readback = self.read_reg(addr)?;
            if readback != value {
                let name = note.split_whitespace().next().unwrap_or("");
                mismatches.push(format!("reg 0x{addr:02X} ({name}): wrote 0x{value:02X} read 0x{readback:02X}"));
            }
        }
        if !mismatches.is_empty() {
            bail!("CC1101 register read-back failed — mis-wired SPI? {}", mismatches.join("; "));
        }

        self.strobe(SIDLE)?;
        std::thread::sleep(Duration::from_millis(1));
        self.strobe(SRX)?;
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if self.is_in_rx()? {
                info!("CC1101 configured: 433.42 MHz OOK, async serial data on GDO0");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let state = self.read_status(REG_MARCSTATE)?;
        bail!("CC1101 never entered RX (MARCSTATE=0x{state:02X})")
    }

    pub fn rssi_dbm(&mut self) -> Result<f64> {
        let raw = self.read_status(REG_RSSI)? as i32;
        Ok((if raw >= 128 { raw - 256 } else { raw }) as f64 / 2.0 - 74.0)
    }

    pub fn is_in_rx(&mut self) -> Result<bool> {
        Ok(self.read_status(REG_MARCSTATE)? & 0x1F == MARCSTATE_RX)
    }
}

// ── edge → frame → press pipeline ───────────────────────────────────────────

struct Pipeline {
    decoder: RtsDecoder,
    tracker: PressTracker,
    tx_gated: bool,
}

/// Shared between the edge callback and the receiver thread.
pub struct Decoding {
    config: Arc<Config>,
    shutter: Arc<Shutter>,
    unknown: UnknownRemotes,
    pipeline: Mutex<Pipeline>,
    start: Instant,
}

impl Decoding {
    pub fn new(config: Arc<Config>, shutter: Arc<Shutter>, unknown: UnknownRemotes) -> Self {
        Self {
            config,
            shutter,
            unknown,
            pipeline: Mutex::new(Pipeline {
                decoder: RtsDecoder::new(),
                tracker: PressTracker::default(),
                tx_gated: false,
            }),
            start: Instant::now(),
        }
    }

    fn pipeline(&self) -> std::sync::MutexGuard<'_, Pipeline> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Drop edges while we transmit ourselves (otherwise the receiver decodes
    /// our own frame and its reflections), and resync once TX ends.
    pub fn on_edge(&self, level: u8, ts_us: u64) {
        let pressed = {
            let mut p = self.pipeline();
            if self.shutter.is_transmitting() {
                p.tx_gated = true;
                return;
            }
            if p.tx_gated {
                p.tx_gated = false;
                p.decoder.reset();
            }
            let Some(frame) = p.decoder.on_edge(level, ts_us) else {
                return;
            };
            // Second defence against self-echo (e.g. multipath outside the gate).
            if self.config.has_shutter(&format!("0x{:06x}", frame.address)) {
                return;
            }
            let events = p.tracker.on_frame(frame, self.now());
            if let Some((ended, repeats)) = events.ended {
                log_press_end(&ended, repeats);
            }
            events.pressed
        };
        if let Some(frame) = pressed {
            self.dispatch(&frame);
        }
    }

    pub fn poll(&self) {
        let ended = self.pipeline().tracker.poll(self.now());
        if let Some((frame, repeats)) = ended {
            log_press_end(&frame, repeats);
        }
    }

    pub fn reset(&self) {
        self.pipeline().decoder.reset();
    }

    fn dispatch(&self, frame: &RtsFrame) {
        let address = format!("0x{:06x}", frame.address);
        let shutter_ids = self.config.data().physical_remotes.get(&address).cloned().unwrap_or_default();
        let button = button_name(frame.button);
        telemetry::record_remote_press((!shutter_ids.is_empty()).then_some(address.as_str()), &button);
        let attrs = [
            ("remote.address", Val::from(&address)),
            ("button", Val::from(&button)),
            ("rolling_code", Val::from(i64::from(frame.rolling_code))),
        ];
        let _ = telemetry::span("rf.receive", Kind::Consumer, &attrs, || {
            self.dispatch_in_span(frame, address.clone(), shutter_ids.clone());
            Ok(())
        });
    }

    fn dispatch_in_span(&self, frame: &RtsFrame, address: String, shutter_ids: Vec<String>) {
        if shutter_ids.is_empty() {
            let msg = format!(
                "Receiver: unknown remote {address} pressed {} (code={})",
                button_name(frame.button),
                frame.rolling_code
            );
            info!("{msg}");
            console(msg);
            let mut unknown = self.unknown.lock().unwrap_or_else(|e| e.into_inner());
            if unknown.len() == UNKNOWN_REMOTES_MAX {
                unknown.pop_front();
            }
            unknown.push_back(UnknownRemote { address, button: frame.button, rolling_code: frame.rolling_code });
            return;
        }
        console(format!("Receiver: {address} pressed {} -> {}", button_name(frame.button), shutter_ids.join(", ")));
        for id in shutter_ids {
            if !self.config.has_shutter(&id) {
                warn!("Receiver: [PhysicalRemotes] {address} maps to unknown shutterId {id}");
                continue;
            }
            if let Err(e) = self.shutter.record_external_command(&id, frame.button) {
                error!("Receiver: {e:#}");
            }
        }
    }
}

fn log_press_end(frame: &RtsFrame, repeats: u32) {
    debug!("Receiver: 0x{:06x} {} repeats={repeats}", frame.address, button_name(frame.button));
}

/// Health component name. Not required for readiness: tracking physical
/// remotes is an extra. Hardware set-up over the network and the 30 s retry
/// wait bound the gap between heartbeats.
pub const HEALTH_NAME: &str = "Receiver";
const MAX_SILENCE: Duration = Duration::from_secs(180);

pub struct Receiver {
    config: Arc<Config>,
    backend: GpioBackend,
    shutdown: Arc<Shutdown>,
    health: Arc<Health>,
    decoding: Arc<Decoding>,
    unknown: UnknownRemotes,
}

impl Receiver {
    pub fn new(
        config: Arc<Config>,
        shutter: Arc<Shutter>,
        backend: GpioBackend,
        shutdown: Arc<Shutdown>,
        health: Arc<Health>,
    ) -> Receiver {
        health.register(HEALTH_NAME, MAX_SILENCE, false);
        let unknown: UnknownRemotes = Arc::new(Mutex::new(VecDeque::new()));
        let decoding = Arc::new(Decoding::new(config.clone(), shutter, unknown.clone()));
        Receiver { config, backend, shutdown, health, decoding, unknown }
    }

    pub fn unknown_remotes(&self) -> UnknownRemotes {
        self.unknown.clone()
    }

    pub fn start(self) -> std::io::Result<JoinHandle<()>> {
        std::thread::Builder::new().name("Receiver".into()).spawn(move || self.run())
    }

    fn pins(&self) -> SpiPins {
        let s = &self.config.settings;
        SpiPins {
            sck: s.rx_spi_sck.unwrap_or(DEFAULT_SPI_SCK),
            mosi: s.rx_spi_mosi.unwrap_or(DEFAULT_SPI_MOSI),
            miso: s.rx_spi_miso.unwrap_or(DEFAULT_SPI_MISO),
            csn: s.rx_spi_csn.unwrap_or(DEFAULT_SPI_CSN),
        }
    }

    fn start_hardware(&self) -> Result<Box<dyn RxHardware>> {
        let rx_gpio = self.config.settings.rx_gpio.unwrap_or_default();
        let mut hw = open_rx_hardware(&self.backend, self.pins())?;
        let result = (|| {
            let msg = format!("Receiver: connected to {}", self.backend);
            info!("{msg}");
            console(msg);
            Cc1101Rx::new(hw.spi()).configure()?;
            console("Receiver: CC1101 configured");
            let decoding = self.decoding.clone();
            hw.start_edges(rx_gpio, GLITCH_US, Box::new(move |level, ts| decoding.on_edge(level, ts)))?;
            let msg = format!("Receiver: listening on GPIO {rx_gpio}");
            info!("{msg}");
            console(msg);
            Ok(())
        })();
        match result {
            Ok(()) => Ok(hw),
            Err(e) => {
                hw.close();
                Err(e)
            }
        }
    }

    fn run(self) {
        let remote = self.backend.is_remote_gpio();
        let mut last_error: Option<String> = None;
        while !self.shutdown.is_set() {
            self.health.beat(HEALTH_NAME);
            let mut hw = match self.start_hardware() {
                Ok(hw) => hw,
                Err(e) => {
                    let e = format!("{e:#}");
                    if !remote {
                        let msg = format!("Receiver: hardware init failed — receiver disabled: {e}");
                        error!("{msg}");
                        console(msg);
                        self.health.deregister(HEALTH_NAME);
                        return;
                    }
                    if last_error.as_deref() != Some(e.as_str()) {
                        let msg = format!("Receiver: remote hardware init failed — will keep retrying: {e}");
                        error!("{msg}");
                        console(msg);
                        self.health.set_ready(HEALTH_NAME, false, format!("retrying: {e}"));
                        last_error = Some(e);
                    }
                    self.shutdown.wait(REMOTE_RETRY);
                    continue;
                }
            };
            last_error = None;
            self.health.set_ready(HEALTH_NAME, true, format!("listening via {}", self.backend));
            self.listen(hw.as_mut(), remote);
            self.health.set_ready(HEALTH_NAME, false, "reconnecting");
            hw.close();
            self.decoding.reset();
        }
        info!("RTS Receiver stopped");
    }

    /// Poll until shutdown, or until the link to a remote Pi is lost.
    fn listen(&self, hw: &mut dyn RxHardware, remote: bool) {
        let mut next_check = Instant::now() + REMOTE_CHECK;
        while !self.shutdown.wait(Duration::from_millis(200)) {
            self.health.beat(HEALTH_NAME);
            self.decoding.poll();
            if remote && Instant::now() >= next_check {
                if !hw.alive() {
                    let msg = format!("Receiver: lost connection to {} — reconnecting", self.backend);
                    error!("{msg}");
                    console(msg);
                    return;
                }
                next_check = Instant::now() + REMOTE_CHECK;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rts::{build_frame, frame_to_pulses, pulses_to_edges, BUTTON_DOWN, BUTTON_UP};
    use crate::shutter::tests::{fixture, SID};

    fn feed(d: &Decoding, address: u32, button: u8, code: u16, start: u64) {
        let edges = pulses_to_edges(&frame_to_pulses(&build_frame(address, button, code), 2), start);
        for (level, ts) in edges {
            d.on_edge(level, ts);
        }
    }

    #[test]
    fn known_remote_moves_mapped_shutters_once_per_press() {
        let f = fixture(Some(0), None, 1, false);
        f.config.data_mut().physical_remotes.insert("0x27abcd".into(), vec![SID.into(), "0x404040".into()]);
        let d = Decoding::new(f.config.clone(), f.shutter.clone(), Default::default());
        feed(&d, 0x27ABCD, BUTTON_UP, 5, 0);
        assert_eq!(*f.movements.lock().unwrap(), vec!["opening"]); // 2 frames, 1 press
        f.tasks.run_pending();
        assert_eq!(f.shutter.get_position(SID), Some(100));
        assert!(f.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn unknown_remote_is_remembered_and_own_address_dropped() {
        let f = fixture(Some(0), None, 1, false);
        let unknown: UnknownRemotes = Default::default();
        let d = Decoding::new(f.config.clone(), f.shutter.clone(), unknown.clone());
        feed(&d, 0x123456, BUTTON_DOWN, 77, 0);
        feed(&d, 0x279621, BUTTON_DOWN, 78, 10_000_000); // our own shutter's address
        let list = unknown.lock().unwrap().clone();
        assert_eq!(list, vec![UnknownRemote { address: "0x123456".into(), button: BUTTON_DOWN, rolling_code: 77 }]);
        assert!(f.movements.lock().unwrap().is_empty());
    }

    #[test]
    fn config_table_is_complete() {
        assert_eq!(rx_config().count(), 33);
        assert_eq!(rx_config().last().unwrap().0, 0x2E);
    }

    struct FakeCc1101 {
        regs: [u8; 0x30],
        marcstate: u8,
    }

    impl SpiBus for FakeCc1101 {
        fn xfer(&mut self, data: &[u8]) -> Result<Vec<u8>> {
            let header = data[0];
            let addr = header & 0x3F;
            if data.len() == 1 {
                if addr == SRX {
                    self.marcstate = MARCSTATE_RX;
                }
                return Ok(vec![0x0F]);
            }
            let value = if header & STATUS == STATUS && addr >= 0x30 {
                match addr {
                    REG_VERSION => 0x14,
                    REG_MARCSTATE => self.marcstate,
                    _ => 0,
                }
            } else if header & READ != 0 {
                self.regs[addr as usize]
            } else {
                self.regs[addr as usize] = data[1];
                0
            };
            Ok(vec![0x0F, value])
        }
    }

    #[test]
    fn configures_and_verifies_the_radio() {
        let mut radio = FakeCc1101 { regs: [0; 0x30], marcstate: 1 };
        Cc1101Rx::new(&mut radio).configure().unwrap();
        assert_eq!(radio.regs[0x0D], 0x10);
        assert_eq!(radio.marcstate, MARCSTATE_RX);
    }
}
