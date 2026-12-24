//! A client for the `rgpiod` socket interface (the protocol the rgpio Python
//! module speaks): a 16-byte header `MAGIC, ext_len (u32), cmd, Q, L, H (u16)`
//! followed by the extension, 16-byte responses whose first word is the
//! signed status, and a notification socket streaming 16-byte reports.
//!
//! rgpiod releases a client's GPIOs when its connection closes, so the
//! transmitter keeps one connection open for as long as the line is used.

use std::fmt;
use std::io::{Read, Write};
use std::net::{Shutdown as NetShutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, Result};
use log::debug;

use super::bitbang::{self, PinIo};
use super::{connect_tcp, EdgeCallback, RxHardware, SpiBus, SpiPins, WaveOutput, IO_TIMEOUT};
use crate::rts::Pulse;

const MAGIC: u32 = 1_818_715_245;

const CMD_GO: u16 = 10;
const CMD_GC: u16 = 11;
const CMD_GSIX: u16 = 12;
const CMD_GSOX: u16 = 13;
const CMD_GSAX: u16 = 14;
const CMD_GSF: u16 = 15;
const CMD_GR: u16 = 19;
const CMD_GW: u16 = 20;
const CMD_GWAVE: u16 = 26;
const CMD_GBUSY: u16 = 27;
const CMD_GDEB: u16 = 29;
const CMD_GIC: u16 = 31;
const CMD_NC: u16 = 71;
const CMD_NOIB: u16 = 117;
const CMD_SBC: u16 = 120;

pub const BOTH_EDGES: u32 = 3;
pub const TX_WAVE: u32 = 1;

/// gpiochip labels of the 40-pin header: Pi 5, Pi 4, Pi 0-3
const HEADER_GPIOCHIP_LABELS: [&str; 3] = ["pinctrl-rp1", "pinctrl-bcm2711", "pinctrl-bcm2835"];
const MAX_GPIOCHIPS: u32 = 32;
/// rgpiod rejects messages over 64 KiB and a pulse takes 24 bytes.
const MAX_PULSES_PER_WAVE: usize = 2500;

#[derive(Debug)]
pub enum RgError {
    /// The link failed: the connection is unusable.
    Io(std::io::Error),
    /// rgpiod answered with an error code.
    Daemon(i32),
}

impl fmt::Display for RgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RgError::Io(e) => write!(f, "{e}"),
            RgError::Daemon(code) => write!(f, "rgpio error {code}"),
        }
    }
}

impl std::error::Error for RgError {}

impl From<std::io::Error> for RgError {
    fn from(e: std::io::Error) -> Self {
        RgError::Io(e)
    }
}

type RgResult<T> = std::result::Result<T, RgError>;

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn command_on(stream: &mut TcpStream, cmd: u16, ext: &[u8], q: u16, l: u16) -> std::io::Result<i32> {
    let mut buf = Vec::with_capacity(16 + ext.len());
    buf.extend_from_slice(&MAGIC.to_le_bytes());
    buf.extend_from_slice(&(ext.len() as u32).to_le_bytes());
    for half in [cmd, q, l, 0] {
        buf.extend_from_slice(&half.to_le_bytes());
    }
    buf.extend_from_slice(ext);
    stream.write_all(&buf)?;
    let mut resp = [0u8; 16];
    stream.read_exact(&mut resp)?;
    Ok(i32::from_le_bytes([resp[0], resp[1], resp[2], resp[3]]))
}

pub struct RgpioConn {
    stream: TcpStream,
    pub host: String,
    pub port: u16,
    notify: Option<RgpioNotify>,
}

impl RgpioConn {
    pub fn connect(host: &str, port: u16) -> Result<RgpioConn> {
        let stream = connect_tcp(host, port, Some(IO_TIMEOUT))
            .map_err(|e| anyhow!("cannot reach rgpiod at {host}:{port}: {e}"))?;
        Ok(RgpioConn { stream, host: host.to_string(), port, notify: None })
    }

    fn command(&mut self, cmd: u16, ext: &[u8], l: u16) -> RgResult<i32> {
        let status = command_on(&mut self.stream, cmd, ext, 0, l)?;
        if status < 0 {
            return Err(RgError::Daemon(status));
        }
        Ok(status)
    }

    fn read_bytes(&mut self, count: usize) -> RgResult<Vec<u8>> {
        let mut buf = vec![0u8; count];
        self.stream.read_exact(&mut buf)?;
        Ok(buf)
    }

    pub fn gpiochip_open(&mut self, chip: u32) -> RgResult<i32> {
        let handle = self.command(CMD_GO, &words(&[chip]), 1)?;
        Ok(handle | ((chip as i32) << 16))
    }

    pub fn gpiochip_close(&mut self, handle: i32) -> RgResult<()> {
        self.command(CMD_GC, &words(&[(handle & 0xffff) as u32]), 1).map(drop)
    }

    /// `(lines, name, label)`
    pub fn chip_info(&mut self, handle: i32) -> RgResult<(u32, String, String)> {
        let count = self.command(CMD_GIC, &words(&[(handle & 0xffff) as u32]), 1)?;
        if count <= 0 {
            return Ok((0, String::new(), String::new()));
        }
        let data = self.read_bytes(count as usize)?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim_end_matches('\0').to_string();
        let lines = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        Ok((lines, text(&data[4..36]), text(&data[36..68])))
    }

    pub fn claim_input(&mut self, handle: i32, gpio: u32) -> RgResult<()> {
        self.command(CMD_GSIX, &words(&[(handle & 0xffff) as u32, 0, gpio]), 3).map(drop)
    }

    pub fn claim_output(&mut self, handle: i32, gpio: u32, level: u32) -> RgResult<()> {
        self.command(CMD_GSOX, &words(&[(handle & 0xffff) as u32, 0, gpio, level]), 4).map(drop)
    }

    pub fn claim_alert(&mut self, handle: i32, gpio: u32, edges: u32, notify_handle: u32) -> RgResult<()> {
        let ext = words(&[(handle & 0xffff) as u32, 0, edges, gpio, notify_handle]);
        self.command(CMD_GSAX, &ext, 5).map(drop)
    }

    pub fn free(&mut self, handle: i32, gpio: u32) -> RgResult<()> {
        self.command(CMD_GSF, &words(&[(handle & 0xffff) as u32, gpio]), 2).map(drop)
    }

    pub fn read(&mut self, handle: i32, gpio: u32) -> RgResult<u8> {
        self.command(CMD_GR, &words(&[(handle & 0xffff) as u32, gpio]), 2).map(|v| v as u8)
    }

    pub fn write(&mut self, handle: i32, gpio: u32, level: u32) -> RgResult<()> {
        self.command(CMD_GW, &words(&[(handle & 0xffff) as u32, gpio, level]), 3).map(drop)
    }

    pub fn set_debounce(&mut self, handle: i32, gpio: u32, micros: u32) -> RgResult<()> {
        self.command(CMD_GDEB, &words(&[(handle & 0xffff) as u32, gpio, micros]), 3).map(drop)
    }

    fn tx_wave_chunk(&mut self, handle: i32, gpio: u32, pulses: &[(u64, u64, u64)]) -> RgResult<()> {
        let q = (3 * pulses.len()) as u16;
        let mut ext = Vec::with_capacity(pulses.len() * 24 + 8);
        for (bits, mask, delay) in pulses {
            ext.extend_from_slice(&bits.to_le_bytes());
            ext.extend_from_slice(&mask.to_le_bytes());
            ext.extend_from_slice(&delay.to_le_bytes());
        }
        ext.extend_from_slice(&words(&[(handle & 0xffff) as u32, gpio]));
        let status = command_on(&mut self.stream, CMD_GWAVE, &ext, q, 2)?;
        if status < 0 {
            return Err(RgError::Daemon(status));
        }
        Ok(())
    }

    /// Queue the waveform, split where needed to fit rgpiod's message size.
    /// Splits follow the longest pulse available (the silent gap between
    /// frames), where a small scheduling delay on the Pi does no harm.
    pub fn tx_wave(&mut self, handle: i32, gpio: u32, mut pulses: &[(u64, u64, u64)]) -> RgResult<()> {
        while pulses.len() > MAX_PULSES_PER_WAVE {
            let split = (1..=MAX_PULSES_PER_WAVE)
                .max_by_key(|&n| (if n > 2 { pulses[n - 1].2 } else { 0 }, n))
                .unwrap_or(MAX_PULSES_PER_WAVE);
            self.tx_wave_chunk(handle, gpio, &pulses[..split])?;
            pulses = &pulses[split..];
        }
        if pulses.is_empty() {
            return Ok(());
        }
        self.tx_wave_chunk(handle, gpio, pulses)
    }

    pub fn tx_busy(&mut self, handle: i32, gpio: u32, kind: u32) -> RgResult<bool> {
        self.command(CMD_GBUSY, &words(&[(handle & 0xffff) as u32, gpio, kind]), 3).map(|b| b != 0)
    }

    pub fn sbc_name(&mut self) -> RgResult<String> {
        let count = self.command(CMD_SBC, &[], 0)?;
        if count <= 0 {
            return Ok(String::new());
        }
        let data = self.read_bytes(count as usize)?;
        Ok(String::from_utf8_lossy(&data).trim_end_matches('\0').to_string())
    }

    /// Open the remote Pi's GPIO header; its chip number is found by label.
    pub fn open_header(&mut self) -> Result<i32> {
        let mut labels = Vec::new();
        for chip in 0..MAX_GPIOCHIPS {
            let handle = match self.gpiochip_open(chip) {
                Ok(h) => h,
                Err(RgError::Daemon(_)) => continue,
                Err(e) => return Err(self.link_error(e)),
            };
            let label = self.chip_info(handle).map_err(|e| self.link_error(e))?.2;
            if HEADER_GPIOCHIP_LABELS.contains(&label.as_str()) {
                return Ok(handle);
            }
            labels.push(label);
            let _ = self.gpiochip_close(handle);
        }
        Err(anyhow!(
            "rgpiod at {}:{}: no Raspberry Pi GPIO header found (accessible gpiochips: {})",
            self.host,
            self.port,
            if labels.is_empty() { "none".to_string() } else { labels.join(", ") }
        ))
    }

    /// Start edge notifications; returns the notification handle for
    /// [`RgpioConn::claim_alert`].
    pub fn start_notify(&mut self, gpio: u32, on_edge: EdgeCallback) -> Result<u32> {
        let notify = RgpioNotify::start(&self.host, self.port, gpio, on_edge)?;
        let handle = notify.handle;
        self.notify = Some(notify);
        Ok(handle)
    }

    pub fn link_error(&self, e: RgError) -> anyhow::Error {
        match e {
            RgError::Io(e) => anyhow!("lost connection to rgpiod at {}:{}: {e}", self.host, self.port),
            other => anyhow!("rgpiod at {}:{}: {other}", self.host, self.port),
        }
    }

    pub fn close(&mut self) {
        if let Some(mut notify) = self.notify.take() {
            let _ = self.command(CMD_NC, &words(&[notify.handle]), 1);
            notify.stop();
        }
        let _ = self.stream.shutdown(NetShutdown::Both);
    }
}

struct RgpioNotify {
    stream: TcpStream,
    handle: u32,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl RgpioNotify {
    fn start(host: &str, port: u16, gpio: u32, mut on_edge: EdgeCallback) -> Result<RgpioNotify> {
        let mut stream = connect_tcp(host, port, None)?;
        let _ = socket2::SockRef::from(&stream).set_keepalive(true);
        let handle = command_on(&mut stream, CMD_NOIB, &[], 0, 0)?;
        if handle < 0 {
            return Err(anyhow!("rgpiod: cannot open a notification handle ({handle})"));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let mut reader = stream.try_clone()?;
        let thread = std::thread::Builder::new().name("rgpio-notify".into()).spawn(move || {
            let mut msg = [0u8; 16];
            while !stop_flag.load(Ordering::Relaxed) {
                if let Err(e) = reader.read_exact(&mut msg) {
                    if !stop_flag.load(Ordering::Relaxed) {
                        debug!("rgpio notification socket closed: {e}");
                    }
                    break;
                }
                let tick_ns = u64::from_le_bytes(msg[0..8].try_into().expect("8 bytes"));
                let (msg_gpio, level, flags) = (msg[9], msg[10], msg[11]);
                if flags == 0 && msg_gpio as u32 == gpio {
                    on_edge(level, tick_ns / 1000);
                }
            }
        })?;
        Ok(RgpioNotify { stream, handle: handle as u32, stop, thread: Some(thread) })
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.stream.shutdown(NetShutdown::Both);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The transmitter's data line on a remote Pi through rgpiod. The line is
/// claimed once as a low output and the claim kept (issue #154).
pub struct RgpioWave {
    host: String,
    port: u16,
    gpio: u32,
    conn: Option<RgpioConn>,
    handle: Option<i32>,
}

impl RgpioWave {
    pub fn new(host: String, port: u16, gpio: u32) -> Self {
        Self { host, port, gpio, conn: None, handle: None }
    }

    fn drop_connection(&mut self) {
        if let Some(mut c) = self.conn.take() {
            c.close();
        }
        self.handle = None;
    }

    fn claim(&mut self) -> Result<(&mut RgpioConn, i32)> {
        if self.conn.is_none() {
            self.conn = Some(RgpioConn::connect(&self.host, self.port)?);
            self.handle = None;
        }
        let conn = self.conn.as_mut().expect("connected");
        if self.handle.is_none() {
            let handle = conn.open_header()?;
            if let Err(e) = conn.claim_output(handle, self.gpio, 0) {
                let _ = conn.gpiochip_close(handle);
                return Err(conn.link_error(e));
            }
            self.handle = Some(handle);
        }
        Ok((conn, self.handle.expect("claimed")))
    }

    fn with_line<T>(&mut self, f: impl FnOnce(&mut RgpioConn, i32, u32) -> RgResult<T>) -> Result<T> {
        let gpio = self.gpio;
        let result = {
            let (conn, handle) = self.claim()?;
            f(conn, handle, gpio).map_err(|e| (matches!(e, RgError::Io(_)), conn.link_error(e)))
        };
        result.map_err(|(link_lost, e)| {
            if link_lost {
                self.drop_connection();
            }
            e
        })
    }
}

impl WaveOutput for RgpioWave {
    fn prepare(&mut self) -> Result<()> {
        let alive = match self.conn.as_mut() {
            Some(c) => c.sbc_name().is_ok(),
            None => false,
        };
        if !alive {
            // Reconnected: the old handle and its claim on the line are gone.
            self.drop_connection();
            self.set_idle_low()?;
        }
        Ok(())
    }

    fn set_idle_low(&mut self) -> Result<()> {
        self.with_line(|conn, h, gpio| conn.write(h, gpio, 0))
    }

    fn send(&mut self, pulses: &[Pulse]) -> Result<()> {
        let wave: Vec<(u64, u64, u64)> = pulses.iter().map(|p| (p.high as u64, 1, p.us as u64)).collect();
        self.with_line(|conn, h, gpio| {
            conn.tx_wave(h, gpio, &wave)?;
            while conn.tx_busy(h, gpio, TX_WAVE)? {
                std::thread::sleep(Duration::from_millis(1));
            }
            conn.write(h, gpio, 0)
        })
    }
}

/// The receiver's hardware on a remote Pi through rgpiod.
pub struct RgpioRx {
    conn: RgpioConn,
    handle: i32,
    pins: SpiPins,
    gpio: Option<u32>,
}

impl RgpioRx {
    pub fn open(host: &str, port: u16, pins: SpiPins) -> Result<RgpioRx> {
        let mut conn = RgpioConn::connect(host, port)?;
        let handle = conn.open_header()?;
        let claim = |conn: &mut RgpioConn| -> RgResult<()> {
            conn.claim_output(handle, pins.sck, 0)?;
            conn.claim_output(handle, pins.mosi, 0)?;
            conn.claim_output(handle, pins.csn, 1)?;
            conn.claim_input(handle, pins.miso)
        };
        if let Err(e) = claim(&mut conn) {
            let err = conn.link_error(e);
            conn.close();
            return Err(err);
        }
        Ok(RgpioRx { conn, handle, pins, gpio: None })
    }
}

impl PinIo for RgpioRx {
    fn write(&mut self, gpio: u32, level: u8) -> Result<()> {
        let h = self.handle;
        self.conn.write(h, gpio, level as u32).map_err(|e| self.conn.link_error(e))
    }

    fn read(&mut self, gpio: u32) -> Result<u8> {
        let h = self.handle;
        self.conn.read(h, gpio).map_err(|e| self.conn.link_error(e))
    }
}

impl SpiBus for RgpioRx {
    fn xfer(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let pins = self.pins;
        bitbang::xfer(self, &pins, data)
    }
}

impl RxHardware for RgpioRx {
    fn spi(&mut self) -> &mut dyn SpiBus {
        self
    }

    fn start_edges(&mut self, gpio: u32, glitch_us: u32, on_edge: EdgeCallback) -> Result<()> {
        let notify_handle = self.conn.start_notify(gpio, on_edge)?;
        let h = self.handle;
        self.conn
            .claim_alert(h, gpio, BOTH_EDGES, notify_handle)
            .and_then(|_| self.conn.set_debounce(h, gpio, glitch_us))
            .map_err(|e| self.conn.link_error(e))?;
        self.gpio = Some(gpio);
        Ok(())
    }

    fn alive(&mut self) -> bool {
        self.conn.sbc_name().is_ok()
    }

    fn close(&mut self) {
        let h = self.handle;
        let pins = [self.pins.sck, self.pins.mosi, self.pins.miso, self.pins.csn];
        for gpio in self.gpio.take().into_iter().chain(pins) {
            let _ = self.conn.free(h, gpio);
        }
        let _ = self.conn.gpiochip_close(h);
        self.conn.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_the_longest_gap() {
        // Reproduce the split choice of the Python implementation.
        let mut pulses = vec![(1u64, 1u64, 640u64); 3000];
        pulses[1999].2 = 30415;
        let split = (1..=MAX_PULSES_PER_WAVE).max_by_key(|&n| (if n > 2 { pulses[n - 1].2 } else { 0 }, n)).unwrap();
        assert_eq!(split, 2000);
    }
}
