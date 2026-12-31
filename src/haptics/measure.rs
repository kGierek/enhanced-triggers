//! Diagnostic builds only: measurement of the haptics with the controller's accelerometer. Each of the controller's
//! reports contains the acceleration, up to a thousand times a second, which shows the actual motion of the shell,
//! including its decay. It is written to a file next to the settings, together with the output signal, for numerical
//! analysis.
//!
//! On request from the menu, a measurement signal is output: a series of tones, for the response at each frequency, and
//! then identical clicks, first through the usual output and then past the Windows mixer, for the difference in
//! latency.

use std::f32::consts::{PI, TAU};
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use super::sound::{Hurry, Output};

/// Whether this is a diagnostic build. In all others this module does nothing.
pub(crate) const ON: bool = option_env!("ET_TEST").is_some();

/// Sample rate (Hz).
const RATE: f32 = 48_000.0;
/// Maximum size of a file (bytes), about half an hour.
const LARGEST: usize = 192 << 20;
/// Number of pieces, of a quarter of a second each, that are written after the end of the tones.
const AFTER: u32 = 4;
/// The output signal is written at 4 kHz: one value for this many samples.
const EVERY: usize = 12;

/// The latest samples from the controller's reports: time of reading (µs), acceleration on three axes, timestamp of the
/// sensor, travel of R2 and L2; and their total number.
const MOST: usize = 4096;
static TOLD: [[AtomicU64; 2]; MOST] = [const { [const { AtomicU64::new(0) }; 2] }; MOST];
static ALL: AtomicU64 = AtomicU64::new(0);
/// The tones have been requested.
static ASKED: AtomicBool = AtomicBool::new(false);

fn now() -> u32 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_micros() as u32
}

/// Called for each full report of the controller in use, on the thread that reads it. `at`: offset of its buttons.
pub(crate) fn told(report: &[u8], at: usize) {
    if !ON {
        return;
    }
    let Some(motion) = report.get(at + 14..at + 24) else { return };
    let two = |i: usize| u64::from(u16::from_le_bytes([motion[i], motion[i + 1]]));
    // Only one thread reads the controller at a time. A sample is counted after it has been stored, so that none gets
    // into the file in part.
    let n = ALL.load(Relaxed);
    let to = &TOLD[n as usize % MOST];
    to[0].store(u64::from(now()) | two(0) << 32 | two(2) << 48, Relaxed);
    to[1].store(two(4) | two(6) << 16 | two(8) << 32 | u64::from(report[at - 2]) << 48 | u64::from(report[at - 3]) << 56, Relaxed);
    ALL.store(n + 1, Release);
}

/// Called by the menu: requests the tones.
pub(crate) fn ask() {
    ASKED.store(true, Relaxed);
}

/// The tones (Hz), the duration of each (s), and their level.
const TONES: [f32; 24] = [25.0, 31.5, 40.0, 45.0, 50.0, 56.0, 63.0, 71.0, 80.0, 90.0, 100.0, 112.0, 125.0, 140.0, 160.0, 180.0, 200.0, 225.0, 250.0, 280.0, 315.0, 355.0, 400.0, 450.0];
const TONE: f32 = 0.45;
const STRONG: f32 = 0.25;
/// After them two frequencies with increasing levels; and clicks: frequency (Hz) and number of waves, interval (s), and
/// number per side.
const LOUDS: [f32; 5] = [0.05, 0.1, 0.2, 0.4, 0.8];
const CLICKS: [(f32, f32); 4] = [(160.0, 1.5), (100.0, 1.5), (55.0, 1.0), (200.0, 1.25)];
const CLICK: f32 = 0.25;
const EACH: usize = 5;
/// A signal: side, frequency (Hz), level, number of waves (0: a tone), and time since its start (s).
type Part = (usize, f32, f32, f32, f32);

/// At the end the identical clicks: their number, alternating between left and right, and the interval between them
/// (s), which also precedes the first one.
const SAME: usize = 12;
const APART: f32 = 0.5;
fn same(second: f32, clicks: usize) -> Option<Part> {
    let n = (second / APART) as usize;
    (n <= clicks).then_some((n.saturating_sub(1) % 2, 100.0, if n > 0 { 0.5 } else { 0.0 }, 1.5, second - n as f32 * APART))
}
/// In the middle of these clicks the thread sleeps for this long (ms), longer than the buffered signal lasts. In shared
/// mode the latency changes after such a gap (measured: 31 to 57 ms). This shows whether it also changes in exclusive
/// mode.
const STUMBLE: u64 = 35;
fn stumbles(from: u64, frames: usize) -> bool {
    let at = ((SAME / 2) as f32 * APART + APART / 2.0) * RATE;
    (from..from + frames as u64).contains(&(at as u64))
}
/// The number of clicks that are repeated afterwards through the usual output, in a new stream; and the request for
/// them.
const AGAIN: usize = 6;
static ONCE_MORE: AtomicBool = AtomicBool::new(false);

/// Marks a signal in the file. 0: the tones, or the usual haptics. Otherwise the identical clicks: through the usual
/// output, past the Windows mixer, and repeated.
const CLICKS_AS_ALL: u32 = 1;
const CLICKS_ALONE: u32 = 2;
const CLICKS_AGAIN: u32 = 3;

/// Time before the identical clicks (s).
const BEFORE: f32 = (2 * TONES.len() + 4 * LOUDS.len()) as f32 * TONE + (CLICKS.len() * 2 * EACH) as f32 * CLICK;

/// The signal at the time `second`, in the order of the output. None: the end.
fn part(second: f32) -> Option<Part> {
    let tones = 2 * TONES.len();
    let louds = 4 * LOUDS.len();
    let n = (second / TONE) as usize;
    if n < tones {
        return Some((n / TONES.len(), TONES[n % TONES.len()], STRONG, 0.0, second - n as f32 * TONE));
    }
    let m = n - tones;
    if m < louds {
        return Some((m / (2 * LOUDS.len()), [63.0, 160.0][m / LOUDS.len() % 2], LOUDS[m % LOUDS.len()], 0.0, second - n as f32 * TONE));
    }
    if second >= BEFORE {
        return same(second - BEFORE, SAME);
    }
    let second = second - (tones + louds) as f32 * TONE;
    let k = (second / CLICK) as usize;
    let (hz, waves) = CLICKS[(k / (2 * EACH)).min(CLICKS.len() - 1)];
    Some((k / EACH % 2, hz, 0.5, waves, second - k as f32 * CLICK))
}

/// The output at the time `second`, left and right. None: the end.
fn tone(second: f32) -> Option<[f32; 2]> {
    part(second).map(wave)
}

/// The sample of a signal, left and right.
fn wave((side, hz, loud, waves, t): Part) -> [f32; 2] {
    let long = if waves > 0.0 { waves / hz } else { TONE - 0.05 };
    let ease = |t: f32| 0.5 - 0.5 * (PI * (t / if waves > 0.0 { 0.35 * long } else { 0.02 }).clamp(0.0, 1.0)).cos();
    let x = if t < long { (TAU * hz * t).sin() * ease(t) * ease(long - t) * loud } else { 0.0 };
    if side == 0 { [x, 0.0] } else { [0.0, x] }
}

/// The threads that write a file, until [`leave`].
static WRITERS: Mutex<Vec<Sender<Vec<u8>>>> = Mutex::new(Vec::new());

/// Creates a file next to the settings, which is written by a thread of its own. An empty piece ends it.
fn file(name: &str) -> Option<Sender<Vec<u8>>> {
    let mut file = File::create(crate::settings::beside(name)?).ok()?;
    let (to, all) = channel::<Vec<u8>>();
    WRITERS.lock().unwrap_or_else(|e| e.into_inner()).push(to.clone());
    let inside = crate::unload::Inside::enter();
    std::thread::spawn(move || {
        _ = all.iter().take_while(|piece| !piece.is_empty()).all(|piece| file.write_all(&piece).is_ok());
        drop((file, inside));
    });
    Some(to)
}

/// Called before the module is unloaded: closes the files and ends their threads.
pub(super) fn leave() {
    for to in WRITERS.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
        _ = to.send(Vec::new());
    }
}

/// Writes a record to a separate file, with its time by the same clock: the motion of the vehicle's wheels, its
/// contacts, the title's sounds meanwhile, or the effects generated from them. `sort`: type of the record. Must not be
/// called on the title's audio thread.
pub(crate) fn note(sort: u8, what: &[u8]) {
    static TO: OnceLock<Option<Sender<Vec<u8>>>> = OnceLock::new();
    static SIZE: AtomicU64 = AtomicU64::new(0);
    if !ON || SIZE.fetch_add(what.len() as u64 + 6, Relaxed) > LARGEST as u64 {
        return;
    }
    if let Some(to) = TO.get_or_init(|| file("EnhancedTriggers-wheels.bin")) {
        let _ = to.send([&[sort, what.len() as u8][..], &now().to_le_bytes(), what].concat());
    }
}

/// The file for the tones, and the number of pieces to be written after their end.
type Tones = Option<(Sender<Vec<u8>>, u32)>;
/// Passes that file on from one output to the next, as the last clicks are output in other streams.
static TONES_TO: Mutex<Tones> = Mutex::new(None);

/// Writes the data of one output.
pub(super) struct Measure {
    to: Option<Sender<Vec<u8>>>,
    /// The same for the tones and the clicks, in a file of their own.
    tones: Tones,
    /// Number of bytes written; and number of the controller's samples up to which they have been written.
    size: usize,
    read: u64,
    /// The next piece: the output signal, and when it began (µs); and the samples for its next value, their sum and
    /// their number.
    given: Vec<u8>,
    from: u32,
    sum: [f32; 2],
    n: usize,
    /// Position in the tones, and in the repeated clicks (samples; None: not active); whether the tones have just
    /// ended; and the mark of the present signal.
    plays: Option<u64>,
    again: Option<u64>,
    over: bool,
    what: u32,
}

impl Measure {
    pub(super) fn new() -> Self {
        // One file per run of the game; later outputs are added to it.
        static FILE: OnceLock<Option<Sender<Vec<u8>>>> = OnceLock::new();
        let to = if ON { FILE.get_or_init(|| file("EnhancedTriggers-felt.bin")).clone() } else { None };
        let tones = TONES_TO.lock().unwrap_or_else(|e| e.into_inner()).take();
        Self { to, tones, size: 0, read: ALL.load(Acquire), given: Vec::new(), from: 0, sum: [0.0; 2], n: 0, plays: None, again: None, over: false, what: 0 }
    }

    /// Whether the tones have ended, only once: the identical clicks follow in exclusive mode ([`alone`]).
    pub(super) fn over(&mut self) -> bool {
        std::mem::take(&mut self.over)
    }

    /// Sets the mark of the signal from here on.
    fn is(&mut self, what: u32) {
        if self.what != what {
            self.flush();
            self.what = what;
        }
    }

    /// Called with each block just before it is output: writes it to the file, or replaces it by the tones. Without
    /// effect in other builds.
    pub(super) fn block(&mut self, block: &mut [[f32; 2]]) {
        if !ON {
            return;
        }
        if ASKED.swap(false, Relaxed) {
            self.plays = Some(0);
            self.tones = file("EnhancedTriggers-tones.bin").map(|to| (to, AFTER));
            tracing::info!("measure: the tones begin");
        }
        if ONCE_MORE.swap(false, Relaxed) {
            self.again = Some(0);
        }
        if let Some(plays) = self.again {
            for (i, to) in (plays..).zip(block.iter_mut()) {
                *to = same(i as f32 / RATE, AGAIN).map_or([0.0; 2], wave);
            }
            self.is(CLICKS_AGAIN);
            self.again = Some(plays + block.len() as u64).filter(|&plays| same(plays as f32 / RATE, AGAIN).is_some());
            self.write(block);
            if self.again.is_none() {
                self.is(0);
                tracing::info!("measure: all of it is over");
            }
            return;
        }
        if let Some(plays) = self.plays {
            for (i, to) in (plays..).zip(block.iter_mut()) {
                *to = tone(i as f32 / RATE).unwrap_or_default();
            }
            if plays as f32 / RATE >= BEFORE {
                self.is(CLICKS_AS_ALL);
                if stumbles(plays.saturating_sub((BEFORE * RATE) as u64), block.len()) {
                    std::thread::sleep(Duration::from_millis(STUMBLE));
                }
            }
            self.plays = Some(plays + block.len() as u64).filter(|&plays| tone(plays as f32 / RATE).is_some());
            self.write(block);
            if self.plays.is_none() {
                self.over = true;
                self.is(0);
                tracing::info!("measure: the tones are over");
            }
            return;
        }
        self.write(block);
    }

    /// Adds the output signal to the file.
    fn write(&mut self, block: &[[f32; 2]]) {
        if self.to.is_none() && self.tones.is_none() {
            return;
        }
        if self.given.is_empty() {
            self.from = now();
        }
        for x in block.iter() {
            self.sum = [self.sum[0] + x[0], self.sum[1] + x[1]];
            self.n += 1;
            if self.n == EVERY {
                self.given.extend(self.sum.iter().flat_map(|s| ((s / EVERY as f32).clamp(-1.0, 1.0) * 32767.0).to_le_bytes_16()));
                (self.sum, self.n) = ([0.0; 2], 0);
            }
        }
        // Every quarter of a second.
        if self.given.len() >= 4000 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.given.is_empty() {
            return;
        }
        let given = std::mem::take(&mut self.given);
        let mut piece = Vec::with_capacity(given.len() + 6000);
        piece.extend_from_slice(b"OUT1");
        piece.extend((given.len() as u32).to_le_bytes());
        piece.extend(self.from.to_le_bytes());
        piece.extend(given);
        let all = ALL.load(Acquire);
        let from = self.read.max(all.saturating_sub(MOST as u64 - 64));
        piece.extend_from_slice(b"PAD1");
        piece.extend(((all - from) as u32 * 16).to_le_bytes());
        piece.extend((u32::from(crate::settings::haptics_feel() as u8) | self.what << 8).to_le_bytes());
        for n in from..all {
            TOLD[n as usize % MOST].iter().for_each(|x| piece.extend(x.load(Relaxed).to_le_bytes()));
        }
        self.read = all;
        if let Some((to, left)) = &mut self.tones {
            let there = to.send(piece.clone()).is_ok();
            *left -= u32::from(self.plays.is_none() && self.again.is_none() && self.what == 0);
            if *left == 0 || !there {
                self.tones = None;
                tracing::info!("measure: the tones are written: {there}");
            }
        }
        self.size += piece.len();
        if self.size > LARGEST || self.to.as_ref().is_some_and(|to| to.send(piece).is_err()) {
            self.to = None;
        }
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        if self.tones.is_some() {
            *TONES_TO.lock().unwrap_or_else(|e| e.into_inner()) = self.tones.take();
        }
    }
}

/// Outputs the identical clicks in exclusive mode, and writes them to the same file. The mod's usual stream has been
/// closed before; it is opened again afterwards, for the repeated clicks. Exclusive mode would end the streams of other
/// programs on this output, which might not recover by themselves: it is not used if there are any.
pub(super) fn alone(output: &Output) {
    ONCE_MORE.store(true, Relaxed);
    match output.other_sessions().map(|sessions| sessions.len()) {
        Some(0) => {}
        Some(n) => return tracing::info!("measure: {n} others have a stream on the controller's output: no exclusive mode"),
        None => return tracing::info!("measure: Windows does not report the other streams on the controller's output: no exclusive mode"),
    }
    let mut tries = 0;
    // Blocks of 3 ms, the shortest that the output accepts.
    let mut stream = loop {
        match output.open_exclusive(144) {
            Ok(alone) => break alone,
            // Windows may not have released the mod's previous stream yet.
            Err(_) if tries < 5 && super::wanted() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return tracing::info!("measure: exclusive mode is not available on the controller's output, shared mode continues; {}", e.1),
        }
    };
    tracing::info!("measure: the controller's output is in exclusive mode");
    let _hurry = Hurry::new();
    let (mut measure, mut plays, mut went) = (Measure::new(), 0u64, Ok(0));
    measure.is(CLICKS_ALONE);
    while went.is_ok() && super::wanted() && same(plays as f32 / RATE, SAME).is_some() {
        went = stream.turn(|block| {
            if stumbles(plays, block.len()) {
                std::thread::sleep(Duration::from_millis(STUMBLE));
            }
            for (i, to) in (plays..).zip(block.iter_mut()) {
                *to = same(i as f32 / RATE, SAME).map_or([0.0; 2], wave);
            }
            plays += block.len() as u64;
            measure.write(block);
        });
    }
    measure.flush();
    let how = went.map_or_else(|e| format!("it ended after {:.1} s ({e:#010x})", plays as f32 / RATE), |_| format!("{:.1} s of it", plays as f32 / RATE));
    tracing::info!("measure: past Windows' mixer: {how}, {}", stream.stats());
}

trait Two {
    fn to_le_bytes_16(self) -> [u8; 2];
}
impl Two for f32 {
    fn to_le_bytes_16(self) -> [u8; 2] {
        (self as i16).to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tones_come_one_after_another_and_end() {
        let all: Vec<[f32; 2]> = (0..).map_while(|i| tone(i as f32 / RATE)).collect();
        let long = all.len() as f32 / RATE;
        assert!((40.5..40.7).contains(&BEFORE) && (long - BEFORE - 6.5).abs() < 0.01, "{BEFORE} and {long} s");
        assert!(all.iter().flatten().all(|x| x.abs() <= 0.8) && all.iter().all(|x| x[0] == 0.0 || x[1] == 0.0));
        // No step in the signal, which would be a click of its own.
        let steepest = all.windows(2).map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs())).fold(0.0, f32::max);
        assert!(steepest < 0.02, "{steepest}");
        assert_eq!(part(0.0).map(|p| (p.0, p.1)), Some((0, 25.0)));
        assert_eq!(part(24.5 * TONE).map(|p| (p.0, p.1)), Some((1, 25.0)));
        // The last click before the identical ones.
        assert_eq!(part(BEFORE - 0.01).map(|p| (p.0, p.1)), Some((1, 200.0)));
        // The identical clicks: twelve, alternating, half a second apart; the same ones as in exclusive mode.
        let clicks = &all[(BEFORE * RATE) as usize..];
        let begins = |side: usize| (1..clicks.len()).filter(|&i| clicks[i][side] != 0.0 && clicks[i.saturating_sub(960)..i].iter().all(|x| x[side] == 0.0)).map(|i| (i as f32 / 4800.0).round() as u32).collect::<Vec<_>>();
        assert_eq!((begins(0), begins(1)), (vec![5, 15, 25, 35, 45, 55], vec![10, 20, 30, 40, 50, 60]));
        // Except for the last samples, whose number depends on the rounding.
        assert!((311_990..312_010).contains(&clicks.len()), "{}", clicks.len());
        assert!(clicks.iter().enumerate().take(311_990).all(|(i, x)| same(i as f32 / RATE, SAME).is_some_and(|p| (wave(p)[0] - x[0]).abs() < 0.01 && (wave(p)[1] - x[1]).abs() < 0.01)));
        assert!(same(6.51, SAME).is_none() && same(3.49, AGAIN).is_some() && same(3.51, AGAIN).is_none());
        // One gap, between the sixth and the seventh click, whatever the block size.
        for frames in [144, 160, 480, 1056] {
            let at: Vec<u64> = (0..312_000 / frames as u64).map(|n| n * frames as u64).filter(|&from| stumbles(from, frames)).collect();
            assert!(at.len() == 1 && (at[0] as f32 / RATE - 3.25).abs() < 0.03, "{frames}: {at:?}");
        }
    }
}
