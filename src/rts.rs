//! The Somfy RTS radio protocol: frame encoding (shared by the transmitter
//! and the tests), the on-air pulse table, and the receiver's decoder and
//! press tracker. Everything here is pure and hardware-independent.

pub const BUTTON_STOP: u8 = 0x1;
pub const BUTTON_UP: u8 = 0x2;
pub const BUTTON_DOWN: u8 = 0x4;
pub const BUTTON_PROG: u8 = 0x8;

// Pulse timings in µs
pub const WAKEUP_HIGH_US: u32 = 9415;
pub const WAKEUP_LOW_US: u32 = 89565;
pub const HW_SYNC_HALF_US: u32 = 2560;
pub const SW_SYNC_HIGH_US: u32 = 4550;
pub const HALF_SYMBOL_US: u32 = 640;
pub const INTER_FRAME_GAP_US: u32 = 30415;
pub const PAYLOAD_BITS: usize = 56;

pub fn button_name(button: u8) -> String {
    match button {
        BUTTON_STOP => "MY/STOP".into(),
        BUTTON_UP => "UP".into(),
        BUTTON_DOWN => "DOWN".into(),
        BUTTON_PROG => "PROG".into(),
        other => format!("0x{other:X}"),
    }
}

/// The three stages of building a frame, as logged by the transmitter.
pub struct FrameStages {
    pub plain: [u8; 7],
    pub with_checksum: [u8; 7],
    pub obfuscated: [u8; 7],
}

pub fn build_frame_stages(address: u32, button: u8, rolling_code: u16) -> FrameStages {
    let mut frame = [0u8; 7];
    frame[0] = 0xA7; // "encryption key", doesn't matter much
    frame[1] = (button & 0xF) << 4; // button; the low nibble becomes the checksum
    frame[2] = (rolling_code >> 8) as u8; // rolling code, big endian
    frame[3] = (rolling_code & 0xFF) as u8;
    frame[4] = ((address >> 16) & 0xFF) as u8; // remote address
    frame[5] = ((address >> 8) & 0xFF) as u8;
    frame[6] = (address & 0xFF) as u8;
    let plain = frame;

    let mut checksum = 0u8;
    for octet in frame {
        checksum ^= octet ^ (octet >> 4);
    }
    frame[1] |= checksum & 0x0F;
    let with_checksum = frame;

    for i in 1..7 {
        frame[i] ^= frame[i - 1]; // obfuscation: running XOR chain
    }
    FrameStages { plain, with_checksum, obfuscated: frame }
}

/// The 7 obfuscated on-air bytes for one press.
pub fn build_frame(address: u32, button: u8, rolling_code: u16) -> [u8; 7] {
    build_frame_stages(address, button, rolling_code).obfuscated
}

pub fn format_frame(frame: &[u8; 7]) -> String {
    frame.iter().map(|b| format!("0x{b:02X} ")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    pub high: bool,
    pub us: u32,
}

const fn hi(us: u32) -> Pulse {
    Pulse { high: true, us }
}
const fn lo(us: u32) -> Pulse {
    Pulse { high: false, us }
}

/// The waveform for one transmission: wake-up, then `repetition` frames
/// (at least one); 2 hardware-sync pairs on the first, 7 on repeats.
pub fn frame_to_pulses(frame: &[u8; 7], repetition: u32) -> Vec<Pulse> {
    let frames = repetition.max(1);
    let mut pulses = vec![hi(WAKEUP_HIGH_US), lo(WAKEUP_LOW_US)];
    for rep in 0..frames {
        for _ in 0..(if rep == 0 { 2 } else { 7 }) {
            pulses.push(hi(HW_SYNC_HALF_US)); // hardware synchronization
            pulses.push(lo(HW_SYNC_HALF_US));
        }
        pulses.push(hi(SW_SYNC_HIGH_US)); // software synchronization
        pulses.push(lo(HALF_SYMBOL_US));
        for i in 0..PAYLOAD_BITS {
            // manchester encoding of the payload
            if (frame[i / 8] >> (7 - (i % 8))) & 1 == 1 {
                pulses.push(lo(HALF_SYMBOL_US));
                pulses.push(hi(HALF_SYMBOL_US));
            } else {
                pulses.push(hi(HALF_SYMBOL_US));
                pulses.push(lo(HALF_SYMBOL_US));
            }
        }
        pulses.push(lo(INTER_FRAME_GAP_US)); // inter-frame gap
    }
    pulses
}

/// The `(level, timestamp_us)` edges a GPIO edge callback would deliver for
/// `pulses`, assuming an idle-low line.
pub fn pulses_to_edges(pulses: &[Pulse], start_us: u64) -> Vec<(u8, u64)> {
    let mut edges = Vec::new();
    let mut t = start_us;
    let mut prev = false;
    for p in pulses {
        if p.high != prev {
            edges.push((p.high as u8, t));
            prev = p.high;
        }
        t += p.us as u64;
    }
    if prev {
        edges.push((0, t));
    }
    edges
}

/// Merge consecutive pulses of the same level (useful for software-timed
/// output, where every level change costs a syscall).
pub fn merge_pulses(pulses: &[Pulse]) -> Vec<Pulse> {
    let mut out: Vec<Pulse> = Vec::with_capacity(pulses.len());
    for p in pulses {
        match out.last_mut() {
            Some(last) if last.high == p.high => last.us += p.us,
            _ => out.push(*p),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtsFrame {
    pub address: u32,
    pub button: u8,
    pub rolling_code: u16,
    pub key: u8,
}

/// RTS frame decoder: a state machine fed `(level, timestamp_us)` edges.
///
/// 1. Hunt for ≥ 2 hardware-sync pairs (2560 µs ± 30 %).
/// 2. A software-sync high (4550 µs) switches to payload collection.
/// 3. Payload durations are one half-symbol (640 µs ± 35 %) or two; the first
///    out-of-tolerance duration aborts back to the hunt, re-examining that
///    duration as a possible new sync.
/// 4. De-obfuscate, verify the checksum, emit the frame.
///
/// After the software-sync high the stream is 113 half-symbol slots: index 0
/// is the 640 µs sync tail, indices 2k+1 / 2k+2 the two halves of bit k, so
/// bit k = NOT(level of half 2k+1), and a double-length run may never start
/// on an odd index.
#[derive(Debug, Default)]
pub struct RtsDecoder {
    pub frames_decoded: u64,
    pub checksum_failures: u64,
    pub payload_aborts: u64,
    pub edge_count: u64,
    last_ts: Option<u64>,
    last_level: u8,
    sync_halves: u32,
    halves: Option<Vec<u8>>,
}

const SYNC_TOL: f64 = 0.30;
const SYM_TOL: f64 = 0.35;
const HW_SYNC_MIN: u64 = (HW_SYNC_HALF_US as f64 * (1.0 - SYNC_TOL)) as u64; // 1792
                                                                             // The ±30 % windows of 2560 and 4550 overlap; split at the midpoint.
const HW_SW_SPLIT: u64 = ((HW_SYNC_HALF_US + SW_SYNC_HIGH_US) / 2) as u64; // 3555
const SW_SYNC_MAX: u64 = (SW_SYNC_HIGH_US as f64 * (1.0 + SYNC_TOL)) as u64; // 5915
const SYM_MIN: u64 = (HALF_SYMBOL_US as f64 * (1.0 - SYM_TOL)) as u64; // 416
const SYM_SPLIT: u64 = ((HALF_SYMBOL_US + 2 * HALF_SYMBOL_US) / 2) as u64; // 960
const SYM_MAX: u64 = (2.0 * HALF_SYMBOL_US as f64 * (1.0 + SYM_TOL)) as u64; // 1728
const MIN_SYNC_HALVES: u32 = 4;

impl RtsDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.sync_halves = 0;
        self.halves = None;
    }

    /// Feed one edge: the line changed to `level` at `ts_us`. Returns a frame
    /// when this edge completed one.
    pub fn on_edge(&mut self, level: u8, ts_us: u64) -> Option<RtsFrame> {
        if level > 1 {
            return None; // watchdog / timeout events
        }
        self.edge_count += 1;
        let Some(last_ts) = self.last_ts.filter(|_| level != self.last_level) else {
            // First edge, or a missed edge left us out of phase: resync.
            self.last_ts = Some(ts_us);
            self.last_level = level;
            self.reset();
            return None;
        };
        let duration = ts_us.saturating_sub(last_ts);
        let ended_level = self.last_level;
        self.last_ts = Some(ts_us);
        self.last_level = level;
        if self.halves.is_none() {
            self.hunt(ended_level, duration);
            None
        } else {
            self.collect(ended_level, duration)
        }
    }

    fn hunt(&mut self, level: u8, duration: u64) {
        if (HW_SYNC_MIN..HW_SW_SPLIT).contains(&duration) {
            self.sync_halves += 1;
        } else if level == 1 && self.sync_halves >= MIN_SYNC_HALVES && (HW_SW_SPLIT..=SW_SYNC_MAX).contains(&duration) {
            self.halves = Some(Vec::with_capacity(2 * PAYLOAD_BITS));
            self.sync_halves = 0;
        } else {
            self.sync_halves = 0;
        }
    }

    fn collect(&mut self, level: u8, duration: u64) -> Option<RtsFrame> {
        let n = if !(SYM_MIN..=SYM_MAX).contains(&duration) {
            None
        } else if duration < SYM_SPLIT {
            Some(1)
        } else {
            Some(2)
        };
        let halves = self.halves.as_mut().expect("collecting");
        match n {
            Some(n) if !(n == 2 && halves.len() % 2 == 1) => {
                for _ in 0..n {
                    halves.push(level);
                }
                if halves.len() >= 2 * PAYLOAD_BITS {
                    return self.finish_frame();
                }
                None
            }
            _ => {
                self.payload_aborts += 1;
                self.reset();
                self.hunt(level, duration); // the offending duration may be a new sync
                None
            }
        }
    }

    fn finish_frame(&mut self) -> Option<RtsFrame> {
        let halves = self.halves.take()?;
        self.reset();

        let mut recv = [0u8; 7];
        for i in 0..PAYLOAD_BITS {
            let bit = halves[2 * i + 1] ^ 1;
            recv[i / 8] |= bit << (7 - (i % 8));
        }
        let mut plain = recv; // de-obfuscation: plain[i] = recv[i] ^ recv[i-1]
        for i in (1..7).rev() {
            plain[i] = recv[i] ^ recv[i - 1];
        }
        let mut checksum = 0u8; // XOR of all 14 nibbles must be 0
        for octet in plain {
            checksum ^= octet ^ (octet >> 4);
        }
        if checksum & 0x0F != 0 {
            self.checksum_failures += 1;
            return None;
        }
        self.frames_decoded += 1;
        Some(RtsFrame {
            address: (plain[4] as u32) << 16 | (plain[5] as u32) << 8 | plain[6] as u32,
            button: (plain[1] >> 4) & 0xF,
            rolling_code: (plain[2] as u16) << 8 | plain[3] as u16,
            key: plain[0],
        })
    }
}

/// Collapses the repeated frames of one button press into one press:
/// `(address, rolling_code)` identifies a press and is remembered for `ttl`
/// seconds; a press ends after `quiet` seconds without frames.
#[derive(Debug)]
pub struct PressTracker {
    pub presses: u64,
    ttl: f64,
    quiet: f64,
    current: Option<CurrentPress>,
}

#[derive(Debug, Clone, Copy)]
struct CurrentPress {
    frame: RtsFrame,
    repeats: u32,
    last: f64,
}

/// What a new frame meant to the tracker.
#[derive(Debug, Default, PartialEq)]
pub struct PressEvents {
    /// A previous press that ended, with its repeat count.
    pub ended: Option<(RtsFrame, u32)>,
    /// The first frame of a new press.
    pub pressed: Option<RtsFrame>,
}

impl Default for PressTracker {
    fn default() -> Self {
        Self::new(3.0, 0.8)
    }
}

impl PressTracker {
    pub fn new(ttl: f64, quiet: f64) -> Self {
        Self { presses: 0, ttl, quiet, current: None }
    }

    pub fn on_frame(&mut self, frame: RtsFrame, now: f64) -> PressEvents {
        if let Some(cur) = self.current.as_mut() {
            if cur.frame.address == frame.address
                && cur.frame.rolling_code == frame.rolling_code
                && now - cur.last <= self.ttl
            {
                cur.repeats += 1;
                cur.last = now;
                return PressEvents::default();
            }
        }
        let ended = self.current.take().map(|c| (c.frame, c.repeats));
        self.current = Some(CurrentPress { frame, repeats: 1, last: now });
        self.presses += 1;
        PressEvents { ended, pressed: Some(frame) }
    }

    /// Call periodically: returns a press once it has gone quiet.
    pub fn poll(&mut self, now: f64) -> Option<(RtsFrame, u32)> {
        let cur = self.current?;
        if now - cur.last < self.quiet {
            return None;
        }
        self.current = None;
        Some((cur.frame, cur.repeats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN_FRAMES: [(u32, u8, u16, [u8; 7]); 3] = [
        (0x279620, BUTTON_UP, 1337, [0xA7, 0x8F, 0x8A, 0xB3, 0x94, 0x02, 0x22]),
        (0x14A2C7, BUTTON_STOP, 42, [0xA7, 0xB5, 0xB5, 0x9F, 0x8B, 0x29, 0xEE]),
        (0xDEC0DE, BUTTON_DOWN, 65535, [0xA7, 0xE2, 0x1D, 0xE2, 0x3C, 0xFC, 0x22]),
    ];

    fn press_edges(address: u32, button: u8, code: u16, reps: u32, start: u64) -> Vec<(u8, u64)> {
        pulses_to_edges(&frame_to_pulses(&build_frame(address, button, code), reps), start)
    }

    fn decode(edges: &[(u8, u64)]) -> (Vec<RtsFrame>, RtsDecoder) {
        let mut d = RtsDecoder::new();
        let frames = edges.iter().filter_map(|&(l, t)| d.on_edge(l, t)).collect();
        (frames, d)
    }

    #[test]
    fn matches_known_vectors() {
        for (address, button, code, expected) in KNOWN_FRAMES {
            assert_eq!(build_frame(address, button, code), expected);
        }
    }

    #[test]
    fn single_frame_every_button() {
        for button in [BUTTON_UP, BUTTON_DOWN, BUTTON_STOP, BUTTON_PROG] {
            let (frames, _) = decode(&press_edges(0x123456, button, 4242, 1, 0));
            assert_eq!(frames.len(), 1);
            assert_eq!(
                (frames[0].address, frames[0].button, frames[0].rolling_code, frames[0].key),
                (0x123456, button, 4242, 0xA7)
            );
        }
    }

    #[test]
    fn repeats_all_decoded_and_field_extremes() {
        let (frames, _) = decode(&press_edges(0xFFFFFF, BUTTON_DOWN, 65535, 4, 0));
        assert_eq!(frames.len(), 4);
        assert!(frames.iter().all(|f| f.address == 0xFFFFFF && f.rolling_code == 65535));
        let (frames, _) = decode(&press_edges(0, BUTTON_UP, 0, 1, 0));
        assert_eq!(frames.len(), 1);
    }

    #[test]
    fn clock_skew_and_jitter() {
        for scale in [0.9, 1.1] {
            let edges: Vec<_> = press_edges(0x279620, BUTTON_UP, 7, 2, 0)
                .into_iter()
                .map(|(l, t)| (l, (t as f64 * scale) as u64))
                .collect();
            assert_eq!(decode(&edges).0.len(), 2, "scale {scale}");
        }
        let mut seed = 12345u64;
        let edges: Vec<_> = press_edges(0x279620, BUTTON_UP, 7, 2, 1_000_000)
            .into_iter()
            .map(|(l, t)| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let jitter = (seed >> 33) % 121; // 0..120 µs
                (l, t + jitter - 60)
            })
            .collect();
        assert_eq!(decode(&edges).0.len(), 2);
    }

    #[test]
    fn corrupted_bit_rejected_by_checksum() {
        let mut frame = build_frame(0x279620, BUTTON_UP, 1337);
        // A flip in the last on-air byte changes exactly one de-obfuscated byte,
        // which the checksum catches; a mid-frame flip cancels out of it.
        frame[6] ^= 0x10;
        let (frames, d) = decode(&pulses_to_edges(&frame_to_pulses(&frame, 1), 0));
        assert!(frames.is_empty());
        assert_eq!(d.checksum_failures, 1);
    }

    #[test]
    fn truncated_frame_then_valid_frame() {
        let mut edges = press_edges(0x279620, BUTTON_UP, 1, 1, 0);
        edges.truncate(edges.len() / 2);
        let t = edges.last().unwrap().1 + 50_000;
        edges.extend(press_edges(0x279620, BUTTON_UP, 2, 1, t));
        let (frames, _) = decode(&edges);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].rolling_code, 2);
    }

    #[test]
    fn single_hw_sync_pair_rejected() {
        let frame = build_frame(0x279620, BUTTON_UP, 1);
        let mut pulses = vec![hi(HW_SYNC_HALF_US), lo(HW_SYNC_HALF_US)];
        pulses.extend(frame_to_pulses(&frame, 1).into_iter().skip(6)); // drop wake-up + 2 pairs
        let edges = pulses_to_edges(&pulses, 0);
        assert!(decode(&edges).0.is_empty());
    }

    #[test]
    fn duplicate_level_edge_resyncs() {
        let mut edges = vec![(1, 0), (1, 100)];
        edges.extend(press_edges(0x279620, BUTTON_UP, 9, 1, 200_000));
        assert_eq!(decode(&edges).0.len(), 1);
    }

    #[test]
    fn press_tracker_collapses_repeats() {
        let f = |code| RtsFrame { address: 1, button: BUTTON_UP, rolling_code: code, key: 0xA7 };
        let mut t = PressTracker::default();
        assert_eq!(t.on_frame(f(1), 0.0).pressed, Some(f(1)));
        assert_eq!(t.on_frame(f(1), 0.1), PressEvents::default());
        assert_eq!(t.poll(0.5), None);
        assert_eq!(t.poll(1.0), Some((f(1), 2)));
        // new rolling code = new press, ending the previous one
        t.on_frame(f(2), 2.0);
        let e = t.on_frame(f(3), 2.1);
        assert_eq!(e.ended, Some((f(2), 1)));
        assert_eq!(e.pressed, Some(f(3)));
        // TTL expiry splits presses with the same code
        let e = t.on_frame(f(3), 6.0);
        assert_eq!(e.pressed, Some(f(3)));
        assert_eq!(t.presses, 4);
    }
}
