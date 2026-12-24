//! `operateShutters.conf`: loading (Python `MyConfig.LoadConfig`) and the
//! line-based in-place editing that keeps comments intact (`WriteValue` /
//! `RemoveValue`).
//!
//! Settings that never change at runtime live in [`Settings`]; everything the
//! web UI or the transmitter changes (shutters, rolling codes, schedules,
//! remotes, location) lives in [`ConfigData`] behind a lock.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

use anyhow::{anyhow, bail, Result};
use indexmap::IndexMap;
use log::{error, warn};

use crate::ini::{parse_bool, Ini};
use crate::util::{int_of_float, parse_py_float, parse_py_int};

#[derive(Debug, Clone, PartialEq)]
pub struct ShutterConfig {
    pub name: String,
    /// Next rolling code to send.
    pub code: u32,
    /// The duration exactly as written in the config file.
    pub duration: String,
    /// Seconds for a full close.
    pub duration_down: i64,
    /// Seconds for a full open.
    pub duration_up: i64,
    /// The "MY" position stored in the motor, in %.
    pub intermediate_position: Option<i32>,
}

/// One `[Scheduler]` row, as strings, exactly like the Python dict.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleRow {
    pub active: String,
    pub repeat_type: String,
    pub repeat_value: String,
    pub time_type: String,
    pub time_value: String,
    pub shutter_action: String,
    pub shutter_ids: String,
}

impl ScheduleRow {
    pub fn to_config_value(&self) -> String {
        [
            self.active.as_str(),
            &self.repeat_type,
            &self.repeat_value,
            &self.time_type,
            &self.time_value,
            &self.shutter_action,
            &self.shutter_ids,
        ]
        .join(",")
    }
}

#[derive(Debug, Clone)]
pub struct Cc1101Settings {
    pub frequency_mhz: f64,
    pub spi_bus: u32,
    pub spi_device: u32,
    pub output_power: i64,
    pub transmit_settle_seconds: f64,
}

impl Default for Cc1101Settings {
    fn default() -> Self {
        Self { frequency_mhz: 433.42, spi_bus: 0, spi_device: 0, output_power: 0xC6, transmit_settle_seconds: 0.05 }
    }
}

/// `[OpenTelemetry]` values. The standard `OTEL_*` environment variables
/// override them (see `telemetry`).
#[derive(Debug, Clone, PartialEq)]
pub struct OtelSettings {
    pub enabled: bool,
    /// Base URL of the OTLP/HTTP receiver; `/v1/metrics`, `/v1/traces` and
    /// `/v1/logs` are appended.
    pub endpoint: String,
    /// `http/protobuf` or `http/json`
    pub protocol: String,
    /// `key=value,key2=value2`, e.g. an authorization header
    pub headers: String,
    pub service_name: String,
    pub export_interval_seconds: f64,
    pub timeout_seconds: f64,
    pub metrics: bool,
    pub traces: bool,
    pub logs: bool,
}

impl Default for OtelSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "http://localhost:4318".into(),
            protocol: "http/protobuf".into(),
            headers: String::new(),
            service_name: "somfy2mqtt".into(),
            export_interval_seconds: 60.0,
            timeout_seconds: 10.0,
            metrics: true,
            traces: true,
            logs: true,
        }
    }
}

/// `[General]`, `[MQTT]` and `[OpenTelemetry]` values; read once at start-up.
#[derive(Debug, Clone)]
pub struct Settings {
    pub log_location: String,
    /// `LogLevel`; `None` when absent or not a level (then DEBUG, ADR-26).
    pub log_level: Option<log::LevelFilter>,
    /// `LogConsole`: the log lines also on stdout (ADR-26).
    pub log_console: bool,
    pub send_repeat: u32,
    pub use_https: bool,
    pub http_port: u16,
    pub https_port: u16,
    /// Raw TXGPIO value; `None` means the default (GPIO 4).
    pub tx_gpio: Option<i64>,
    pub rf_backend: String,
    pub rts_address: String,
    pub password: String,
    pub rx_gpio: Option<u32>,
    pub rx_spi_sck: Option<u32>,
    pub rx_spi_mosi: Option<u32>,
    pub rx_spi_miso: Option<u32>,
    pub rx_spi_csn: Option<u32>,
    pub gpio_host: Option<String>,
    pub gpio_port: Option<u16>,
    pub gpio_library: String,
    pub mqtt_server: String,
    pub mqtt_port: u16,
    pub mqtt_user: String,
    pub mqtt_password: String,
    pub mqtt_client_id: String,
    pub enable_discovery: bool,
    pub cc1101: Cc1101Settings,
    pub otel: OtelSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            log_location: "/var/log/".into(),
            log_level: None,
            log_console: true,
            send_repeat: 1,
            use_https: false,
            http_port: 80,
            https_port: 443,
            tx_gpio: None,
            rf_backend: "raw_433".into(),
            rts_address: "0x279620".into(),
            password: String::new(),
            rx_gpio: None,
            rx_spi_sck: None,
            rx_spi_mosi: None,
            rx_spi_miso: None,
            rx_spi_csn: None,
            gpio_host: None,
            gpio_port: None,
            gpio_library: "pigpio".into(),
            mqtt_server: String::new(),
            mqtt_port: 1883,
            mqtt_user: String::new(),
            mqtt_password: String::new(),
            mqtt_client_id: "somfy-mqtt-bridge".into(),
            enable_discovery: false,
            cc1101: Cc1101Settings::default(),
            otel: OtelSettings::default(),
        }
    }
}

impl Settings {
    /// The remote Pi whose GPIO header is used, or `None` for the local one.
    pub fn remote_host(&self) -> Option<&str> {
        self.gpio_host.as_deref().map(str::trim).filter(|h| !h.is_empty())
    }
}

#[derive(Debug, Clone, Default)]
pub struct ConfigData {
    pub latitude: f64,
    pub longitude: f64,
    pub shutters: IndexMap<String, ShutterConfig>,
    pub shutters_by_name: IndexMap<String, String>,
    pub schedule: IndexMap<String, ScheduleRow>,
    pub physical_remotes: IndexMap<String, Vec<String>>,
    pub shutter_positions: IndexMap<String, i32>,
}

impl ConfigData {
    /// `(name, id)` pairs sorted by id, the order the Python code used for
    /// MQTT subscriptions and discovery.
    pub fn shutters_by_id(&self) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> =
            self.shutters_by_name.iter().map(|(name, id)| (name.clone(), id.clone())).collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    }
}

pub struct Config {
    path: PathBuf,
    file_lock: Mutex<()>,
    /// What this process last read from or wrote to the file (ADR-27): a
    /// different file was changed by someone else.
    known: Mutex<u64>,
    /// Someone else changed the file before one of our writes took it in.
    changed_by_others: AtomicBool,
    pub settings: Settings,
    data: RwLock<ConfigData>,
}

fn fingerprint(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

// ── reading helpers (Python ReadValue) ──────────────────────────────────────

/// `ReadValue(..., return_type=int)`: `Ok(None)` when absent or `None`.
fn read_int(ini: &Ini, section: &str, key: &str) -> Result<Option<i64>, String> {
    match ini.get(section, key) {
        None => Ok(None),
        Some("None") => Ok(None),
        Some(v) => parse_py_int(v).map(Some).ok_or_else(|| format!("invalid literal for int(): '{v}'")),
    }
}

fn read_float(ini: &Ini, section: &str, key: &str) -> Result<Option<f64>, String> {
    match ini.get(section, key) {
        None => Ok(None),
        Some(v) => parse_py_float(v).map(Some).ok_or_else(|| format!("could not convert string to float: '{v}'")),
    }
}

fn read_bool(ini: &Ini, section: &str, key: &str) -> Result<Option<bool>, String> {
    match ini.get(section, key) {
        None => Ok(None),
        Some(v) => parse_bool(v).map(Some).ok_or_else(|| format!("Not a boolean: {v}")),
    }
}

/// Logs a bad value and falls back to the default, like `ReadValue` did.
fn logged<T>(key: &str, result: Result<Option<T>, String>) -> Option<T> {
    match result {
        Ok(v) => v,
        Err(e) => {
            error!("Error in MyConfig:ReadValue: {key}: {e}");
            None
        }
    }
}

fn read_settings(ini: &Ini) -> (Settings, f64, f64) {
    const G: &str = "General";
    const M: &str = "MQTT";
    let mut s = Settings::default();
    let mut latitude = 51.4769;
    let mut longitude = 0.0;

    if let Some(v) = ini.get(G, "LogLocation") {
        s.log_location = v.to_string();
    }
    if let Some(v) = ini.get(G, "LogLevel") {
        s.log_level = crate::logging::parse_level(v);
        if s.log_level.is_none() {
            error!("Error in MyConfig:ReadValue: LogLevel: not DEBUG, INFO, WARNING or ERROR: '{v}'");
        }
    }
    if let Some(v) = logged("LogConsole", read_bool(ini, G, "LogConsole")) {
        s.log_console = v;
    }
    if let Some(v) = logged("Latitude", read_float(ini, G, "Latitude")) {
        latitude = v;
    }
    if let Some(v) = logged("Longitude", read_float(ini, G, "Longitude")) {
        longitude = v;
    }
    if let Some(v) = logged("SendRepeat", read_int(ini, G, "SendRepeat")) {
        s.send_repeat = v.max(0) as u32;
    }
    if let Some(v) = logged("UseHttps", read_bool(ini, G, "UseHttps")) {
        s.use_https = v;
    }
    if let Some(v) = logged("HTTPPort", read_int(ini, G, "HTTPPort")) {
        s.http_port = v as u16;
    }
    if let Some(v) = logged("HTTPSPort", read_int(ini, G, "HTTPSPort")) {
        s.https_port = v as u16;
    }
    s.tx_gpio = read_int(ini, G, "TXGPIO").ok().flatten();
    if let Some(v) = ini.get(G, "RFBackend") {
        s.rf_backend = v.to_string();
    }
    s.rf_backend = s.rf_backend.trim().to_lowercase();
    if let Some(v) = ini.get(G, "RTS_Address") {
        s.rts_address = v.to_string();
    }
    if let Some(v) = ini.get(G, "Password") {
        s.password = v.to_string();
    }
    let gpio = |key: &str| logged(key, read_int(ini, G, key)).map(|v| v as u32);
    s.rx_gpio = gpio("RXGPIO");
    s.rx_spi_sck = gpio("RXSpiSCK");
    s.rx_spi_mosi = gpio("RXSpiMOSI");
    s.rx_spi_miso = gpio("RXSpiMISO");
    s.rx_spi_csn = gpio("RXSpiCSN");
    s.gpio_host = ini.get(G, "GPIOHost").map(str::to_string);
    s.gpio_port = logged("GPIOPort", read_int(ini, G, "GPIOPort")).map(|v| v as u16);
    if let Some(v) = ini.get(G, "GPIOLibrary") {
        s.gpio_library = v.to_string();
    }

    let cc = &mut s.cc1101;
    if let Some(v) = logged("CC1101Frequency", read_float(ini, G, "CC1101Frequency")) {
        cc.frequency_mhz = v;
    }
    if let Some(v) = logged("CC1101SPIBus", read_int(ini, G, "CC1101SPIBus")) {
        cc.spi_bus = v as u32;
    }
    if let Some(v) = logged("CC1101SPIDevice", read_int(ini, G, "CC1101SPIDevice")) {
        cc.spi_device = v as u32;
    }
    if let Some(v) = logged("CC1101OutputPower", read_int(ini, G, "CC1101OutputPower")) {
        cc.output_power = v;
    }
    if let Some(v) = logged("CC1101TransmitSettleSeconds", read_float(ini, G, "CC1101TransmitSettleSeconds")) {
        cc.transmit_settle_seconds = v;
    }

    if let Some(v) = ini.get(M, "MQTT_Server") {
        s.mqtt_server = v.to_string();
    }
    if let Some(v) = logged("MQTT_Port", read_int(ini, M, "MQTT_Port")) {
        s.mqtt_port = v as u16;
    }
    if let Some(v) = ini.get(M, "MQTT_User") {
        s.mqtt_user = v.to_string();
    }
    if let Some(v) = ini.get(M, "MQTT_Password") {
        s.mqtt_password = v.to_string();
    }
    if let Some(v) = ini.get(M, "MQTT_ClientID") {
        s.mqtt_client_id = v.to_string();
    }
    if let Some(v) = logged("EnableDiscovery", read_bool(ini, M, "EnableDiscovery")) {
        s.enable_discovery = v;
    }

    const O: &str = "OpenTelemetry";
    let o = &mut s.otel;
    let flag = |key: &str, target: &mut bool| {
        if let Some(v) = logged(key, read_bool(ini, O, key)) {
            *target = v;
        }
    };
    flag("Enabled", &mut o.enabled);
    flag("Metrics", &mut o.metrics);
    flag("Traces", &mut o.traces);
    flag("Logs", &mut o.logs);
    for (key, target) in [
        ("Endpoint", &mut o.endpoint),
        ("Protocol", &mut o.protocol),
        ("Headers", &mut o.headers),
        ("ServiceName", &mut o.service_name),
    ] {
        if let Some(v) = ini.get(O, key).map(str::trim).filter(|v| !v.is_empty()) {
            *target = v.to_string();
        }
    }
    if let Some(v) = logged("ExportIntervalSeconds", read_float(ini, O, "ExportIntervalSeconds")) {
        o.export_interval_seconds = v;
    }
    if let Some(v) = logged("TimeoutSeconds", read_float(ini, O, "TimeoutSeconds")) {
        o.timeout_seconds = v;
    }
    (s, latitude, longitude)
}

fn read_shutters(ini: &Ini, data: &mut ConfigData) -> Result<()> {
    for (key, value) in ini.items("Shutters") {
        let fail = |e: &dyn std::fmt::Display| {
            anyhow!("Missing config file or config file entries in Section Shutters for key {key}: {e}")
        };
        let mut p: Vec<String> = value.split(',').map(str::to_string).collect();
        if p.len() < 2 {
            return Err(fail(&"list index out of range"));
        }
        if p[1].trim().to_lowercase() != "true" {
            continue; // soft-deleted
        }
        if p.len() < 3 {
            p.push("10".into());
        } else {
            let d = &p[2];
            let invalid = if d.trim().is_empty() {
                true
            } else {
                let v = int_of_float(d).ok_or_else(|| fail(&format!("could not convert string to float: '{d}'")))?;
                v <= 0 || v >= 600
            };
            if invalid {
                p[2] = "10".into();
            }
        }
        let code = read_int(ini, "ShutterRollingCodes", &key)
            .map_err(|e| fail(&e))?
            .ok_or_else(|| fail(&"no rolling code in [ShutterRollingCodes]"))?;
        let intermediate = read_int(ini, "ShutterIntermediatePositions", &key)
            .ok()
            .flatten()
            .filter(|v| (0..=100).contains(v))
            .map(|v| v as i32);
        if p.len() < 4 {
            p.push(p[2].clone());
        }
        let duration_down =
            int_of_float(&p[2]).ok_or_else(|| fail(&format!("could not convert string to float: '{}'", p[2])))?;
        let duration_up =
            int_of_float(&p[3]).ok_or_else(|| fail(&format!("could not convert string to float: '{}'", p[3])))?;
        let name = p[0].clone();
        data.shutters.insert(
            key.clone(),
            ShutterConfig {
                name: name.clone(),
                code: code.max(0) as u32,
                duration: p[2].clone(),
                duration_down,
                duration_up,
                intermediate_position: intermediate,
            },
        );
        data.shutters_by_name.insert(name, key);
    }
    Ok(())
}

fn read_schedule(ini: &Ini, data: &mut ConfigData) -> Result<()> {
    for (key, value) in ini.items("Scheduler") {
        let p: Vec<&str> = value.split(',').map(str::trim).collect();
        if !matches!(p[0].to_lowercase().as_str(), "active" | "paused") {
            continue;
        }
        if p.len() < 7 {
            bail!("Missing config file or config file entries in Section Scheduler for key {key}: list index out of range");
        }
        data.schedule.insert(
            key,
            ScheduleRow {
                active: p[0].into(),
                repeat_type: p[1].into(),
                repeat_value: p[2].into(),
                time_type: p[3].into(),
                time_value: p[4].into(),
                shutter_action: p[5].into(),
                shutter_ids: p[6].into(),
            },
        );
    }
    Ok(())
}

fn read_remotes_and_positions(ini: &Ini, data: &mut ConfigData) -> Result<()> {
    for (key, value) in ini.items("PhysicalRemotes") {
        data.physical_remotes.insert(key, value.split(',').map(|s| s.trim().to_string()).collect());
    }
    for (key, value) in ini.items("ShutterPositions") {
        let position: i32 = value.trim().parse().map_err(|e| {
            anyhow!("Missing config file or config file entries in Section ShutterPositions for key {key}: {e}")
        })?;
        data.shutter_positions.insert(key, position);
    }
    Ok(())
}

// ── line-based editing (Python WriteValue / RemoveValue) ───────────────────

fn section_header(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.len() >= 3 && t.starts_with('[') && t.ends_with(']') {
        let inner = &t[1..t.len() - 1];
        if !inner.contains(']') {
            return Some(inner);
        }
    }
    None
}

fn line_key(line: &str) -> Option<&str> {
    let eq = line.find('=')?;
    let head = &line[..eq];
    let first = head.trim_start().chars().next()?;
    if first == '#' {
        return None;
    }
    Some(head.trim())
}

/// Set `key = value` in `section` of `text`, creating the section if needed.
pub fn set_value_in_text(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut in_target = false;
    let mut header_line: Option<usize> = None;
    let mut key_line: Option<usize> = None;
    let mut last_data_line: Option<usize> = None;

    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = section_header(line) {
            if in_target {
                break;
            }
            if name.trim().eq_ignore_ascii_case(section) {
                in_target = true;
                header_line = Some(i);
            }
            continue;
        }
        if in_target {
            if line_key(line) == Some(key) {
                key_line = Some(i);
            }
            let stripped = line.trim();
            if !stripped.is_empty() && !stripped.starts_with('#') {
                last_data_line = Some(i);
            }
        }
    }

    if !in_target {
        lines.push(String::new());
        lines.push(format!("[{section}]"));
        header_line = Some(lines.len() - 1);
    }
    let entry = format!("{key} = {value}");
    match key_line {
        Some(i) => lines[i] = entry,
        None => {
            let after = last_data_line.or(header_line).unwrap_or(lines.len() - 1);
            lines.insert(after + 1, entry);
        }
    }
    lines.join("\n") + "\n"
}

/// Remove `key` from `section`; `None` when there is nothing to remove.
pub fn remove_value_in_text(text: &str, section: &str, key: &str) -> Option<String> {
    let mut lines: Vec<&str> = text.lines().collect();
    let mut in_target = false;
    let mut key_line = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = section_header(line) {
            if in_target {
                break;
            }
            if name.trim().eq_ignore_ascii_case(section) {
                in_target = true;
            }
            continue;
        }
        if in_target && line_key(line) == Some(key) {
            key_line = Some(i);
            break;
        }
    }
    let i = key_line?;
    lines.remove(i);
    Some(lines.join("\n") + "\n")
}

fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.flush()?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

impl Config {
    /// Read and validate the config file (Python `LoadConfig`).
    pub fn load(path: impl Into<PathBuf>) -> Result<Config> {
        let path = path.into();
        let text = fs::read_to_string(&path).map_err(|e| anyhow!("cannot read {}: {e}", path.display()))?;
        let ini = Ini::parse(&text);
        let (settings, latitude, longitude) = read_settings(&ini);
        let mut data = ConfigData { latitude, longitude, ..Default::default() };
        read_shutters(&ini, &mut data)?;
        read_schedule(&ini, &mut data)?;
        read_remotes_and_positions(&ini, &mut data)?;
        Ok(Config {
            path,
            file_lock: Mutex::new(()),
            known: Mutex::new(fingerprint(&text)),
            changed_by_others: AtomicBool::new(false),
            settings,
            data: RwLock::new(data),
        })
    }

    /// The fingerprint of the file now, when someone else than this process
    /// changed it since it was read or written here; `None` when not (or it
    /// cannot be read). Under the lock of our writes, so they never count.
    pub fn changed_on_disk(&self) -> Option<u64> {
        let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        let now = fingerprint(&fs::read_to_string(&self.path).ok()?);
        let known = *self.known.lock().unwrap_or_else(|e| e.into_inner());
        (now != known || self.changed_by_others.load(Ordering::Relaxed)).then_some(now)
    }

    /// Our write of `new` replaces `old`: an `old` that we did not know was
    /// changed by someone else, though the write takes their change in.
    fn wrote(&self, old: &str, new: &str) {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if fingerprint(old) != *known {
            self.changed_by_others.store(true, Ordering::Relaxed);
        }
        *known = fingerprint(new);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data(&self) -> RwLockReadGuard<'_, ConfigData> {
        self.data.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn data_mut(&self) -> RwLockWriteGuard<'_, ConfigData> {
        self.data.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn shutter(&self, id: &str) -> Option<ShutterConfig> {
        self.data().shutters.get(id).cloned()
    }

    pub fn has_shutter(&self, id: &str) -> bool {
        self.data().shutters.contains_key(id)
    }

    pub fn shutter_name(&self, id: &str) -> String {
        self.data().shutters.get(id).map(|s| s.name.clone()).unwrap_or_else(|| id.to_string())
    }

    /// Write `key = value` into `section` of the file, atomically.
    pub fn write_value(&self, section: &str, key: &str, value: &str) -> bool {
        let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        let result = fs::read_to_string(&self.path).and_then(|text| {
            let new_text = set_value_in_text(&text, section, key, value);
            atomic_write(&self.path, &new_text)?;
            self.wrote(&text, &new_text);
            Ok(())
        });
        match result {
            Ok(()) => true,
            Err(e) => {
                error!("Error in WriteValue: {e}");
                false
            }
        }
    }

    /// Delete `key` from `section`. Removing an absent key is not an error.
    pub fn remove_value(&self, section: &str, key: &str) -> bool {
        let _guard = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
        let result = fs::read_to_string(&self.path).and_then(|text| match remove_value_in_text(&text, section, key) {
            Some(new_text) => {
                atomic_write(&self.path, &new_text)?;
                self.wrote(&text, &new_text);
                Ok(())
            }
            None => Ok(()),
        });
        match result {
            Ok(()) => true,
            Err(e) => {
                error!("Error in RemoveValue: {e}");
                false
            }
        }
    }

    /// Persist the next rolling code of a shutter. An error when it is not in
    /// the file: then the code that it follows must not be sent, or it would
    /// be sent again after a restart.
    pub fn set_code(&self, id: &str, code: u32) -> Result<()> {
        if !self.write_value("ShutterRollingCodes", id, &code.to_string()) {
            bail!("the rolling code of {id} could not be saved in {}", self.path.display());
        }
        if let Some(s) = self.data_mut().shutters.get_mut(id) {
            s.code = code;
        } else {
            warn!("setCode: unknown shutter {id}");
        }
        Ok(())
    }

    pub fn set_location(&self, lat: f64, lng: f64) {
        self.write_value("General", "Latitude", &lat.to_string());
        self.write_value("General", "Longitude", &lng.to_string());
        let mut data = self.data_mut();
        data.latitude = lat;
        data.longitude = lng;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = "\
[General]
LogLocation = /tmp/
Latitude = 52.1
Longitude = 4.3
SendRepeat = 3
HTTPPort = 8080
TXGPIO = 17
RXGPIO = 26
Password = secret
#GPIOHost = 192.168.1.x

[MQTT]
MQTT_Server = broker
MQTT_Port = 1884
MQTT_User = user
MQTT_Password = pass
EnableDiscovery = true

[Shutters]
0x279621 = Kitchen,True,20
0x279622 = Bedroom,True,30,25
0x279623 = Old,False,20
0x279624 = Office,True,700

[ShutterRollingCodes]
0x279621 = 5
0x279622 = 0x10
0x279624 = 1

[ShutterIntermediatePositions]
0x279621 = 40
0x279622 = 140
0x279624 = None

[Scheduler]
1 = active,weekday,Mon|Tue,clock,07:30,up,0x279621
2 = deleted,once,2024/01/01,clock,12:00,down,0x279621
3 = paused,weekday,Sat,astro,sunset+15,down,0x279621|0x279622

[PhysicalRemotes]
0x27abcd = 0x279621, 0x279622

[ShutterPositions]
0x279621 = 70
";

    pub(crate) fn sample_config() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("operateShutters.conf");
        fs::write(&path, SAMPLE).unwrap();
        let config = Config::load(&path).unwrap();
        (dir, config)
    }

    #[test]
    fn shipped_default_config_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.conf");
        fs::write(&path, crate::DEFAULT_CONFIG).unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.settings.send_repeat, 2);
        assert_eq!(config.settings.tx_gpio, Some(4));
        assert_eq!(config.settings.rx_gpio, None);
        assert!(config.data().shutters.is_empty());
    }

    #[test]
    fn general_and_mqtt_values_are_typed() {
        let (_dir, c) = sample_config();
        let s = &c.settings;
        assert_eq!(s.log_location, "/tmp/");
        assert_eq!(s.send_repeat, 3);
        assert_eq!(s.http_port, 8080);
        assert_eq!(s.tx_gpio, Some(17));
        assert_eq!(s.rx_gpio, Some(26));
        assert_eq!(s.password, "secret");
        assert_eq!(s.remote_host(), None);
        assert_eq!(s.mqtt_server, "broker");
        assert_eq!(s.mqtt_port, 1884);
        assert!(s.enable_discovery);
        assert_eq!(c.data().latitude, 52.1);
    }

    #[test]
    fn shutters_durations_and_positions() {
        let (_dir, c) = sample_config();
        let d = c.data();
        let k = &d.shutters["0x279621"];
        assert_eq!((k.duration_down, k.duration_up, k.code), (20, 20, 5));
        assert_eq!(k.intermediate_position, Some(40));
        let b = &d.shutters["0x279622"];
        assert_eq!((b.duration_down, b.duration_up, b.code), (30, 25, 16));
        assert_eq!(b.intermediate_position, None);
        assert_eq!(d.shutters["0x279624"].duration_down, 10); // out of range
        assert!(!d.shutters.contains_key("0x279623")); // soft-deleted
        assert_eq!(d.shutters_by_name["Bedroom"], "0x279622");
        assert_eq!(d.schedule.len(), 2);
        assert_eq!(d.physical_remotes["0x27abcd"], vec!["0x279621", "0x279622"]);
        assert_eq!(d.shutter_positions["0x279621"], 70);
    }

    #[test]
    fn opentelemetry_section() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.conf");
        fs::write(
            &path,
            "[OpenTelemetry]\nEnabled = True\nEndpoint = http://otel:4318\nProtocol = http/json\n\
             Headers = Authorization=Bearer x\nServiceName = shutters\nExportIntervalSeconds = 15\n\
             TimeoutSeconds = 2.5\nMetrics = True\nTraces = False\nLogs = no\n",
        )
        .unwrap();
        let o = Config::load(&path).unwrap().settings.otel;
        assert_eq!(
            o,
            OtelSettings {
                enabled: true,
                endpoint: "http://otel:4318".into(),
                protocol: "http/json".into(),
                headers: "Authorization=Bearer x".into(),
                service_name: "shutters".into(),
                export_interval_seconds: 15.0,
                timeout_seconds: 2.5,
                metrics: true,
                traces: false,
                logs: false,
            }
        );
    }

    #[test]
    fn opentelemetry_defaults_and_bad_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.conf");
        // a bad value keeps the default, like the other settings
        fs::write(&path, "[OpenTelemetry]\nEnabled = maybe\nEndpoint =\nExportIntervalSeconds = soon\n").unwrap();
        assert_eq!(Config::load(&path).unwrap().settings.otel, OtelSettings::default());
        // the shipped config has the section, disabled
        let shipped = dir.path().join("d.conf");
        fs::write(&shipped, crate::DEFAULT_CONFIG).unwrap();
        let o = Config::load(&shipped).unwrap().settings.otel;
        assert!(!o.enabled);
        assert_eq!(o, OtelSettings::default());
    }

    #[test]
    fn shutter_without_rolling_code_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.conf");
        fs::write(&path, "[Shutters]\n0x1 = A,True,10\n").unwrap();
        assert!(Config::load(&path).is_err());
    }

    #[test]
    fn own_writes_are_no_change_on_disk() {
        let (_dir, cfg) = sample_config();
        assert_eq!(cfg.changed_on_disk(), None, "just loaded");
        assert!(cfg.write_value("General", "Latitude", "52.0"));
        let id = cfg.data().shutters.keys().next().unwrap().clone();
        cfg.set_code(&id, 4242).unwrap();
        assert!(cfg.remove_value("General", "Latitude"));
        assert_eq!(cfg.changed_on_disk(), None, "the rolling code and other own writes never reload");
    }

    #[test]
    fn a_change_by_someone_else_is_seen() {
        let (_dir, cfg) = sample_config();
        let text = fs::read_to_string(cfg.path()).unwrap();
        fs::write(cfg.path(), text.replace("Latitude = ", "Latitude = 1")).unwrap();
        let now = cfg.changed_on_disk().expect("an edit of the file is a change");
        assert_eq!(cfg.changed_on_disk(), Some(now), "the same fingerprint while it stays the same");
    }

    #[test]
    fn a_change_by_someone_else_that_our_write_took_in_is_still_seen() {
        let (_dir, cfg) = sample_config();
        let text = fs::read_to_string(cfg.path()).unwrap();
        fs::write(cfg.path(), format!("{text}\n# edited\n")).unwrap();
        assert!(cfg.write_value("General", "Latitude", "52.0"));
        assert!(cfg.changed_on_disk().is_some());
    }

    #[test]
    fn log_level_and_console_settings() {
        let ini = Ini::parse("[General]\nLogLevel = warning\nLogConsole = False\n");
        let (s, _, _) = read_settings(&ini);
        assert_eq!((s.log_level, s.log_console), (Some(log::LevelFilter::Warn), false));
        let (s, _, _) = read_settings(&Ini::parse("[General]\nLogLevel = loud\n"));
        assert_eq!((s.log_level, s.log_console), (None, true), "a bad level and no LogConsole: the defaults");
    }

    #[test]
    fn write_and_remove_keep_comments_and_survive_reload() {
        let (_dir, c) = sample_config();
        c.set_code("0x279621", 6).unwrap();
        assert!(c.write_value("ShutterPositions", "0x279622", "15"));
        assert!(c.write_value("NewSection", "a", "b"));
        assert!(c.remove_value("PhysicalRemotes", "0x27abcd"));
        assert!(c.remove_value("PhysicalRemotes", "0x27abcd")); // idempotent
        let text = fs::read_to_string(c.path()).unwrap();
        assert!(text.contains("#GPIOHost = 192.168.1.x"));
        assert!(text.contains("[NewSection]\na = b"));
        let again = Config::load(c.path()).unwrap();
        let d = again.data();
        assert_eq!(d.shutters["0x279621"].code, 6);
        assert_eq!(d.shutter_positions["0x279622"], 15);
        assert!(d.physical_remotes.is_empty());
    }

    #[test]
    fn insert_goes_after_last_data_line_of_section() {
        let text = "[A]\nx = 1\n\n# comment\n[B]\ny = 2\n";
        let out = set_value_in_text(text, "a", "z", "3");
        assert_eq!(out, "[A]\nx = 1\nz = 3\n\n# comment\n[B]\ny = 2\n");
        let out = set_value_in_text("[A]\n", "A", "k", "v");
        assert_eq!(out, "[A]\nk = v\n");
    }
}
