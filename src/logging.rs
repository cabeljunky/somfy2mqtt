//! Logging, mirroring the Python `SetupLogger`:
//!
//! * the application log goes to `<LogLocation>/operateShutters.log`, rotated
//!   at 50 kB with 5 backups, formatted as
//!   `2024-01-01 12:00:00,123 : [INFO] (MainThread) message`;
//! * the same lines go to the console (stdout), the log of a container
//!   (ADR-26); `LogConsole = False` turns that off;
//! * `LogLevel` (or `SOMFY_LOG_LEVEL`) chooses the level: DEBUG, INFO, WARNING
//!   or ERROR. Libraries only log warnings and errors;
//! * "console" messages (start-up diagnostics) are printed unformatted to
//!   stderr.
//!
//! An extra sink (the OpenTelemetry log bridge) can be attached; it receives
//! this crate's records only, so an exporter that logs about its own failures
//! cannot feed itself.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_BYTES: u64 = 50_000;
const BACKUP_COUNT: u32 = 5;

struct RotatingFile {
    path: PathBuf,
    file: File,
    size: u64,
}

impl RotatingFile {
    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self { path: path.to_path_buf(), file, size })
    }

    fn backup_name(&self, index: u32) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(format!(".{index}"));
        PathBuf::from(name)
    }

    fn rotate(&mut self) -> io::Result<()> {
        for i in (1..BACKUP_COUNT).rev() {
            let src = self.backup_name(i);
            let dst = self.backup_name(i + 1);
            if src.exists() {
                let _ = fs::remove_file(&dst);
                fs::rename(&src, &dst)?;
            }
        }
        let first = self.backup_name(1);
        let _ = fs::remove_file(&first);
        fs::rename(&self.path, &first)?;
        self.file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.size = 0;
        Ok(())
    }

    fn write_line(&mut self, line: &str) {
        if self.size > 0 && self.size + line.len() as u64 >= MAX_BYTES {
            // Like Python's handler: a failed rollover must not kill the app.
            let _ = self.rotate();
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.size += line.len() as u64;
        }
    }
}

struct Logger {
    sink: Mutex<Option<RotatingFile>>,
    extra: RwLock<Option<Box<dyn Log>>>,
    /// The level of this crate's records, as `LevelFilter as usize`.
    level: AtomicUsize,
    console: AtomicBool,
    /// Where the console lines go; `None` is stdout (a test sets a buffer).
    console_to: Mutex<Option<Box<dyn Write + Send>>>,
}

/// The level before `LogLevel` is read: DEBUG, as before there was one.
pub const DEFAULT_LEVEL: LevelFilter = LevelFilter::Debug;

/// `SOMFY_LOG_LEVEL` set the level: `LogLevel` does not change it.
static FROM_ENV: AtomicBool = AtomicBool::new(false);

static LOGGER: Logger = Logger {
    sink: Mutex::new(None),
    extra: RwLock::new(None),
    level: AtomicUsize::new(DEFAULT_LEVEL as usize),
    console: AtomicBool::new(true),
    console_to: Mutex::new(None),
};

/// A level of `LogLevel`, as Python names them; `None` for anything else.
pub fn parse_level(value: &str) -> Option<LevelFilter> {
    match value.trim().to_ascii_uppercase().as_str() {
        "DEBUG" => Some(LevelFilter::Debug),
        "INFO" => Some(LevelFilter::Info),
        "WARNING" | "WARN" => Some(LevelFilter::Warn),
        "ERROR" | "CRITICAL" => Some(LevelFilter::Error),
        _ => None,
    }
}

fn filter_of(value: usize) -> LevelFilter {
    [LevelFilter::Off, LevelFilter::Error, LevelFilter::Warn, LevelFilter::Info, LevelFilter::Debug]
        .get(value)
        .copied()
        .unwrap_or(LevelFilter::Debug)
}

fn own_target(target: &str) -> bool {
    target.starts_with(env!("CARGO_CRATE_NAME"))
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Error => "ERROR",
        Level::Warn => "WARNING",
        Level::Info => "INFO",
        Level::Debug | Level::Trace => "DEBUG",
    }
}

fn thread_name() -> String {
    match std::thread::current().name() {
        Some("main") | None => "MainThread".to_string(),
        Some(name) => name.to_string(),
    }
}

impl Logger {
    fn level(&self) -> LevelFilter {
        filter_of(self.level.load(Ordering::Relaxed))
    }

    fn write_console(&self, line: &str) {
        let mut to = self.console_to.lock().unwrap_or_else(|e| e.into_inner());
        // a closed stdout must not stop the app
        let _ = match to.as_mut() {
            Some(w) => w.write_all(line.as_bytes()),
            None => io::stdout().lock().write_all(line.as_bytes()),
        };
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // Our own records from the chosen level; libraries (rumqttc, hyper,
        // ...) only when something goes wrong, like Python silencing werkzeug.
        let level = self.level();
        metadata.level() <= level && (own_target(metadata.target()) || metadata.level() <= Level::Warn)
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if own_target(record.target()) {
            if let Some(extra) = self.extra.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
                extra.log(record);
            }
        }
        let line = format!(
            "{} : [{}] ({:<10}) {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S,%3f"),
            level_name(record.level()),
            thread_name(),
            record.args()
        );
        if self.console.load(Ordering::Relaxed) {
            self.write_console(&line);
        }
        let mut sink = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        match sink.as_mut() {
            Some(file) => file.write_line(&line),
            // without the console, start-up problems still reach stderr
            None if !self.console.load(Ordering::Relaxed) && record.level() <= Level::Warn => eprint!("{line}"),
            None => {}
        }
    }

    fn flush(&self) {
        if let Some(extra) = self.extra.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            extra.flush();
        }
        if let Some(file) = self.sink.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.file.flush();
        }
    }
}

/// Install the logger. Safe to call more than once. `SOMFY_LOG_LEVEL` sets the
/// level already, for the records before the config file is read.
pub fn init() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Debug);
    }
    if let Some(level) = env_level() {
        set_level(level);
        FROM_ENV.store(true, Ordering::Relaxed);
    }
}

/// The settings of the config file: `LogConsole`, and `LogLevel` unless
/// `SOMFY_LOG_LEVEL` chose the level.
pub fn configure(level: Option<LevelFilter>, console: bool) {
    set_console(console);
    if !FROM_ENV.load(Ordering::Relaxed) {
        set_level(level.unwrap_or(DEFAULT_LEVEL));
    }
}

/// The level of `SOMFY_LOG_LEVEL`, which wins over `LogLevel` (ADR-26).
pub fn env_level() -> Option<LevelFilter> {
    let value = std::env::var("SOMFY_LOG_LEVEL").ok().filter(|v| !v.trim().is_empty())?;
    let level = parse_level(&value);
    if level.is_none() {
        console(format!("SOMFY_LOG_LEVEL={value} is not DEBUG, INFO, WARNING or ERROR: ignored"));
    }
    level
}

/// Log this crate's records from `level` on.
pub fn set_level(level: LevelFilter) {
    LOGGER.level.store(level as usize, Ordering::Relaxed);
}

/// The level that is in use.
pub fn level() -> LevelFilter {
    LOGGER.level()
}

/// Also write every log line to the console (stdout), or not.
pub fn set_console(on: bool) {
    LOGGER.console.store(on, Ordering::Relaxed);
}

/// Send the application log to `path` from now on.
pub fn set_log_file(path: &Path) -> io::Result<()> {
    let file = RotatingFile::open(path)?;
    *LOGGER.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
    Ok(())
}

/// Also send this crate's log records to `sink` (replaces a previous one).
pub fn set_extra_sink(sink: Box<dyn Log>) {
    *LOGGER.extra.write().unwrap_or_else(|e| e.into_inner()) = Some(sink);
}

/// Detach the extra sink (before its provider shuts down).
pub fn clear_extra_sink() {
    LOGGER.extra.write().unwrap_or_else(|e| e.into_inner()).take();
}

/// A message for the console (stderr), unformatted, like the Python
/// `LogConsole`.
pub fn console(message: impl AsRef<str>) {
    eprintln!("{}", message.as_ref());
}

/// Log `message` as critical and return it as an error, like the Python
/// `FatalError`.
pub fn fatal(message: impl Into<String>) -> anyhow::Error {
    let message = message.into();
    log::error!("FATAL: {message}");
    anyhow::anyhow!(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Capture(Arc<Mutex<Vec<String>>>);

    impl Log for Capture {
        fn enabled(&self, _: &Metadata) -> bool {
            true
        }
        fn log(&self, record: &Record) {
            self.0.lock().unwrap().push(format!("{}:{}", record.target(), record.args()));
        }
        fn flush(&self) {}
    }

    /// A buffer that a test can read after the logger wrote to it.
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn test_logger(sink: Option<RotatingFile>, extra: Option<Box<dyn Log>>, console: Option<Buffer>) -> Logger {
        Logger {
            sink: Mutex::new(sink),
            extra: RwLock::new(extra),
            level: AtomicUsize::new(DEFAULT_LEVEL as usize),
            console: AtomicBool::new(console.is_some()),
            console_to: Mutex::new(console.map(|b| Box::new(b) as Box<dyn Write + Send>)),
        }
    }

    fn record(logger: &Logger, target: &str, level: Level, message: &str) {
        logger.log(&Record::builder().target(target).level(level).args(format_args!("{message}")).build());
    }

    #[test]
    fn log_lines_go_to_the_console_and_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        let console = Buffer::default();
        let logger = test_logger(Some(RotatingFile::open(&path).unwrap()), None, Some(console.clone()));
        record(&logger, concat!(env!("CARGO_CRATE_NAME"), "::x"), Level::Info, "to both");
        logger.flush();
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(console.text().contains(" : [INFO] (") && console.text().trim_end().ends_with(") to both"));
        assert_eq!(console.text(), file, "the same line on the console and in the file");
    }

    #[test]
    fn log_level_drops_what_is_below_it() {
        let console = Buffer::default();
        let logger = test_logger(None, None, Some(console.clone()));
        logger.level.store(LevelFilter::Info as usize, Ordering::Relaxed);
        let own = concat!(env!("CARGO_CRATE_NAME"), "::x");
        record(&logger, own, Level::Debug, "debug");
        record(&logger, own, Level::Info, "info");
        record(&logger, "rumqttc", Level::Info, "library info");
        record(&logger, "rumqttc", Level::Warn, "library warning");
        logger.level.store(LevelFilter::Error as usize, Ordering::Relaxed);
        record(&logger, own, Level::Warn, "warning at ERROR");
        record(&logger, "rumqttc", Level::Warn, "library warning at ERROR");
        record(&logger, own, Level::Error, "error");
        let text = console.text();
        let lines: Vec<&str> = text.lines().map(|l| l.rsplit(") ").next().unwrap()).collect();
        assert_eq!(lines, ["info", "library warning", "error"]);
    }

    #[test]
    fn log_levels_have_the_python_names() {
        assert_eq!(parse_level("debug"), Some(LevelFilter::Debug));
        assert_eq!(parse_level(" INFO "), Some(LevelFilter::Info));
        assert_eq!(parse_level("WARNING"), Some(LevelFilter::Warn));
        assert_eq!(parse_level("warn"), Some(LevelFilter::Warn));
        assert_eq!(parse_level("CRITICAL"), Some(LevelFilter::Error));
        assert_eq!(parse_level("verbose"), None);
        for value in 0..=4 {
            assert_eq!(filter_of(value) as usize, value);
        }
    }

    #[test]
    fn without_the_console_no_console_lines() {
        let console = Buffer::default();
        let logger = test_logger(None, None, Some(console.clone()));
        logger.console.store(false, Ordering::Relaxed);
        record(&logger, concat!(env!("CARGO_CRATE_NAME"), "::x"), Level::Error, "only stderr");
        assert_eq!(console.text(), "");
    }

    #[test]
    fn extra_sink_gets_own_records_only() {
        let seen: Arc<Mutex<Vec<String>>> = Default::default();
        let logger = test_logger(None, Some(Box::new(Capture(seen.clone()))), None);
        let own = concat!(env!("CARGO_CRATE_NAME"), "::mqtt");
        for (target, level) in
            [(own, Level::Debug), ("reqwest", Level::Warn), ("rumqttc", Level::Debug), (own, Level::Error)]
        {
            logger.log(&Record::builder().target(target).level(level).args(format_args!("m")).build());
        }
        assert_eq!(*seen.lock().unwrap(), vec![format!("{own}:m"), format!("{own}:m")]);
    }

    #[test]
    fn file_line_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        let logger = test_logger(Some(RotatingFile::open(&path).unwrap()), None, None);
        let own = concat!(env!("CARGO_CRATE_NAME"), "::x");
        logger.log(&Record::builder().target(own).level(Level::Warn).args(format_args!("hello")).build());
        logger.log(&Record::builder().target("hyper").level(Level::Info).args(format_args!("dropped")).build());
        logger.flush();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains(" : [WARNING] (") && text.trim_end().ends_with(") hello"), "{text}");
    }

    #[test]
    fn rotates_when_the_file_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.log");
        let mut file = RotatingFile::open(&path).unwrap();
        let line = "x".repeat(1000) + "\n";
        for _ in 0..120 {
            file.write_line(&line);
        }
        assert!(path.exists());
        assert!(file.backup_name(1).exists());
        assert!(fs::metadata(&path).unwrap().len() < MAX_BYTES);
    }
}
