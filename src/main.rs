//! `somfy2mqtt` — operate Somfy RTS shutters from a Raspberry Pi: command
//! line, schedule, web UI and MQTT / Home Assistant. Amazon Echo goes through
//! Home Assistant (ADR-19); `-echo` is still accepted, and does nothing.
//!
//! Command line compatible with the Python `operateShutters.py`.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use log::{error, info, warn};

use somfy2mqtt::config::Config;
use somfy2mqtt::gpio::{select_backend, start_gpio, GpioBackend};
use somfy2mqtt::health::{Health, Probe};
use somfy2mqtt::logging::{self, console};
use somfy2mqtt::mqtt::Mqtt;
use somfy2mqtt::receiver::{Receiver, UnknownRemotes};
use somfy2mqtt::reload;
use somfy2mqtt::rf::create_transmitter;
use somfy2mqtt::scheduler::{Schedule, Scheduler, WEEKDAYS};
use somfy2mqtt::shutdown::Shutdown;
use somfy2mqtt::shutter::{Shutter, SystemClock, ThreadSpawner, BUTTON_DOWN, BUTTON_PROG, BUTTON_STOP, BUTTON_UP};
use somfy2mqtt::telemetry::{self, source, Kind, Telemetry, TelemetryConfig, Val};
use somfy2mqtt::webserver::{self, WebState};
use somfy2mqtt::DEFAULT_CONFIG;

const USAGE: &str = "\
usage: somfy2mqtt [-h] [-config CONFIGFILE] [-up] [-down] [-stop] [-program]
                  [-press BTN [BTN ...]] [-long] [-demo]
                  [-duskdawn DUSKDAWN DUSKDAWN] [-auto] [-echo] [-mqtt]
                  [-html DIR] [-healthcheck [PROBE]] [shutterName]

operate Somfy Shutters.

positional arguments:
  shutterName           Name of the Shutter

options:
  -h, -help             show this help message and exit
  -config, -c CONFIGFILE
                        Name of the Config File (incl full Path)
  -up, -u               Raise the Shutter
  -down, -d             lower the Shutter
  -stop, -s             stop the Shutter
  -program, -p          program a new Shutter
  -press BTN [BTN ...]  Simulate a press of the specified remote buttons ('up',
                        'down', 'stop'/'my', and 'program'). You can specify
                        multiple buttons to activate setup operations. This
                        does not update the known state of the blinds, so
                        should not be used for ordinary raise and lower
                        operations.
  -long                 When used with the -press option, simulates a long
                        press, instead of a short press.
  -demo                 lower the Shutter, Stop after 7 second, then raise the
                        Shutter
  -duskdawn, -dd DUSKDAWN DUSKDAWN
                        Automatically lower the shutter at sunset and rise the
                        shutter at sunrise, provide the evening delay and
                        morning delay in minutes each
  -auto, -a             Run schedule based on config. Also will start up the
                        web-server which can be used to setup the schedule.
  -echo, -e             Ignored: Amazon Echo is no longer built in; use Home
                        Assistant (MQTT discovery) with its Alexa integration
  -mqtt, -m             Enable MQTT integration
  -html DIR             Directory of the web UI files (default: $SOMFY_HTML_DIR,
                        then html/ next to the executable, then ./html)
  -healthcheck [PROBE]  Query a running instance on 127.0.0.1:HTTPPort and
                        exit 0 when the probe passes: startup, live (default)
                        or ready. Same as GET /startupz, /livez, /readyz.

The config file defaults to $CONFIG, then ./operateShutters.conf.
";

#[derive(Debug, Default, PartialEq)]
struct Args {
    shutter_name: String,
    config_file: Option<PathBuf>,
    up: bool,
    down: bool,
    stop: bool,
    program: bool,
    press: Vec<String>,
    long: bool,
    demo: bool,
    duskdawn: Option<(i64, i64)>,
    auto: bool,
    echo: bool,
    mqtt: bool,
    html: Option<PathBuf>,
    help: bool,
    healthcheck: Option<Probe>,
}

fn is_number(s: &str) -> bool {
    s.parse::<i64>().is_ok()
}

fn parse_args(raw: impl IntoIterator<Item = String>) -> Result<Args> {
    let raw: Vec<String> = raw.into_iter().collect();
    let mut args = Args::default();
    let mut positional = Vec::new();
    let mut i = 0;
    let value = |i: &mut usize, name: &str| -> Result<String> {
        *i += 1;
        raw.get(*i).cloned().ok_or_else(|| anyhow!("argument {name}: expected one argument"))
    };
    while i < raw.len() {
        let arg = raw[i].as_str();
        if !arg.starts_with('-') || arg == "-" || is_number(arg) {
            positional.push(arg.to_string());
            i += 1;
            continue;
        }
        // accept single- and double-dash spellings
        let name = arg.strip_prefix("--").unwrap_or(&arg[1..]);
        let (name, inline) = match name.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (name, None),
        };
        match name {
            "h" | "help" => args.help = true,
            "healthcheck" => {
                let probe = match inline.as_deref().or(raw.get(i + 1).map(String::as_str)).and_then(Probe::parse) {
                    Some(p) => {
                        if inline.is_none() {
                            i += 1;
                        }
                        p
                    }
                    None if inline.is_some() => bail!("argument -healthcheck: choose from startup, live, ready"),
                    None => Probe::Live,
                };
                args.healthcheck = Some(probe);
            }
            "config" | "c" => {
                args.config_file = Some(PathBuf::from(inline.map(Ok).unwrap_or_else(|| value(&mut i, "-config"))?))
            }
            "html" => args.html = Some(PathBuf::from(inline.map(Ok).unwrap_or_else(|| value(&mut i, "-html"))?)),
            "up" | "u" => args.up = true,
            "down" | "d" => args.down = true,
            "stop" | "s" => args.stop = true,
            "program" | "p" => args.program = true,
            "long" => args.long = true,
            "demo" => args.demo = true,
            "auto" | "a" => args.auto = true,
            "echo" | "e" => args.echo = true,
            "mqtt" | "m" => args.mqtt = true,
            "press" => {
                let mut buttons = Vec::new();
                while let Some(next) = raw.get(i + 1) {
                    if next.starts_with('-') {
                        break;
                    }
                    buttons.push(next.clone());
                    i += 1;
                }
                if buttons.is_empty() {
                    bail!("argument -press: expected at least one argument");
                }
                for b in &buttons {
                    if !matches!(b.as_str(), "up" | "down" | "stop" | "my" | "program") {
                        bail!("argument -press: invalid button '{b}' (choose from up, down, stop, my, program)");
                    }
                }
                args.press = buttons;
            }
            "duskdawn" | "dd" => {
                let mut nums = [0i64; 2];
                for n in &mut nums {
                    let v = value(&mut i, "-duskdawn")?;
                    *n = v.parse().map_err(|_| anyhow!("argument -duskdawn/-dd: invalid int value: '{v}'"))?;
                }
                args.duskdawn = Some((nums[0], nums[1]));
            }
            _ => bail!("unrecognized arguments: {arg}"),
        }
        i += 1;
    }
    if positional.len() > 1 {
        bail!("unrecognized arguments: {}", positional[1..].join(" "));
    }
    args.shutter_name = positional.pop().unwrap_or_default();
    Ok(args)
}

/// `true` when another instance holds the lock.
#[cfg(unix)]
fn is_loaded(config: &Config, config_file: &Path) -> Result<Option<File>> {
    use std::os::fd::AsRawFd;
    let path = if config.settings.remote_host().is_some() {
        // /var/lock may not be writable without root; the config directory
        // has to be, as rolling codes are saved there.
        PathBuf::from(format!("{}.lock", config_file.display()))
    } else {
        PathBuf::from("/var/lock/somfy2mqtt")
    };
    let file = match File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            let fallback = PathBuf::from(format!("{}.lock", config_file.display()));
            warn!("cannot create lock file {}: {e}; using {}", path.display(), fallback.display());
            File::create(&fallback).with_context(|| format!("cannot create lock file {}", fallback.display()))?
        }
    };
    // SAFETY: valid open descriptor owned by `file`.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(None);
    }
    Ok(Some(file))
}

#[cfg(not(unix))]
fn is_loaded(_: &Config, config_file: &Path) -> Result<Option<File>> {
    Ok(Some(File::create(format!("{}.lock", config_file.display()))?))
}

fn find_html_dir(flag: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = flag {
        return dir;
    }
    if let Some(dir) = std::env::var_os("SOMFY_HTML_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("html"))) {
        if dir.join("index.html").is_file() {
            return dir;
        }
    }
    PathBuf::from("html")
}

/// Waits for SIGINT / SIGTERM, then triggers the shutdown; SIGHUP is a reload
/// (ADR-27).
fn install_signal_handlers(
    runtime: &tokio::runtime::Runtime,
    shutdown: Arc<Shutdown>,
    tx: tokio::sync::watch::Sender<bool>,
) {
    runtime.spawn(async move {
        let ctrl_c = tokio::signal::ctrl_c();
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            match (signal(SignalKind::terminate()), signal(SignalKind::hangup())) {
                (Ok(mut term), Ok(mut hup)) => {
                    tokio::select! {
                        _ = ctrl_c => {},
                        _ = term.recv() => {},
                        _ = hup.recv() => {
                            info!("SIGHUP: reloading");
                            reload::request();
                        },
                    }
                }
                _ => {
                    let _ = ctrl_c.await;
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = ctrl_c.await;
        }
        error!("operateShutters Shutdown");
        shutdown.trigger();
        let _ = tx.send(true);
    });
}

/// Looks at the config file; a change by someone else that loads stops the
/// app for a reload (ADR-27).
fn watch_config(
    config: Arc<Config>,
    shutdown: Arc<Shutdown>,
    tx: tokio::sync::watch::Sender<bool>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("ConfigWatch".into()).spawn(move || {
        let mut watcher = reload::Watcher::default();
        while !shutdown.wait(reload::INTERVAL) {
            if watcher.look(&config) == reload::Look::Reload {
                reload::request();
                shutdown.trigger();
                let _ = tx.send(true);
                return;
            }
        }
    })
}

/// Start again in this process with the same arguments: the new config, and
/// in a container still PID 1. The lock file and the sockets close on exec.
#[cfg(unix)]
fn restart() -> Result<ExitCode> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    info!("Reloading: starting again with the new config");
    log::logger().flush();
    let e = std::process::Command::new(exe).args(std::env::args_os().skip(1)).exec();
    Err(anyhow!("cannot start again for the reload: {e}"))
}

#[cfg(not(unix))]
fn restart() -> Result<ExitCode> {
    Err(anyhow!("a reload needs a restart: start somfy2mqtt again"))
}

/// Ask a running instance for a probe endpoint on 127.0.0.1:HTTPPort.
/// Needs no shell or HTTP client in the (distroless) container image.
fn healthcheck(config_file: &Path, probe: Probe) -> ExitCode {
    use std::io::{Read, Write};
    let check = || -> Result<()> {
        let config = Config::load(config_file)?;
        let port = config.settings.http_port;
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(8))?;
        stream.set_read_timeout(Some(Duration::from_secs(8)))?;
        let request = format!("GET {} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n", probe.path());
        stream.write_all(request.as_bytes())?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        let response = String::from_utf8_lossy(&response);
        if response.get(9..12) != Some("200") {
            let body = response.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&response);
            bail!("{} answered {}: {body}", probe.path(), response.lines().next().unwrap_or_default());
        }
        Ok(())
    };
    match check() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unhealthy: {e:#}");
            ExitCode::FAILURE
        }
    }
}

struct App {
    args: Args,
    config: Arc<Config>,
    backend: GpioBackend,
    shutter: Arc<Shutter>,
    spawner: Arc<ThreadSpawner>,
    schedule: Arc<Schedule>,
    shutdown: Arc<Shutdown>,
    runtime: tokio::runtime::Runtime,
    signals: tokio::sync::watch::Receiver<bool>,
    stop: tokio::sync::watch::Sender<bool>,
    health: Arc<Health>,
    telemetry: Option<Telemetry>,
    threads: Vec<(&'static str, JoinHandle<()>)>,
}

impl App {
    fn shutter_id(&self) -> Result<String> {
        self.config
            .data()
            .shutters_by_name
            .get(&self.args.shutter_name)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown shutter name: {}", self.args.shutter_name))
    }

    fn spawn(&mut self, name: &'static str, handle: std::io::Result<JoinHandle<()>>) -> Result<()> {
        self.threads.push((name, handle.with_context(|| format!("cannot start {name} thread"))?));
        Ok(())
    }

    /// MQTT and the receiver; returns the unknown-remotes list for the web UI
    /// when the receiver runs.
    fn start_services(&mut self) -> Result<Option<UnknownRemotes>> {
        if self.args.mqtt {
            let mqtt = Mqtt::new(self.config.clone(), self.shutter.clone(), self.shutdown.clone(), self.health.clone());
            self.spawn("MQTT", mqtt.start())?;
        }
        // Enabled when RXGPIO is present in [General].
        if self.config.settings.rx_gpio.is_some() {
            let receiver = Receiver::new(
                self.config.clone(),
                self.shutter.clone(),
                self.backend.clone(),
                self.shutdown.clone(),
                self.health.clone(),
            );
            let unknown = receiver.unknown_remotes();
            self.spawn("RTS Receiver", receiver.start())?;
            return Ok(Some(unknown));
        }
        Ok(None)
    }

    fn start_scheduler(&mut self) -> Result<()> {
        let scheduler = Scheduler::new(
            self.schedule.clone(),
            self.shutter.clone(),
            self.config.clone(),
            self.shutdown.clone(),
            self.health.clone(),
        );
        self.spawn("Scheduler", scheduler.start())
    }

    /// A long-running service reloads when its config file changes.
    fn watch_config(&mut self) -> Result<()> {
        let handle = watch_config(self.config.clone(), self.shutdown.clone(), self.stop.clone());
        self.spawn("ConfigWatch", handle)
    }

    fn wait_for_signal(&mut self) {
        let mut rx = self.signals.clone();
        self.runtime.block_on(async move {
            let _ = rx.wait_for(|stopped| *stopped).await;
        });
    }

    fn run_web_server(&mut self, unknown: Option<UnknownRemotes>) -> Result<()> {
        let html_dir = find_html_dir(self.args.html.take());
        if !html_dir.join("index.html").is_file() {
            warn!("web UI files not found in {} (use -html or SOMFY_HTML_DIR)", html_dir.display());
        }
        let state = Arc::new(
            WebState::new(self.config.clone(), self.shutter.clone(), self.schedule.clone(), unknown, html_dir)
                .with_health(self.health.clone()),
        );
        let mut rx = self.signals.clone();
        let port = self.config.settings.http_port;
        if self.config.settings.use_https {
            warn!("UseHttps is not implemented; serving plain HTTP on port {port}");
        }
        let result = self.runtime.block_on(webserver::serve(state, port, async move {
            let _ = rx.wait_for(|stopped| *stopped).await;
        }));
        if result.is_err() {
            // keep the other threads from running headless
            self.shutdown.trigger();
        }
        result
    }

    /// A one-shot CLI command, traced and counted like the other sources.
    fn cli(&self, command: &str, f: impl FnOnce(&Arc<Shutter>, &str) -> Result<()>) -> Result<()> {
        let id = self.shutter_id()?;
        let attrs = [("shutter.id", Val::from(&id))];
        let result = telemetry::span(format!("cli {command}"), Kind::Internal, &attrs, || f(&self.shutter, &id));
        telemetry::record_command(source::CLI, command, result.is_ok());
        result
    }

    fn process_command(&mut self) -> Result<()> {
        let a = &self.args;
        let named = !a.shutter_name.is_empty();
        if a.long && a.press.is_empty() {
            println!("ERROR: The -long option can only be specified with the -press option.\n");
            print!("{USAGE}");
        } else if named && a.down {
            self.cli("down", |s, id| s.lower(id))?;
        } else if named && a.up {
            self.cli("up", |s, id| s.rise(id))?;
        } else if named && a.stop {
            self.cli("stop", |s, id| s.stop(id))?;
        } else if named && a.program {
            self.cli("program", |s, id| s.program(id))?;
        } else if named && a.demo {
            self.cli("demo", |s, id| {
                info!("lowering shutter");
                s.lower_partial(id, 0)?;
                std::thread::sleep(Duration::from_secs(7));
                info!("raising shutter");
                s.rise_partial(id, 100)
            })?;
        } else if let (true, Some((dusk, dawn))) = (named, a.duskdawn) {
            let id = self.shutter_id()?;
            self.schedule.add_repeat_event_by_sunrise(vec![id.clone()], "up", dawn, &WEEKDAYS);
            self.schedule.add_repeat_event_by_sunset(vec![id], "down", dusk, &WEEKDAYS);
            self.start_scheduler()?;
            self.start_services()?;
            self.watch_config()?;
            self.wait_for_signal();
        } else if named && !a.press.is_empty() {
            let buttons = a.press.iter().fold(0u8, |acc, b| {
                acc | match b.as_str() {
                    "up" => BUTTON_UP,
                    "down" => BUTTON_DOWN,
                    "stop" | "my" => BUTTON_STOP,
                    _ => BUTTON_PROG,
                }
            });
            let long = a.long;
            self.cli("press", |s, id| s.press_buttons(id, buttons, long))?;
        } else if a.auto {
            self.schedule.load_schedule_from_config()?;
            self.start_scheduler()?;
            let unknown = self.start_services()?;
            self.watch_config()?;
            self.run_web_server(unknown)?;
        } else {
            print!("{USAGE}");
        }

        // One-shot command: integrations still run when asked for explicitly,
        // until stopped.
        let one_shot = !(self.args.auto || self.args.duskdawn.is_some());
        if one_shot && keeps_running(&self.args) {
            self.start_services()?;
            self.watch_config()?;
            self.wait_for_signal();
        }
        Ok(())
    }

    fn close(mut self) {
        self.shutdown.trigger();
        for (name, handle) in self.threads.drain(..) {
            error!("Stopping {name}. This can take up to 1 second...");
            let _ = handle.join();
            error!("{name} stopped. Now exiting.");
        }
        // Let pending moves settle so the final position is saved.
        self.spawner.wait_all();
        if let Some(t) = self.telemetry.take() {
            t.shutdown();
        }
        info!("Process Command Completed....");
    }
}

fn main() -> ExitCode {
    logging::init();
    match run() {
        Ok(code) => code,
        Err(e) => {
            error!("{e:#}");
            console(format!("Error: {e:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprint!("{USAGE}");
            eprintln!("somfy2mqtt: error: {e}");
            return Ok(ExitCode::from(2));
        }
    };
    if args.help {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    if args.echo {
        console(ECHO_REMOVED);
    }

    let config_file = match (&args.config_file, std::env::var_os("CONFIG").filter(|v| !v.is_empty())) {
        (Some(p), _) => p.clone(),
        (None, Some(env)) => PathBuf::from(env),
        (None, None) => std::env::current_dir()?.join("operateShutters.conf"),
    };
    if let Some(probe) = args.healthcheck {
        return Ok(healthcheck(&config_file, probe));
    }

    // No root needed (ADR-20): the local GPIO needs access to /dev/gpiochip*,
    // which start_gpio checks, and says how to get it.
    if !config_file.is_file() {
        console(format!("Creating new config file : {}", config_file.display()));
        let seed = std::env::var_os("SOMFY_CONFIG_SEED").filter(|v| !v.is_empty()).map(PathBuf::from);
        create_config(&config_file, seed.as_deref())?;
    }

    let config = match Config::load(&config_file) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            console(format!("Failure to load configuration parameters: {e:#}"));
            return Ok(ExitCode::FAILURE);
        }
    };
    logging::configure(config.settings.log_level, config.settings.log_console);
    // The rolling codes are written to it before every frame: stop now, not at
    // the first command (ADR-20: the image runs as nonroot).
    if let Err(e) = check_writable(&config_file) {
        console(format!("{e:#}"));
        return Ok(ExitCode::FAILURE);
    }

    let log_dir = PathBuf::from(&config.settings.log_location);
    let log_dir = if log_dir.is_dir() { log_dir } else { PathBuf::from("./") };
    let log_path = log_dir.join("operateShutters.log");
    if let Err(e) = logging::set_log_file(&log_path) {
        console(format!("cannot open log file {}: {e}", log_path.display()));
    }

    info!("somfy2mqtt {} starting", env!("CARGO_PKG_VERSION"));

    let Some(_lock) = is_loaded(&config, &config_file)? else {
        warn!("somfy2mqtt is already loaded.");
        console("somfy2mqtt is already loaded.");
        return Ok(ExitCode::FAILURE);
    };

    let mut backend = select_backend(&config.settings)?;
    if let Err(e) = start_gpio(&mut backend) {
        console(format!("Not able to start GPIO: {e:#}"));
        error!("Not able to start GPIO: {e:#}");
        return Ok(ExitCode::FAILURE);
    }
    info!("GPIO backend: {backend}");

    let mut transmitter = create_transmitter(&config.settings, &backend)?;
    // The TX GPIO comes up as a floating input, which makes the 433 MHz
    // module transmit continuously until the first command is sent.
    if let Err(e) = transmitter.set_idle_low() {
        error!("Could not drive the TX GPIO low at startup: {e:#}");
    }

    // OpenTelemetry before the services, so their first records are exported.
    // A broken [OpenTelemetry] section is reported but does not stop the app.
    let telemetry = match TelemetryConfig::from_environment(&config.settings.otel).and_then(|c| match c {
        Some(c) => Telemetry::init(&c).map(Some),
        None => Ok(None),
    }) {
        Ok(t) => t,
        Err(e) => {
            error!("OpenTelemetry disabled: {e:#}");
            console(format!("OpenTelemetry disabled: {e:#}"));
            None
        }
    };

    let spawner = Arc::new(ThreadSpawner::default());
    let shutter = Shutter::new(config.clone(), transmitter, Arc::new(SystemClock::default()), spawner.clone());
    let schedule = Arc::new(Schedule::new(config.clone()));
    let shutdown = Arc::new(Shutdown::new());
    let health = Arc::new(Health::new());
    if let Some(t) = &telemetry {
        t.observe(shutter.clone(), health.clone());
    }

    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("WebServer").enable_all().build()?;
    let (stop, signals) = tokio::sync::watch::channel(false);
    install_signal_handlers(&runtime, shutdown.clone(), stop.clone());

    let mut app = App {
        args,
        config,
        backend,
        shutter,
        spawner,
        schedule,
        shutdown,
        runtime,
        signals,
        stop,
        health,
        telemetry,
        threads: Vec::new(),
    };
    let result = app.process_command();
    app.close();
    result?;
    if reload::requested() {
        // after close: the moves have settled and every rolling code is saved
        drop(_lock);
        return restart();
    }
    Ok(ExitCode::SUCCESS)
}

/// After a one-shot command: keep running for the integrations that were asked
/// for. Only MQTT: `-echo` is accepted for the command lines of the Python
/// version, and does nothing (ADR-19).
fn keeps_running(args: &Args) -> bool {
    args.mqtt
}

/// The warning for `-echo`, which is no longer built in (ADR-19).
const ECHO_REMOVED: &str =
    "-echo is ignored: Amazon Echo is no longer built in. Use Home Assistant: it finds the shutters \
through MQTT discovery (-mqtt), and its Alexa integration gives them to Echo.";

/// The config file and its folder must be writable: the next rolling code is
/// saved there, by a new file that replaces it, before every frame.
fn check_writable(config_file: &Path) -> Result<()> {
    let folder = match config_file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    for path in [config_file, folder] {
        if !writable(path) {
            anyhow::bail!(
                "cannot write {}: the rolling codes could not be saved. Give the folder {} to the user that runs \
                 somfy2mqtt (the container image: chown -R 65532:65532 {}).",
                path.display(),
                folder.display(),
                folder.display()
            );
        }
    }
    Ok(())
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: a valid NUL-terminated path; access has no other preconditions.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| !m.permissions().readonly()).unwrap_or(false)
}

/// Write a missing config file: a copy of `seed` (`SOMFY_CONFIG_SEED`: the
/// config of the container image, or one from a Kubernetes Secret), or else
/// the shipped `defaultConfig.conf`. A seed that is set but cannot be read is
/// an error, not a silent default.
fn create_config(config_file: &Path, seed: Option<&Path>) -> Result<()> {
    let text = match seed {
        Some(seed) => std::fs::read_to_string(seed).with_context(|| {
            format!("Failure to read the seed of the config file (SOMFY_CONFIG_SEED): {}", seed.display())
        })?,
        None => DEFAULT_CONFIG.to_string(),
    };
    std::fs::write(config_file, text)
        .with_context(|| format!("Failure to create new config file: {}", config_file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_python_style_options() {
        let a = parse(&["Living", "-down", "-c", "/etc/x.conf"]).unwrap();
        assert_eq!(a.shutter_name, "Living");
        assert!(a.down);
        assert_eq!(a.config_file, Some(PathBuf::from("/etc/x.conf")));

        assert_eq!(parse(&["-healthcheck"]).unwrap().healthcheck, Some(Probe::Live));
        assert_eq!(parse(&["-healthcheck", "ready"]).unwrap().healthcheck, Some(Probe::Ready));
        assert_eq!(parse(&["--healthcheck=startup"]).unwrap().healthcheck, Some(Probe::Startup));
        assert!(parse(&["--healthcheck=bogus"]).is_err());

        let a = parse(&["-auto", "-echo", "--mqtt"]).unwrap();
        assert!(a.auto && a.echo && a.mqtt);

        let a = parse(&["Bed", "-press", "up", "down", "-long"]).unwrap();
        assert_eq!(a.press, vec!["up", "down"]);
        assert!(a.long);

        let a = parse(&["Bed", "-dd", "-15", "30"]).unwrap();
        assert_eq!(a.duskdawn, Some((-15, 30)));
    }

    /// Serves one canned response per connection; returns the config file
    /// pointing HTTPPort at it.
    fn fake_instance(status: &'static str, dir: &Path) -> PathBuf {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or("").to_string();
                let body = format!("{{\"path\":\"{path}\"}}");
                let _ = write!(s, "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            }
        });
        let config = dir.join("op.conf");
        std::fs::write(&config, format!("[General]\nHTTPPort = {port}\n")).unwrap();
        config
    }

    fn subdir(base: &Path, name: &str) -> PathBuf {
        let dir = base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    #[cfg(unix)]
    fn a_config_that_cannot_be_written_stops_the_start() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("operateShutters.conf");
        std::fs::write(&config, DEFAULT_CONFIG).unwrap();
        assert!(check_writable(&config).is_ok());
        // a folder of another user: the file can be read, but not replaced
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = check_writable(&config);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        if is_superuser() {
            return; // root may write anyway
        }
        let e = format!("{:#}", result.unwrap_err());
        assert!(e.contains("rolling codes could not be saved") && e.contains("chown -R 65532:65532"), "{e}");
    }

    fn is_superuser() -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn echo_is_accepted_and_ignored() {
        // the command lines of the Python version still start (ADR-1, ADR-19)
        let a = parse(&["Bed", "-up", "-e"]).unwrap();
        assert!(a.echo && a.up);
        // a one-shot command with only -echo does not wait for an integration
        assert!(!keeps_running(&a));
        assert!(keeps_running(&parse(&["Bed", "-up", "-e", "-m"]).unwrap()));
        assert!(ECHO_REMOVED.contains("Home Assistant"));
    }

    #[test]
    fn a_missing_config_is_created_from_the_seed() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("seed.conf");
        std::fs::write(&seed, "[General]\nLogLocation = /opt/somfy/log/\n").unwrap();
        let config = dir.path().join("operateShutters.conf");
        create_config(&config, Some(&seed)).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[General]\nLogLocation = /opt/somfy/log/\n");
        // without a seed: the shipped default
        let other = dir.path().join("other.conf");
        create_config(&other, None).unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), DEFAULT_CONFIG);
        // a seed that does not exist is an error, and nothing is written
        let missing = dir.path().join("missing.conf");
        assert!(create_config(&missing, Some(&dir.path().join("nope.conf"))).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn healthcheck_exit_codes() {
        let dir = tempfile::tempdir().unwrap();
        let ok = fake_instance("200 OK", &subdir(dir.path(), "ok"));
        let bad = fake_instance("503 Service Unavailable", &subdir(dir.path(), "bad"));
        for probe in [Probe::Startup, Probe::Live, Probe::Ready] {
            assert_eq!(healthcheck(&ok, probe), ExitCode::SUCCESS);
            assert_eq!(healthcheck(&bad, probe), ExitCode::FAILURE);
        }
        // nothing listening / no config
        let closed = dir.path().join("closed.conf");
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(&closed, format!("[General]\nHTTPPort = {port}\n")).unwrap();
        assert_eq!(healthcheck(&closed, Probe::Live), ExitCode::FAILURE);
        assert_eq!(healthcheck(&dir.path().join("missing.conf"), Probe::Live), ExitCode::FAILURE);
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse(&["-press"]).is_err());
        assert!(parse(&["Bed", "-press", "left"]).is_err());
        assert!(parse(&["-dd", "1"]).is_err());
        assert!(parse(&["-dd", "x", "1"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
        assert!(parse(&["-bogus"]).is_err());
        assert!(parse(&["-config"]).is_err());
    }
}
