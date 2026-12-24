//! Logging, mirroring the Python `SetupLogger`:
//!
//! * the application log goes to `<LogLocation>/operateShutters.log`, rotated
//!   at 50 kB with 5 backups, formatted as
//!   `2024-01-01 12:00:00,123 : [INFO] (MainThread) message`;
//! * "console" messages (start-up diagnostics) are printed unformatted to
//!   stderr.
//!
//! Until the log file is configured, warnings and errors go to stderr so that
//! start-up problems are not lost.
//!
//! An extra sink (the OpenTelemetry log bridge) can be attached; it receives
//! this crate's records only, so an exporter that logs about its own failures
//! cannot feed itself.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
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
}

static LOGGER: Logger = Logger { sink: Mutex::new(None), extra: RwLock::new(None) };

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

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // Our own records at every level; libraries (rumqttc, hyper, ...)
        // only when something goes wrong, like Python silencing werkzeug.
        own_target(metadata.target()) || metadata.level() <= Level::Warn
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
        let mut sink = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        match sink.as_mut() {
            Some(file) => file.write_line(&line),
            None if record.level() <= Level::Warn => eprint!("{line}"),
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

/// Install the logger. Safe to call more than once.
pub fn init() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Debug);
    }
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

    #[test]
    fn extra_sink_gets_own_records_only() {
        let seen: Arc<Mutex<Vec<String>>> = Default::default();
        let logger = Logger { sink: Mutex::new(None), extra: RwLock::new(Some(Box::new(Capture(seen.clone())))) };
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
        let logger = Logger { sink: Mutex::new(Some(RotatingFile::open(&path).unwrap())), extra: RwLock::new(None) };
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
