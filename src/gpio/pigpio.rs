//! A client for the `pigpiod` socket interface (the protocol the pigpio
//! Python module speaks): 16-byte commands `cmd, p1, p2, p3` (little-endian
//! u32, `p3` = length of an optional extension), 16-byte responses whose last
//! word is the signed result, and a notification socket streaming 12-byte
//! level reports.

use std::io::{Read, Write};
use std::net::{Shutdown as NetShutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use log::debug;

use super::{connect_tcp, EdgeCallback, RxHardware, SpiBus, SpiPins, WaveOutput, IO_TIMEOUT};
use crate::rts::Pulse;

const CMD_MODES: u32 = 0;
const CMD_WRITE: u32 = 4;
const CMD_BR1: u32 = 10;
const CMD_TICK: u32 = 16;
const CMD_NB: u32 = 19;
const CMD_NC: u32 = 21;
const CMD_WVAG: u32 = 28;
const CMD_WVBSY: u32 = 32;
const CMD_WVCRE: u32 = 49;
const CMD_WVDEL: u32 = 50;
const CMD_WVTX: u32 = 51;
const CMD_WVNEW: u32 = 53;
const CMD_FG: u32 = 97;
const CMD_NOIB: u32 = 99;
const CMD_BSPIC: u32 = 111;
const CMD_BSPIO: u32 = 112;
const CMD_BSPIX: u32 = 113;

pub const INPUT: u32 = 0;
pub const OUTPUT: u32 = 1;

fn encode(cmd: u32, p1: u32, p2: u32, ext: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(16 + ext.len());
    for word in [cmd, p1, p2, ext.len() as u32] {
        buf.extend_from_slice(&word.to_le_bytes());
    }
    buf.extend_from_slice(ext);
    buf
}

fn command_on(stream: &mut TcpStream, cmd: u32, p1: u32, p2: u32, ext: &[u8]) -> std::io::Result<i32> {
    stream.write_all(&encode(cmd, p1, p2, ext))?;
    let mut resp = [0u8; 16];
    stream.read_exact(&mut resp)?;
    Ok(i32::from_le_bytes([resp[12], resp[13], resp[14], resp[15]]))
}

fn check(what: &str, res: i32) -> Result<i32> {
    if res < 0 {
        bail!("pigpio {what} failed with error {res}");
    }
    Ok(res)
}

pub struct PigpioConn {
    stream: TcpStream,
    pub host: String,
    pub port: u16,
}

impl PigpioConn {
    pub fn connect(host: &str, port: u16) -> Result<PigpioConn> {
        let stream = connect_tcp(host, port, Some(IO_TIMEOUT))
            .with_context(|| format!("cannot reach pigpiod at {host}:{port}"))?;
        Ok(PigpioConn { stream, host: host.to_string(), port })
    }

    fn command(&mut self, what: &str, cmd: u32, p1: u32, p2: u32, ext: &[u8]) -> Result<i32> {
        let res = command_on(&mut self.stream, cmd, p1, p2, ext)
            .with_context(|| format!("lost connection to pigpiod at {}:{}", self.host, self.port))?;
        check(what, res)
    }

    pub fn set_mode(&mut self, gpio: u32, mode: u32) -> Result<()> {
        self.command("set_mode", CMD_MODES, gpio, mode, &[]).map(drop)
    }

    pub fn write(&mut self, gpio: u32, level: u32) -> Result<()> {
        self.command("write", CMD_WRITE, gpio, level, &[]).map(drop)
    }

    pub fn tick(&mut self) -> Result<u32> {
        // The tick is an unsigned 32-bit value; don't treat it as an error code.
        let res = command_on(&mut self.stream, CMD_TICK, 0, 0, &[])?;
        Ok(res as u32)
    }

    pub fn wave_add_new(&mut self) -> Result<()> {
        self.command("wave_add_new", CMD_WVNEW, 0, 0, &[]).map(drop)
    }

    /// `(gpio_on mask, gpio_off mask, delay µs)` triples.
    pub fn wave_add_generic(&mut self, pulses: &[(u32, u32, u32)]) -> Result<()> {
        let mut ext = Vec::with_capacity(pulses.len() * 12);
        for (on, off, delay) in pulses {
            ext.extend_from_slice(&on.to_le_bytes());
            ext.extend_from_slice(&off.to_le_bytes());
            ext.extend_from_slice(&delay.to_le_bytes());
        }
        self.command("wave_add_generic", CMD_WVAG, 0, 0, &ext).map(drop)
    }

    pub fn wave_create(&mut self) -> Result<u32> {
        self.command("wave_create", CMD_WVCRE, 0, 0, &[]).map(|w| w as u32)
    }

    pub fn wave_send_once(&mut self, wave_id: u32) -> Result<()> {
        self.command("wave_send_once", CMD_WVTX, wave_id, 0, &[]).map(drop)
    }

    pub fn wave_tx_busy(&mut self) -> Result<bool> {
        self.command("wave_tx_busy", CMD_WVBSY, 0, 0, &[]).map(|b| b != 0)
    }

    pub fn wave_delete(&mut self, wave_id: u32) -> Result<()> {
        self.command("wave_delete", CMD_WVDEL, wave_id, 0, &[]).map(drop)
    }

    pub fn set_glitch_filter(&mut self, gpio: u32, steady_us: u32) -> Result<()> {
        self.command("set_glitch_filter", CMD_FG, gpio, steady_us, &[]).map(drop)
    }

    pub fn bb_spi_open(&mut self, pins: &SpiPins, baud: u32, flags: u32) -> Result<()> {
        let mut ext = Vec::with_capacity(20);
        for word in [pins.miso, pins.mosi, pins.sck, baud, flags] {
            ext.extend_from_slice(&word.to_le_bytes());
        }
        self.command("bb_spi_open", CMD_BSPIO, pins.csn, 0, &ext).map(drop)
    }

    pub fn bb_spi_close(&mut self, csn: u32) -> Result<()> {
        self.command("bb_spi_close", CMD_BSPIC, csn, 0, &[]).map(drop)
    }

    pub fn bb_spi_xfer(&mut self, csn: u32, data: &[u8]) -> Result<Vec<u8>> {
        let count = self.command("bb_spi_xfer", CMD_BSPIX, csn, 0, data)?;
        let mut rx = vec![0u8; count as usize];
        self.stream.read_exact(&mut rx)?;
        Ok(rx)
    }

    fn notify_begin(&mut self, handle: u32, bits: u32) -> Result<()> {
        self.command("notify_begin", CMD_NB, handle, bits, &[]).map(drop)
    }
}

/// Edge notifications for one GPIO, delivered on a background thread.
pub struct PigpioNotify {
    stream: TcpStream,
    handle: u32,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PigpioNotify {
    pub fn start(control: &mut PigpioConn, gpio: u32, mut on_edge: EdgeCallback) -> Result<PigpioNotify> {
        // No read timeout: the notification socket is legitimately silent for
        // long periods. Keepalives detect a dead link instead.
        let mut stream = connect_tcp(&control.host, control.port, None)?;
        let _ = socket2::SockRef::from(&stream).set_keepalive(true);
        let mut last_level = command_on(&mut stream, CMD_BR1, 0, 0, &[])? as u32;
        let handle = check("notify_open", command_on(&mut stream, CMD_NOIB, 0, 0, &[])?)? as u32;
        let bit = 1u32 << gpio;
        control.notify_begin(handle, bit)?;

        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = stream.try_clone()?;
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new().name("pigpio-notify".into()).spawn(move || {
            let mut prev_tick: Option<u32> = None;
            let mut ts: u64 = 0;
            let mut report = [0u8; 12];
            while !stop_flag.load(Ordering::Relaxed) {
                if let Err(e) = reader.read_exact(&mut report) {
                    if !stop_flag.load(Ordering::Relaxed) {
                        debug!("pigpio notification socket closed: {e}");
                    }
                    break;
                }
                let flags = u16::from_le_bytes([report[2], report[3]]);
                let tick = u32::from_le_bytes([report[4], report[5], report[6], report[7]]);
                let level = u32::from_le_bytes([report[8], report[9], report[10], report[11]]);
                if flags != 0 {
                    continue; // watchdog / keep-alive / event reports
                }
                let changed = level ^ last_level;
                last_level = level;
                if changed & bit == 0 {
                    continue;
                }
                if let Some(prev) = prev_tick {
                    ts += tick.wrapping_sub(prev) as u64; // 32-bit wrap safe
                }
                prev_tick = Some(tick);
                on_edge((level & bit != 0) as u8, ts);
            }
        })?;
        Ok(PigpioNotify { stream, handle, stop, thread: Some(thread) })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.stream.write_all(&encode(CMD_NC, self.handle, 0, &[]));
        let _ = self.stream.shutdown(NetShutdown::Both);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PigpioNotify {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The transmitter's data line through pigpiod. Like the Python version, a
/// new connection is made for every transmission.
pub struct PigpioWave {
    host: String,
    port: u16,
    gpio: u32,
    check_link: bool,
}

impl PigpioWave {
    pub fn new(host: String, port: u16, gpio: u32, check_link: bool) -> Self {
        Self { host, port, gpio, check_link }
    }

    fn connect(&self) -> Result<PigpioConn> {
        PigpioConn::connect(&self.host, self.port)
            .map_err(|e| anyhow!("pigpio connection failed — ensure pigpiod is running (sudo pigpiod): {e:#}"))
    }
}

impl WaveOutput for PigpioWave {
    fn prepare(&mut self) -> Result<()> {
        if self.check_link {
            // pigpiod keeps no per-connection state, so reaching it is enough.
            PigpioConn::connect(&self.host, self.port)?;
        }
        Ok(())
    }

    fn set_idle_low(&mut self) -> Result<()> {
        let mut pi = self.connect()?;
        pi.set_mode(self.gpio, OUTPUT)?;
        pi.write(self.gpio, 0)
    }

    fn send(&mut self, pulses: &[Pulse]) -> Result<()> {
        let mut pi = self.connect()?;
        let mask = 1u32 << self.gpio;
        pi.wave_add_new()?;
        pi.set_mode(self.gpio, OUTPUT)?;
        pi.write(self.gpio, 0)?;
        let wave: Vec<(u32, u32, u32)> =
            pulses.iter().map(|p| if p.high { (mask, 0, p.us) } else { (0, mask, p.us) }).collect();
        pi.wave_add_generic(&wave)?;
        let wid = pi.wave_create()?;
        pi.wave_send_once(wid)?;
        while pi.wave_tx_busy()? {
            std::thread::sleep(Duration::from_millis(1));
        }
        pi.wave_delete(wid)
    }
}

/// The receiver's hardware through pigpiod: pigpiod's own bit-banged SPI and
/// daemon-side timestamped edge notifications (µs ticks, so scheduling jitter
/// on our side does not affect decoding).
pub struct PigpioRx {
    conn: PigpioConn,
    csn: u32,
    gpio: Option<u32>,
    notify: Option<PigpioNotify>,
}

impl PigpioRx {
    pub fn open(host: &str, port: u16, pins: SpiPins) -> Result<PigpioRx> {
        let mut conn = PigpioConn::connect(host, port)?;
        // pigpiod keeps the port open when a client dies without closing it
        let _ = conn.bb_spi_close(pins.csn);
        conn.bb_spi_open(&pins, 50_000, 0)?; // SPI mode 0, MSB first
        Ok(PigpioRx { conn, csn: pins.csn, gpio: None, notify: None })
    }
}

impl SpiBus for PigpioRx {
    fn xfer(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        self.conn.bb_spi_xfer(self.csn, data)
    }
}

impl RxHardware for PigpioRx {
    fn spi(&mut self) -> &mut dyn SpiBus {
        self
    }

    fn start_edges(&mut self, gpio: u32, glitch_us: u32, on_edge: EdgeCallback) -> Result<()> {
        self.conn.set_mode(gpio, INPUT)?;
        self.conn.set_glitch_filter(gpio, glitch_us)?; // drop sub-150 µs noise in the daemon
        self.gpio = Some(gpio);
        self.notify = Some(PigpioNotify::start(&mut self.conn, gpio, on_edge)?);
        Ok(())
    }

    fn alive(&mut self) -> bool {
        self.conn.tick().is_ok()
    }

    fn close(&mut self) {
        if let Some(mut n) = self.notify.take() {
            n.stop();
        }
        if let Some(gpio) = self.gpio.take() {
            let _ = self.conn.set_glitch_filter(gpio, 0);
        }
        let _ = self.conn.bb_spi_close(self.csn);
        let _ = self.conn.stream.shutdown(NetShutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_encoding() {
        let buf = encode(CMD_BSPIX, 16, 0, &[0xAA, 0xBB]);
        assert_eq!(&buf[0..4], &113u32.to_le_bytes());
        assert_eq!(&buf[4..8], &16u32.to_le_bytes());
        assert_eq!(&buf[12..16], &2u32.to_le_bytes());
        assert_eq!(&buf[16..], &[0xAA, 0xBB]);
    }
}
