//! A shutter's RTS remote: builds and sends frames with rolling codes, and
//! keeps a time-based estimate of each shutter's position (0 = closed,
//! 100 = open) that MQTT, the web UI and the scheduler share.
//!
//! The position model is fed by our own commands and, through the receiver,
//! by presses on physical remotes ([`Shutter::record_external_command`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use log::{debug, info, warn};

use crate::config::{Config, ShutterConfig};
use crate::rf::Transmitter;
use crate::rts::{self, build_frame_stages, format_frame};
use crate::telemetry::{self, Kind, Val};
use crate::util::{parse_hex_id, py_round};

pub const BUTTON_UP: u8 = rts::BUTTON_UP;
pub const BUTTON_STOP: u8 = rts::BUTTON_STOP;
pub const BUTTON_DOWN: u8 = rts::BUTTON_DOWN;
pub const BUTTON_PROG: u8 = rts::BUTTON_PROG;

/// Monotonic time and sleeping, injectable for tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> f64;
    fn sleep(&self, seconds: f64);
}

pub struct SystemClock {
    start: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self { start: Instant::now() }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn sleep(&self, seconds: f64) {
        if seconds > 0.0 && seconds.is_finite() {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    }
}

pub type Task = Box<dyn FnOnce() + Send + 'static>;

/// Runs the background "wait until the move has finished" tasks.
pub trait Spawner: Send + Sync {
    fn spawn(&self, task: Task);
}

/// Runs each task on its own thread and remembers it, so a one-shot CLI
/// command can wait for the final position to be saved before exiting.
#[derive(Default)]
pub struct ThreadSpawner {
    handles: Mutex<Vec<JoinHandle<()>>>,
    counter: AtomicU64,
}

impl ThreadSpawner {
    pub fn wait_all(&self) {
        loop {
            let handles: Vec<_> = std::mem::take(&mut *self.handles.lock().unwrap_or_else(|e| e.into_inner()));
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.join();
            }
        }
    }
}

impl Spawner for ThreadSpawner {
    fn spawn(&self, task: Task) {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        match std::thread::Builder::new().name(format!("Thread-{n}")).spawn(task) {
            Ok(handle) => {
                let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
                handles.retain(|h| !h.is_finished());
                handles.push(handle);
            }
            Err(e) => warn!("cannot start thread: {e}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Opening,
    Closing,
    Stopped,
}

impl Movement {
    pub fn as_str(self) -> &'static str {
        match self {
            Movement::Opening => "opening",
            Movement::Closing => "closing",
            Movement::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone)]
pub struct ShutterState {
    /// 0 = closed (down), 100 = open (up)
    pub position: Option<i32>,
    pub last_command_time: f64,
    pub last_command_direction: Option<Direction>,
    /// Bumped by every command; a pending "move finished" task only applies
    /// its position when no other command came in since it was started.
    pub generation: u64,
}

pub type PositionCallback = Box<dyn Fn(&str, i32) + Send + Sync>;
pub type MovementCallback = Box<dyn Fn(&str, Movement) + Send + Sync>;

pub struct Shutter {
    config: Arc<Config>,
    /// The mutex is also the "one transmission at a time" lock.
    transmitter: Mutex<Box<dyn Transmitter>>,
    transmitting: AtomicBool,
    states: Mutex<HashMap<String, ShutterState>>,
    movements: Mutex<HashMap<String, Movement>>,
    callbacks: RwLock<Vec<PositionCallback>>,
    movement_callbacks: RwLock<Vec<MovementCallback>>,
    clock: Arc<dyn Clock>,
    spawner: Arc<dyn Spawner>,
}

struct ClearOnDrop<'a>(&'a AtomicBool);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Shutter {
    pub fn new(
        config: Arc<Config>,
        transmitter: Box<dyn Transmitter>,
        clock: Arc<dyn Clock>,
        spawner: Arc<dyn Spawner>,
    ) -> Arc<Shutter> {
        // Seed persisted positions, only for shutters that still exist.
        let now = clock.now();
        let mut states = HashMap::new();
        {
            let data = config.data();
            for (id, position) in &data.shutter_positions {
                if data.shutters.contains_key(id) {
                    states.insert(id.clone(), ShutterState::new(Some(*position), now));
                }
            }
        }
        Arc::new(Shutter {
            config,
            transmitter: Mutex::new(transmitter),
            transmitting: AtomicBool::new(false),
            states: Mutex::new(states),
            movements: Mutex::new(HashMap::new()),
            callbacks: RwLock::new(Vec::new()),
            movement_callbacks: RwLock::new(Vec::new()),
            clock,
            spawner,
        })
    }

    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    /// Set while a frame is on the air; the receiver ignores edges meanwhile.
    pub fn is_transmitting(&self) -> bool {
        self.transmitting.load(Ordering::SeqCst)
    }

    pub fn register_callback(&self, callback: PositionCallback) {
        self.callbacks.write().unwrap_or_else(|e| e.into_inner()).push(callback);
    }

    /// Transient "opening" / "closing" / "stopped" notifications, fired for
    /// our own commands and for physical remote presses alike.
    pub fn register_movement_callback(&self, callback: MovementCallback) {
        self.movement_callbacks.write().unwrap_or_else(|e| e.into_inner()).push(callback);
    }

    fn shutter_config(&self, id: &str) -> Result<ShutterConfig> {
        self.config.shutter(id).ok_or_else(|| anyhow!("Shutter does not exist: {id}"))
    }

    fn with_state<R>(&self, id: &str, initial: Option<i32>, f: impl FnOnce(&mut ShutterState) -> R) -> R {
        let now = self.clock.now();
        let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let state = states.entry(id.to_string()).or_insert_with(|| ShutterState::new(initial, now));
        f(state)
    }

    pub fn state(&self, id: &str) -> Option<ShutterState> {
        self.states.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    fn register_command(&self, id: &str, direction: Option<Direction>) -> u64 {
        let now = self.clock.now();
        self.with_state(id, None, |s| {
            s.last_command_direction = direction;
            s.last_command_time = now;
            s.generation += 1;
            s.generation
        })
    }

    /// Last settled position.
    pub fn get_position(&self, id: &str) -> Option<i32> {
        self.with_state(id, Some(0), |s| s.position)
    }

    /// Position for display: interpolated while a move is in progress, but
    /// never stored — decisions keep using the settled [`Self::get_position`].
    pub fn get_display_position(&self, id: &str) -> Option<i32> {
        let (position, last_time) = self.with_state(id, Some(0), |s| (s.position, s.last_command_time));
        let movement = self.get_movement_state(id);
        let (Some(pos), Some(cfg)) = (position, self.config.shutter(id)) else {
            return position;
        };
        if !matches!(movement, Some(Movement::Opening | Movement::Closing)) {
            return position;
        }
        let elapsed = self.clock.now() - last_time;
        if elapsed <= 0.0 {
            return position;
        }
        if movement == Some(Movement::Opening) {
            let duration = cfg.duration_up as f64;
            if duration <= 0.0 || elapsed >= duration {
                return Some(100); // travel time already covered
            }
            let estimated = pos as f64 + elapsed / duration * 100.0;
            Some(py_round(estimated).min(100) as i32)
        } else {
            let duration = cfg.duration_down as f64;
            if duration <= 0.0 || elapsed >= duration {
                return Some(0);
            }
            let estimated = pos as f64 - elapsed / duration * 100.0;
            Some(py_round(estimated).max(0) as i32)
        }
    }

    /// Store a settled position, persist it and notify listeners.
    pub fn set_position(&self, id: &str, position: i32) {
        self.with_state(id, None, |s| s.position = Some(position));
        self.config.write_value("ShutterPositions", id, &position.to_string());
        for callback in self.callbacks.read().unwrap_or_else(|e| e.into_inner()).iter() {
            callback(id, position);
        }
    }

    fn fire_movement(&self, id: &str, movement: Movement) {
        self.movements.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), movement);
        for callback in self.movement_callbacks.read().unwrap_or_else(|e| e.into_inner()).iter() {
            callback(id, movement);
        }
    }

    /// Last movement state, or `None` when the shutter has not moved yet.
    pub fn get_movement_state(&self, id: &str) -> Option<Movement> {
        self.movements.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied()
    }

    /// Wait for a move to finish, then settle on `new_position` — unless
    /// another command came in meanwhile (`generation` changed).
    pub fn wait_and_set_final_position(&self, id: &str, wait: f64, new_position: i32, generation: u64) {
        let name = self.config.shutter_name(id);
        debug!("[{name}] Waiting for operation to complete for {wait} seconds");
        self.clock.sleep(wait);
        let (current, position) = self.with_state(id, None, |s| (s.generation, s.position));
        if current == generation {
            debug!("[{name}] Set new final position: {new_position}");
            // A move that runs out its timer has stopped. Fired before
            // set_position so the position-based open/closed state has the
            // last word.
            self.fire_movement(id, Movement::Stopped);
            self.set_position(id, new_position);
        } else {
            debug!("[{name}] Discard final position. Position is now: {position:?}");
        }
    }

    fn spawn_wait(self: &Arc<Self>, id: &str, wait: f64, new_position: i32, generation: u64) {
        let me = Arc::clone(self);
        let id = id.to_string();
        self.spawner.spawn(Box::new(move || me.wait_and_set_final_position(&id, wait, new_position, generation)));
    }

    pub fn lower(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        info!("[{}] Going down", cfg.name);
        self.send_command(id, BUTTON_DOWN, self.config.settings.send_repeat)?;
        self.simulate_down(id)
    }

    fn simulate_down(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        let position = self.with_state(id, Some(100), |s| s.position.unwrap_or(100));
        let generation = self.register_command(id, Some(Direction::Down));
        self.fire_movement(id, Movement::Closing);
        let wait = position as f64 / 100.0 * cfg.duration_down as f64;
        self.spawn_wait(id, wait, 0, generation);
        Ok(())
    }

    pub fn lower_partial(self: &Arc<Self>, id: &str, percentage: i32) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        let position = self.with_state(id, Some(100), |s| s.position.unwrap_or(100));
        info!("[{}] Going down", cfg.name);
        self.send_command(id, BUTTON_DOWN, self.config.settings.send_repeat)?;
        self.register_command(id, Some(Direction::Down));
        self.fire_movement(id, Movement::Closing);
        self.clock.sleep(((position - percentage).max(0)) as f64 / 100.0 * cfg.duration_down as f64);
        info!("[{}] Stop at partial position requested", cfg.name);
        self.send_command(id, BUTTON_STOP, self.config.settings.send_repeat)?;
        self.fire_movement(id, Movement::Stopped);
        self.set_position(id, percentage);
        Ok(())
    }

    pub fn rise(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        info!("[{}] Going up", cfg.name);
        self.send_command(id, BUTTON_UP, self.config.settings.send_repeat)?;
        self.simulate_up(id)
    }

    fn simulate_up(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        let position = self.with_state(id, Some(0), |s| s.position.unwrap_or(0));
        let generation = self.register_command(id, Some(Direction::Up));
        self.fire_movement(id, Movement::Opening);
        let wait = (100 - position) as f64 / 100.0 * cfg.duration_up as f64;
        self.spawn_wait(id, wait, 100, generation);
        Ok(())
    }

    pub fn rise_partial(self: &Arc<Self>, id: &str, percentage: i32) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        let position = self.with_state(id, Some(0), |s| s.position.unwrap_or(0));
        info!("[{}] Going up", cfg.name);
        self.send_command(id, BUTTON_UP, self.config.settings.send_repeat)?;
        self.register_command(id, Some(Direction::Up));
        self.fire_movement(id, Movement::Opening);
        self.clock.sleep(((percentage - position).max(0)) as f64 / 100.0 * cfg.duration_up as f64);
        info!("[{}] Stop at partial position requested", cfg.name);
        self.send_command(id, BUTTON_STOP, self.config.settings.send_repeat)?;
        self.fire_movement(id, Movement::Stopped);
        self.set_position(id, percentage);
        Ok(())
    }

    /// Move to `position` (0-100): fully, or partially and then stop.
    pub fn move_to(self: &Arc<Self>, id: &str, position: i32) -> Result<()> {
        let current = self.get_position(id).unwrap_or(0);
        if position >= 100 {
            self.rise(id)
        } else if position <= 0 {
            self.lower(id)
        } else if position > current {
            self.rise_partial(id, position)
        } else if position < current {
            self.lower_partial(id, position)
        } else {
            Ok(())
        }
    }

    pub fn stop(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        info!("[{}] Stopping", cfg.name);
        self.send_command(id, BUTTON_STOP, self.config.settings.send_repeat)?;
        self.simulate_stop(id)
    }

    /// Position update for a STOP/MY press. Moving: estimate where it got to.
    /// Stationary: the motor goes to its stored "MY" position, if any.
    fn simulate_stop(self: &Arc<Self>, id: &str) -> Result<()> {
        let cfg = self.shutter_config(id)?;
        let (position, last_time) = self.with_state(id, Some(50), |s| (s.position.unwrap_or(50), s.last_command_time));
        debug!("[{id}] Previous position: {position}");
        let movement = self.get_movement_state(id);
        debug!("[{id}] Movement state: {:?}", movement.map(Movement::as_str));

        let new_position = match movement {
            Some(Movement::Opening) => {
                let elapsed = self.clock.now() - last_time;
                debug!("[{id}] Seconds since last command: {elapsed:.2}");
                let pct =
                    if cfg.duration_up > 0 { py_round(elapsed / cfg.duration_up as f64 * 100.0) as i32 } else { 100 };
                debug!("[{id}] Up duration percentage: {pct}, State position: {position}");
                (position + pct).min(100)
            }
            Some(Movement::Closing) => {
                let elapsed = self.clock.now() - last_time;
                debug!("[{id}] Seconds since last command: {elapsed:.2}");
                let pct = if cfg.duration_down > 0 {
                    py_round(elapsed / cfg.duration_down as f64 * 100.0) as i32
                } else {
                    100
                };
                debug!("[{id}] Down duration percentage: {pct}, State position: {position}");
                (position - pct).max(0)
            }
            _ => {
                info!("[{id}] Stop pressed while stationary.");
                match cfg.intermediate_position {
                    Some(target) if target != position => {
                        info!("[{id}] Motor expected to move to intermediate position {target}");
                        let (direction, movement, duration) = if position > target {
                            (Direction::Down, Movement::Closing, cfg.duration_down)
                        } else {
                            (Direction::Up, Movement::Opening, cfg.duration_up)
                        };
                        let generation = self.register_command(id, Some(direction));
                        self.fire_movement(id, movement);
                        let wait = (position - target).abs() as f64 / 100.0 * duration as f64;
                        self.spawn_wait(id, wait, target, generation);
                        return Ok(()); // moving again; settles when the task completes
                    }
                    _ => {
                        info!("[{id}] Stay stationary.");
                        position
                    }
                }
            }
        };

        self.fire_movement(id, Movement::Stopped);
        self.set_position(id, new_position);
        // Registered last so it does not affect the elapsed-time estimate.
        self.register_command(id, None);
        Ok(())
    }

    /// Press a combination of buttons, short or long (setup operations). Does
    /// not update the position model.
    pub fn press_buttons(&self, id: &str, buttons: u8, long_press: bool) -> Result<()> {
        self.send_command(id, buttons, if long_press { 35 } else { 1 })
    }

    pub fn program(&self, id: &str) -> Result<()> {
        self.send_command(id, BUTTON_PROG, 1)
    }

    /// A press heard from a physical remote: same position update as our own
    /// commands, without transmitting.
    pub fn record_external_command(self: &Arc<Self>, id: &str, button: u8) -> Result<()> {
        let name = self.shutter_config(id)?.name;
        match button {
            BUTTON_UP => {
                info!("[{name}] Physical remote: UP");
                self.simulate_up(id)
            }
            BUTTON_DOWN => {
                info!("[{name}] Physical remote: DOWN");
                self.simulate_down(id)
            }
            BUTTON_STOP => {
                info!("[{name}] Physical remote: STOP/MY");
                self.simulate_stop(id)
            }
            other => {
                warn!("[{name}] Physical remote: unhandled button 0x{other:X}");
                Ok(())
            }
        }
    }

    /// Send a frame. More than two repetitions after the original frame mean
    /// a held button (tilt steps); a long PROG press (≥ 13 repeats) enters
    /// programming mode.
    pub fn send_command(&self, id: &str, button: u8, repetition: u32) -> Result<()> {
        let button_label = rts::button_name(button);
        let attrs = [
            ("shutter.id", Val::from(id)),
            ("button", Val::from(button_label.as_str())),
            ("repetition", Val::from(i64::from(repetition))),
        ];
        let started = Instant::now();
        let result =
            telemetry::span("rf.transmit", Kind::Producer, &attrs, || self.send_command_inner(id, button, repetition));
        telemetry::record_frame(id, &button_label, result.is_ok(), started.elapsed());
        result
    }

    fn send_command_inner(&self, id: &str, button: u8, repetition: u32) -> Result<()> {
        debug!("sendCommand: Waiting for Lock");
        let result = {
            let mut tx = self.transmitter.lock().unwrap_or_else(|e| e.into_inner());
            debug!("sendCommand: Lock acquired");
            self.transmitting.store(true, Ordering::SeqCst);
            let _clear = ClearOnDrop(&self.transmitting);
            self.send_locked(tx.as_mut(), id, button, repetition)
        };
        debug!("sendCommand: Lock released");
        result
    }

    fn send_locked(&self, tx: &mut dyn Transmitter, id: &str, button: u8, repetition: u32) -> Result<()> {
        // Before the rolling code is used up: see WaveOutput::prepare.
        tx.prepare()?;
        let teleco = parse_hex_id(id).ok_or_else(|| anyhow!("invalid shutter id {id}"))?;
        let cfg = self.shutter_config(id)?;
        let code = cfg.code;
        // Saved before it is sent: a code that is not in the file would be sent
        // again after a restart, and the shutter ignores a code it has seen.
        self.config.set_code(id, code + 1).context("not sent")?;

        info!("Remote  :      0x{teleco:02X} ({})", cfg.name);
        info!("Button  :      0x{button:02X}");
        info!("Rolling code : {code}");
        info!("");
        let stages = build_frame_stages(teleco, button, (code & 0xFFFF) as u16);
        info!("Frame  :    {}", format_frame(&stages.plain));
        info!("With cks  : {}", format_frame(&stages.with_checksum));
        info!("Obfuscated :{}", format_frame(&stages.obfuscated));
        tx.transmit(&stages.obfuscated, repetition)
    }
}

impl ShutterState {
    fn new(position: Option<i32>, now: f64) -> Self {
        Self { position, last_command_time: now, last_command_direction: None, generation: 0 }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rts::RtsDecoder;

    pub const SID: &str = "0x279621";

    #[derive(Default)]
    pub struct TestClock {
        pub now: Mutex<f64>,
        pub slept: Mutex<Vec<f64>>,
        pub on_sleep: Mutex<Option<Box<dyn FnMut() + Send>>>,
    }

    impl Clock for TestClock {
        fn now(&self) -> f64 {
            *self.now.lock().unwrap()
        }
        fn sleep(&self, seconds: f64) {
            self.slept.lock().unwrap().push(seconds);
            *self.now.lock().unwrap() += seconds;
            if let Some(hook) = self.on_sleep.lock().unwrap().as_mut() {
                hook();
            }
        }
    }

    impl TestClock {
        pub fn advance(&self, seconds: f64) {
            *self.now.lock().unwrap() += seconds;
        }
        pub fn last_sleep(&self) -> f64 {
            *self.slept.lock().unwrap().last().unwrap()
        }
    }

    #[derive(Default)]
    pub struct Deferred {
        pending: Mutex<Vec<Task>>,
    }

    impl Spawner for Deferred {
        fn spawn(&self, task: Task) {
            self.pending.lock().unwrap().push(task);
        }
    }

    impl Deferred {
        pub fn run_pending(&self) {
            loop {
                let tasks: Vec<Task> = std::mem::take(&mut *self.pending.lock().unwrap());
                if tasks.is_empty() {
                    return;
                }
                for t in tasks {
                    t();
                }
            }
        }
        pub fn is_empty(&self) -> bool {
            self.pending.lock().unwrap().is_empty()
        }
    }

    pub type Sent = Arc<Mutex<Vec<([u8; 7], u32)>>>;

    pub struct FakeTransmitter {
        pub sent: Sent,
        pub fail_prepare: bool,
    }

    impl Transmitter for FakeTransmitter {
        fn prepare(&mut self) -> Result<()> {
            if self.fail_prepare {
                anyhow::bail!("remote Pi unreachable");
            }
            Ok(())
        }
        fn set_idle_low(&mut self) -> Result<()> {
            Ok(())
        }
        fn transmit(&mut self, frame: &[u8; 7], repetition: u32) -> Result<()> {
            self.sent.lock().unwrap().push((*frame, repetition));
            Ok(())
        }
    }

    pub struct Fixture {
        pub _dir: tempfile::TempDir,
        pub config: Arc<Config>,
        pub clock: Arc<TestClock>,
        pub tasks: Arc<Deferred>,
        pub sent: Sent,
        pub shutter: Arc<Shutter>,
        pub positions: Arc<Mutex<Vec<i32>>>,
        pub movements: Arc<Mutex<Vec<&'static str>>>,
    }

    pub fn fixture(position: Option<i32>, intermediate: Option<i32>, code: u32, fail_prepare: bool) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("operateShutters.conf");
        let mut text = format!(
            "[General]\nSendRepeat = 1\n[Shutters]\n{SID} = Test,True,20,10\n\
             [ShutterRollingCodes]\n{SID} = {code}\n[ShutterIntermediatePositions]\n{SID} = {}\n\
             [ShutterPositions]\n0xdeleted = 30\n",
            intermediate.map(|i| i.to_string()).unwrap_or_else(|| "None".into())
        );
        if let Some(p) = position {
            text.push_str(&format!("{SID} = {p}\n"));
        }
        std::fs::write(&path, text).unwrap();
        let config = Arc::new(Config::load(&path).unwrap());
        let clock = Arc::new(TestClock::default());
        let tasks = Arc::new(Deferred::default());
        let sent: Sent = Default::default();
        let tx = FakeTransmitter { sent: sent.clone(), fail_prepare };
        let shutter = Shutter::new(config.clone(), Box::new(tx), clock.clone(), tasks.clone());
        let positions: Arc<Mutex<Vec<i32>>> = Default::default();
        let movements: Arc<Mutex<Vec<&'static str>>> = Default::default();
        let p = positions.clone();
        shutter.register_callback(Box::new(move |_, pos| p.lock().unwrap().push(pos)));
        let m = movements.clone();
        shutter.register_movement_callback(Box::new(move |_, s| m.lock().unwrap().push(s.as_str())));
        Fixture { _dir: dir, config, clock, tasks, sent, shutter, positions, movements }
    }

    fn decode(frame: &[u8; 7]) -> (u8, u16, u32) {
        let mut d = RtsDecoder::new();
        let edges = rts::pulses_to_edges(&rts::frame_to_pulses(frame, 1), 0);
        let f = edges.iter().find_map(|&(l, t)| d.on_edge(l, t)).expect("valid frame");
        (f.button, f.rolling_code, f.address)
    }

    #[test]
    fn frame_carries_button_code_address_and_valid_checksum() {
        let f = fixture(None, None, 0x1234, false);
        for button in [BUTTON_UP, BUTTON_DOWN, BUTTON_STOP, BUTTON_PROG] {
            let code = f.config.shutter(SID).unwrap().code;
            f.shutter.send_command(SID, button, 3).unwrap();
            let (frame, rep) = *f.sent.lock().unwrap().last().unwrap();
            assert_eq!(decode(&frame), (button, code as u16, 0x279621));
            assert_eq!(frame[0], 0xA7);
            assert_eq!(rep, 3);
        }
    }

    #[test]
    fn rolling_code_increases_with_every_command() {
        let f = fixture(None, None, 41, false);
        f.shutter.program(SID).unwrap();
        f.shutter.program(SID).unwrap();
        let codes: Vec<u16> = f.sent.lock().unwrap().iter().map(|(fr, _)| decode(fr).1).collect();
        assert_eq!(codes, vec![41, 42]);
        assert_eq!(f.config.shutter(SID).unwrap().code, 43);
        let again = Config::load(f.config.path()).unwrap();
        assert_eq!(again.shutter(SID).unwrap().code, 43);
    }

    #[test]
    fn failed_prepare_keeps_rolling_code_and_releases_lock() {
        let f = fixture(None, None, 41, true);
        assert!(f.shutter.rise(SID).is_err());
        assert_eq!(f.config.shutter(SID).unwrap().code, 41);
        assert!(f.shutter.transmitter.try_lock().is_ok());
        assert!(!f.shutter.is_transmitting());
    }

    #[test]
    fn unsaved_rolling_code_is_not_sent() {
        let f = fixture(None, None, 41, false);
        // the config can no longer be written, such as a volume of another user
        std::fs::remove_file(f._dir.path().join("operateShutters.conf")).unwrap();
        let e = f.shutter.rise(SID).unwrap_err();
        assert!(format!("{e:#}").contains("could not be saved"), "{e:#}");
        assert!(f.sent.lock().unwrap().is_empty());
        assert_eq!(f.config.shutter(SID).unwrap().code, 41);
        assert!(!f.shutter.is_transmitting());
    }

    #[test]
    fn long_press_repeats_more_than_short_press() {
        let f = fixture(None, None, 1, false);
        f.shutter.press_buttons(SID, BUTTON_PROG, true).unwrap();
        f.shutter.press_buttons(SID, BUTTON_PROG, false).unwrap();
        let reps: Vec<u32> = f.sent.lock().unwrap().iter().map(|(_, r)| *r).collect();
        assert_eq!(reps, vec![35, 1]);
    }

    #[test]
    fn persisted_positions_are_restored_for_known_shutters_only() {
        let f = fixture(Some(70), None, 1, false);
        assert_eq!(f.shutter.get_position(SID), Some(70));
        assert!(f.shutter.state("0xdeleted").is_none());
    }

    #[test]
    fn full_rise_settles_at_100_after_remaining_travel_time() {
        let f = fixture(Some(40), None, 1, false);
        f.shutter.rise(SID).unwrap();
        assert_eq!(f.shutter.get_movement_state(SID), Some(Movement::Opening));
        assert_eq!(f.shutter.get_position(SID), Some(40));
        f.tasks.run_pending();
        assert!((f.clock.last_sleep() - 6.0).abs() < 1e-9);
        assert_eq!(*f.positions.lock().unwrap(), vec![100]);
        assert_eq!(*f.movements.lock().unwrap(), vec!["opening", "stopped"]);
        let again = Config::load(f.config.path()).unwrap();
        assert_eq!(again.data().shutter_positions[SID], 100);
    }

    #[test]
    fn full_lower_settles_at_0_after_remaining_travel_time() {
        let f = fixture(Some(50), None, 1, false);
        f.shutter.lower(SID).unwrap();
        f.tasks.run_pending();
        assert!((f.clock.last_sleep() - 10.0).abs() < 1e-9);
        assert_eq!(*f.positions.lock().unwrap(), vec![0]);
        assert_eq!(*f.movements.lock().unwrap(), vec!["closing", "stopped"]);
    }

    #[test]
    fn partial_moves_stop_at_requested_position() {
        let f = fixture(Some(20), None, 1, false);
        f.shutter.rise_partial(SID, 70).unwrap();
        assert!((f.clock.last_sleep() - 5.0).abs() < 1e-9);
        f.shutter.lower_partial(SID, 60).unwrap();
        assert!((f.clock.last_sleep() - 2.0).abs() < 1e-9);
        assert_eq!(*f.positions.lock().unwrap(), vec![70, 60]);
        let buttons: Vec<u8> = f.sent.lock().unwrap().iter().map(|(fr, _)| decode(fr).0).collect();
        assert_eq!(buttons, vec![BUTTON_UP, BUTTON_STOP, BUTTON_DOWN, BUTTON_STOP]);
    }

    #[test]
    fn stop_mid_travel_estimates_position() {
        let f = fixture(Some(100), None, 1, false);
        f.shutter.lower(SID).unwrap();
        f.clock.advance(5.0); // a quarter of durationDown
        f.shutter.stop(SID).unwrap();
        assert_eq!(f.shutter.get_position(SID), Some(75));
        assert_eq!(*f.positions.lock().unwrap(), vec![75]);
        // the pending "fully closed" task no longer applies
        f.tasks.run_pending();
        assert_eq!(f.shutter.get_position(SID), Some(75));
    }

    #[test]
    fn superseded_move_does_not_overwrite_position() {
        let f = fixture(Some(50), None, 1, false);
        let generation = f.shutter.state(SID).unwrap().generation;
        let shutter = f.shutter.clone();
        *f.clock.on_sleep.lock().unwrap() = Some(Box::new(move || {
            shutter.register_command(SID, Some(Direction::Down));
        }));
        f.shutter.wait_and_set_final_position(SID, 5.0, 100, generation);
        assert_eq!(f.shutter.get_position(SID), Some(50));
        assert!(f.positions.lock().unwrap().is_empty());
    }

    #[test]
    fn stop_while_stationary_moves_to_intermediate_position() {
        for (start, movement) in [(100, "closing"), (0, "opening")] {
            let f = fixture(Some(start), Some(30), 1, false);
            f.shutter.stop(SID).unwrap();
            assert_eq!(*f.movements.lock().unwrap(), vec![movement]);
            f.tasks.run_pending();
            assert_eq!(*f.positions.lock().unwrap(), vec![30]);
        }
    }

    #[test]
    fn stop_while_stationary_without_intermediate_position_stays() {
        let f = fixture(Some(80), None, 1, false);
        f.shutter.stop(SID).unwrap();
        assert_eq!(*f.positions.lock().unwrap(), vec![80]);
        assert!(f.tasks.is_empty());
    }

    #[test]
    fn display_position_interpolates_without_changing_position() {
        let f = fixture(Some(0), None, 1, false);
        f.shutter.rise(SID).unwrap();
        f.clock.advance(3.0);
        assert_eq!(f.shutter.get_display_position(SID), Some(30));
        assert_eq!(f.shutter.get_position(SID), Some(0));
        f.clock.advance(60.0);
        assert_eq!(f.shutter.get_display_position(SID), Some(100));
    }

    #[test]
    fn external_command_updates_position_without_transmitting() {
        let f = fixture(Some(100), None, 1, false);
        f.shutter.record_external_command(SID, BUTTON_DOWN).unwrap();
        f.tasks.run_pending();
        assert_eq!(f.shutter.get_position(SID), Some(0));
        assert!(f.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn unknown_shutter_is_an_error() {
        let f = fixture(None, None, 1, false);
        assert!(f.shutter.lower("0x999999").is_err());
        assert!(f.sent.lock().unwrap().is_empty());
    }
}
