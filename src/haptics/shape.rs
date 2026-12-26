//! The haptics' way from the game's mixer to the pad's sound output, all but Windows: `Ring` hands them from the
//! game's audio thread to ours, `Feed` takes them from there at the sound card's pace, `Shape` makes them as loud as
//! the actuators are to get them, with the ordinary rumble in the same stream.

use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*, fence};

/// Frames a second, the game's mixer's and the pad's.
const RATE: f32 = 48_000.0;
/// Frames the game's mixer makes at a time.
const PUSH: usize = 256;
/// Frames the ring holds: 170 ms.
const RING: usize = 8192;

/// What is no number, or none the game would make, is silence; so is what is far too faint to be felt (what is
/// next to nothing is slow to reckon with).
fn clean(x: f32) -> f32 {
    let size = x.abs();
    if (size > 1e-7) & (size < 1e3) { x } else { 0.0 }
}

/// What a value moves in one frame, of the way to where it is to be, to follow in so many seconds.
const fn pace(seconds: f32) -> f32 {
    1.0 / (RATE * seconds)
}

/// The last of what the game made, from its audio thread to ours: one writes, one reads, nobody waits. The oldest
/// is written over; a reader that is too late notices.
pub(super) struct Ring {
    frames: [[AtomicU32; 2]; RING],
    got: AtomicU64,
}

impl Ring {
    pub(super) const fn new() -> Self {
        Self { frames: [const { [const { AtomicU32::new(0) }; 2] }; RING], got: AtomicU64::new(0) }
    }

    /// From the game's audio thread: 256 more frames.
    pub(super) fn push(&self, left: &[f32; PUSH], right: &[f32; PUSH]) {
        // The last push may have been another thread's.
        let got = self.got.load(Acquire);
        // Whoever sees a frame of this push also sees `got` as it is now: `copy` goes by that.
        fence(Release);
        let to = &self.frames[got as usize % RING..][..PUSH];
        for (to, (left, right)) in to.iter().zip(left.iter().zip(right)) {
            to[0].store(left.to_bits(), Relaxed);
            to[1].store(right.to_bits(), Relaxed);
        }
        self.got.store(got + PUSH as u64, Release);
    }

    /// How many frames were ever pushed.
    pub(super) fn got(&self) -> u64 {
        self.got.load(Acquire)
    }

    /// The frames from the `from`th on. False: they are not all there yet, or not any more.
    fn copy(&self, from: u64, to: &mut [[f32; 2]]) -> bool {
        if from + to.len() as u64 > self.got() {
            return false;
        }
        for (i, to) in (from as usize..).zip(to.iter_mut()) {
            *to = [0, 1].map(|side| clean(f32::from_bits(self.frames[i % RING][side].load(Relaxed))));
        }
        fence(Acquire);
        // The next push may be on its way: what it writes over counts as gone.
        self.got.load(Relaxed) + PUSH as u64 <= from + RING as u64
    }
}

/// Frames of a fade, in or out: 3 ms.
const FADE: usize = 144;
/// Frames read from the ring at once.
const CHUNK: usize = 256;

// How many frames are to wait (48 are a millisecond), counted as what is left over after a block was taken.
/// When it is at its lowest.
const SAFE: f32 = 48.0;
/// On average at most, however late the game is at times.
const DEEPEST: f32 = 960.0;
/// This many more than there should be on average, and it jumps forward.
const TOO_MANY: f32 = 720.0;
/// One dry run raises the average by this many at most.
const GROWS: f32 = 240.0;
/// Nothing came for as long as this many: the game stands still.
const STILL: usize = 1920;
/// A dip under the average is over, and counts, if this many frames later it was made up for.
const OVER: usize = 3840;
/// For how long it is remembered how late the game was: so many times so many frames (3 minutes).
const DIPS: usize = 6;
const DIP: usize = 30 * 48_000;

/// How much faster or slower than the sound card's pace it is read at most.
const FASTEST: f32 = 0.005;
/// Seconds: over how long the average is, in how long what is too much is worked off, how slowly the speed changes,
/// and how soon it is known how far the two clocks are apart.
const MEAN: f32 = 0.3;
const EVENS: f32 = 1.0;
const EASES: f32 = 0.3;
const KNOWS: f32 = 5.0;
/// Frames after a start in which the clocks are not judged (3 s): first what it began with too much is worked off.
const SETTLES: usize = 144_000;

/// How far up a fade in is at its `i`th frame.
fn ramp(i: usize) -> f32 {
    let t = (i + 1) as f32 / (FADE + 1) as f32;
    t * t * (3.0 - 2.0 * t)
}

/// From the ring, filled at the game's pace, to blocks at the sound card's. The game is late at times and makes up for
/// it, and no two clocks run the same. So a few frames wait in the ring: as many as the game was late in the last
/// minutes, not more. They are kept there by reading a little faster or slower, which nobody feels. Where the game
/// stands still it is silent, and starts again once enough waits.
pub(super) struct Feed {
    /// None: it plays. Else it is silent, for so many frames by now.
    silent: Option<usize>,
    /// The next frame to read as the ring counts them, and how far on to the one after it (in 1/2^32).
    at: u64,
    part: u32,
    /// The last frame given, how far the fade in is, what fades out under it and how far that is.
    last: [f32; 2],
    fade: usize,
    tail: [[f32; 2]; FADE],
    gone: usize,
    /// How many were pushed as of the last call (MAX: there was none), and how many given since that was new.
    seen: u64,
    same: usize,
    /// How many are left over on average; how much faster than the sound card it reads now, and over some seconds: that
    /// far are the clocks apart. For how many frames it has played since its start.
    mean: f32,
    speed: f32,
    drift: f32,
    plays: usize,
    /// The last dip under the average, what it was under since on the whole, and for how many frames.
    dip: f32,
    under: f32,
    since: usize,
    /// The deepest that counted of each of the last half minutes, the newest first.
    dips: [f32; DIPS],
    age: usize,
    stats: FeedStats,
    calls: u32,
}

/// What `Feed` did since the last look; waiting: frames in the ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FeedStats {
    /// Times it ran dry (each stop of the game is one), and times it jumped forward as too much waited.
    pub dry: u32,
    pub jumps: u32,
    /// The fewest after a block was taken, the average over the time, the most before one was. 0: nothing came.
    pub least: f32,
    pub mean: f32,
    pub most: f32,
    /// How much faster than the sound card it read on average: where nothing went wrong, so far are the clocks apart.
    pub speed: f32,
}

impl FeedStats {
    const NEW: Self = Self { dry: 0, jumps: 0, least: f32::MAX, mean: 0.0, most: 0.0, speed: 0.0 };
}

impl fmt::Display for FeedStats {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.most == 0.0 {
            return write!(f, "nothing came from the game");
        }
        let [least, mean, most] = [self.least, self.mean, self.most].map(|frames| frames * 1000.0 / RATE);
        write!(f, "{least:.1} to {most:.1} ms waiting, {mean:.1} on average; ran dry {}x, jumped {}x", self.dry, self.jumps)?;
        write!(f, "; speed {:+.3}%", self.speed * 100.0)
    }
}

impl Feed {
    pub(super) const fn new() -> Self {
        let mut dips = [0.0; DIPS];
        // To begin with: room for one push, whenever it comes.
        dips[0] = PUSH as f32;
        Self {
            silent: Some(usize::MAX), at: 0, part: 0, last: [0.0; 2], fade: 0, tail: [[0.0; 2]; FADE], gone: FADE, seen: u64::MAX, same: 0,
            mean: 0.0, speed: 0.0, drift: 0.0, plays: 0, dip: 0.0, under: 0.0, since: 0, dips, age: 0, stats: FeedStats::NEW, calls: 0,
        }
    }

    /// Fills `to` (up to 4800 frames) with the next of what the game made; silence where it made nothing.
    pub(super) fn take(&mut self, ring: &Ring, to: &mut [[f32; 2]]) {
        to.fill([0.0; 2]);
        if to.is_empty() {
            return;
        }
        let got = ring.got();
        self.look(ring, got, to.len());
        let mut played = 0;
        if self.silent.is_none() {
            self.steer(got, to.len());
            played = self.read(ring, got, to);
            for frame in &mut to[..played.min(FADE - self.fade)] {
                *frame = frame.map(|x| x * ramp(self.fade));
                self.fade += 1;
            }
            self.add_tail(&mut to[..played]);
            if played < to.len() {
                if played > 0 {
                    self.last = to[played - 1];
                }
                self.let_go(ring, got);
                self.silent = Some(to.len() - played);
                self.stats.dry += 1;
            }
        }
        self.add_tail(&mut to[played..]);
        self.last = to[to.len() - 1];
    }

    /// Since the last look.
    pub(super) fn stats(&mut self) -> FeedStats {
        let calls = std::mem::take(&mut self.calls).max(1) as f32;
        let s = std::mem::replace(&mut self.stats, FeedStats::NEW);
        FeedStats { least: s.least.min(s.most), mean: s.mean / calls, speed: s.speed / calls, ..s }
    }

    /// How many are to be left over on average: enough for the game to be as late as it was.
    fn target(&self) -> f32 {
        (self.dips.iter().fold(0.0, |a: f32, &b| a.max(b)) + SAFE).min(DEEPEST)
    }

    /// How many are left over once `n` more are taken.
    fn left(&self, got: u64, n: usize) -> f32 {
        (got - self.at) as f32 - n as f32 * (1.0 + self.speed)
    }

    /// Whether it is to play the next `n`, and from where: after a silence, or with too much waiting.
    fn look(&mut self, ring: &Ring, got: u64, n: usize) {
        let first = self.seen == u64::MAX;
        self.same = if got == self.seen { self.same + n } else { 0 };
        self.seen = got;
        if first || self.silent.is_some() && self.same > STILL {
            // What was left from before the game stood still is not played any more.
            self.at = got;
        }
        let (left, target) = (self.left(got, n), self.target());
        // A start is as if a push had come just now: then there is enough in any case.
        let (enough, most) = (target + PUSH as f32 / 2.0, target + TOO_MANY);
        if let Some(silent) = self.silent {
            // So many would be left over, had the game made up for all of its delay.
            let whole = self.mean + silent as f32;
            if silent <= STILL && left >= SAFE.max(whole - (target - SAFE)) && left <= most {
                // It has: it was later than there was room for. Now there is, as nothing was left out.
                if whole < DEEPEST {
                    self.dips[0] = self.dips[0].max(whole.min(target - SAFE + GROWS));
                }
                (self.silent, self.mean, self.fade) = (None, whole, 0);
            } else if left >= enough {
                self.start(got, n, target);
            } else {
                self.silent = Some(silent.saturating_add(n));
            }
        } else if left > most && (self.fade.min(self.gone) == FADE || got + PUSH as u64 - self.at > RING as u64) {
            // One fade after the other, unless what comes next is written over already.
            self.let_go(ring, got);
            self.start(got, n, target);
            self.stats.jumps += 1;
        }
    }

    /// Plays the next `n` from where `mean` are left over on average.
    fn start(&mut self, got: u64, n: usize, mean: f32) {
        (self.at, self.part) = (got.saturating_sub(n as u64 + mean as u64 + PUSH as u64 / 2), 0);
        (self.silent, self.mean, self.fade, self.dip, self.plays) = (None, mean, 0, 0.0, 0);
    }

    /// Before the next `n` are read: how fast that is to be.
    fn steer(&mut self, got: u64, n: usize) {
        let (left, frames) = (self.left(got, n), n as f32);
        self.mean += (left - self.mean) * (frames * pace(MEAN)).min(0.125);
        let under = self.mean - left.max(0.0);
        if under > self.dip {
            (self.dip, self.under, self.since) = (under, 0.0, 0);
        } else {
            self.under += under * frames;
            self.since += n;
            if self.since >= OVER {
                // Where it stays under the average the game was not late, but lost the time.
                if self.under / (self.since as f32) < self.dip / 2.0 {
                    self.dips[0] = self.dips[0].max(self.dip);
                }
                self.dip = 0.0;
            }
        }
        self.age += n;
        if self.age >= DIP {
            self.age = 0;
            self.dips.rotate_right(1);
            self.dips[0] = 0.0;
        }
        let speed = (self.drift + (self.mean - self.target()) * pace(EVENS)).clamp(-FASTEST, FASTEST);
        self.speed += (speed - self.speed) * (frames * pace(EASES)).min(1.0);
        self.plays += n;
        if self.plays > SETTLES {
            self.drift += (speed - self.drift) * (frames * pace(KNOWS)).min(1.0);
        }
        let (s, left) = (&mut self.stats, left.max(0.0));
        (s.least, s.mean, s.most, s.speed) = (s.least.min(left), s.mean + left + frames / 2.0, s.most.max(left + frames), s.speed + self.speed);
        self.calls += 1;
    }

    /// The next frames from the ring, as many as there are; how many that is.
    fn read(&mut self, ring: &Ring, got: u64, to: &mut [[f32; 2]]) -> usize {
        let step = ((1.0 + f64::from(self.speed)) * 4_294_967_296.0) as u64;
        // Each is between two of the ring's, and both have to be there.
        let end = (got - self.at).saturating_sub(1) << 32;
        let there = (end + step - 1).saturating_sub(self.part.into()) / step;
        let n = to.len().min(there as usize);
        let mut raw = [[0.0; 2]; CHUNK + 4];
        let mut done = 0;
        for to in to[..n].chunks_mut(CHUNK) {
            let from = u64::from(self.part);
            let next = from + to.len() as u64 * step;
            let raw = &mut raw[..((next - step) >> 32) as usize + 2];
            if !ring.copy(self.at, raw) {
                break;
            }
            for (i, to) in (0..).zip(to.iter_mut()) {
                let at = from + i * step;
                let (a, b) = (raw[(at >> 32) as usize], raw[(at >> 32) as usize + 1]);
                let t = at as u32 as f32 / 4_294_967_296.0;
                *to = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            (self.at, self.part) = (self.at + (next >> 32), next as u32);
            done += to.len();
        }
        done
    }

    /// What would have come next is to fade out under what comes now; the last frame, where nothing would have.
    fn let_go(&mut self, ring: &Ring, got: u64) {
        let mut tail = [[0.0; 2]; FADE];
        let there = self.read(ring, got, &mut tail);
        let last = if there > 0 { tail[there - 1] } else { self.last };
        tail[there..].fill(last);
        for (i, frame) in tail.iter_mut().enumerate() {
            *frame = frame.map(|x| x * ramp(FADE - 1 - i));
        }
        (self.tail, self.gone) = (tail, 0);
    }

    fn add_tail(&mut self, to: &mut [[f32; 2]]) {
        for (frame, tail) in to.iter_mut().zip(&self.tail[self.gone..]) {
            *frame = [frame[0] + tail[0], frame[1] + tail[1]];
            self.gone += 1;
        }
    }
}

/// How loud the two parts are to be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Set {
    /// What the game's haptics are multiplied by: 10.0 is +20 dB.
    pub gain: f32,
    /// The ordinary rumble: 1.0 is as strong as the pad's own.
    pub rumble: f32,
}

// The ordinary rumble as the pad makes it by itself (measured): each motor is one steady tone in its own grip, the
// heavy one's (left) low, the light one's (right) higher. How strong it is changes, never how fast.
/// The two tones, Hz.
const TONES: [f32; 2] = [60.0, 120.0];
/// How strong each is as soon as the pad makes one at all: that is felt clearly already.
const FAINTEST: [f32; 2] = [0.15, 0.10];
/// What is added to that up to full strength: 0.6 together, so that the haptics have room beside it.
const STRONGER: [f32; 2] = [0.45, 0.50];
/// Asked for up to the first of these a motor would not even turn (this game asks for 1 to 4 of 255 nearly all the
/// time): nothing. From there to the second it comes in without a jump.
const COMES_IN: [f32; 2] = [0.02, 0.06];
/// Seconds in which a tone follows what is asked of it.
const FOLLOWS: f32 = 0.010;
/// The haptics as loud as this or louder, the rumble goes down to `DUCKED` of its strength: both tell of the same.
const LOUD: f32 = 0.5;
const DUCKED: f32 = 0.2;
/// Seconds in which it goes down, and comes back.
const DUCKS: f32 = 0.003;
const RETURNS: f32 = 0.150;

/// How strong the tone of the motor `m` is for the strength the game asks for.
fn tone(m: usize, asked: f32) -> f32 {
    let asked = if asked > 0.0 { asked.min(1.0) } else { 0.0 };
    let [from, full] = COMES_IN;
    (FAINTEST[m] + STRONGER[m] * asked) * ((asked - from) / (full - from)).clamp(0.0, 1.0)
}

/// The haptics up to here, Hz: above it nobody feels them and the actuators hardly make them, but they can be heard,
/// and the noise in a shot would take the room that its wave needs.
const FELT: f32 = 800.0;
/// What is louder than this is turned down to it (where nothing is to be cut off, to 1); what then is over 1 (up to 6 dB) is cut off. A shot is a tall peak on a
/// wave of 20 ms: turned down until all of the peak fits, next to nothing would be left of the wave.
const CUT: f32 = 2.0;
/// Frames the limiter takes together: a third of a millisecond.
const STEP: usize = 16;
/// Steps it looks ahead. What comes in comes out this much later: 80 frames, 1.7 ms.
const AHEAD: usize = 5;
/// Steps it stays down for after a peak: half a wave of 60 Hz (8.3 ms), so that it does not swing with a low tone.
const HOLD: usize = 25;
/// Then it lets go, by 600 dB a second: from 15 dB down it is back in 25 ms. This is for one step.
const LETS_GO: f32 = 0.977_237; // 10^(-600 / 20 * STEP / RATE)

/// The numbers of a low-pass of the second order (Butterworth) for so many Hz.
const fn low_pass(hz: f32) -> [f32; 3] {
    let x = std::f32::consts::PI * hz / RATE;
    // The tangent, right to a millionth for what is this small.
    let k = x + x * x * x / 3.0;
    let all = 1.0 + std::f32::consts::SQRT_2 * k + k * k;
    [k * k / all, 2.0 * (k * k - 1.0) / all, (1.0 - std::f32::consts::SQRT_2 * k + k * k) / all]
}

/// A sine by where in its wave it is (0 to 1), right to a thousandth.
fn sine(turn: f32) -> f32 {
    let x = turn - 0.5;
    let y = 16.0 * x * (x.abs() - 0.5);
    y + 0.225 * (y * y.abs() - y)
}

/// The size of a number as a whole one, larger for a larger one: of those the largest is found much faster.
fn size(x: f32) -> i32 {
    x.abs().to_bits() as i32
}

fn sized(size: i32) -> f32 {
    f32::from_bits(size as u32)
}

/// The haptics louder, the ordinary rumble with them, and nothing over what the actuators take.
pub(super) struct Shape {
    /// As the last block ended.
    set: Set,
    /// What the low-pass keeps from one frame to the next.
    low: [[f32; 2]; 2],
    /// How strong the two tones of the rumble are, and where in their waves.
    tones: [f32; 2],
    turns: [f32; 2],
    /// How loud the haptics are (1: `LOUD` or more).
    heard: f32,
    limiter: Limiter,
    input: i32,
}

/// What `Shape` did since the last look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShapeStats {
    /// The loudest of the game's haptics as they came in, and of what went out.
    pub input: f32,
    pub output: f32,
    /// The part of the time in which the limiter turned it down (0 to 1), and by how many dB at most.
    pub limited: f32,
    pub depth: f32,
}

impl fmt::Display for ShapeStats {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "in up to {:.2}, out up to {:.2}", self.input, self.output)?;
        write!(f, "; limited {:.1}% of the time, by {:.1} dB at most", self.limited * 100.0, self.depth)
    }
}

impl Shape {
    pub(super) const fn new() -> Self {
        let set = Set { gain: 0.0, rumble: 0.0 };
        Self { set, low: [[0.0; 2]; 2], tones: [0.0; 2], turns: [0.0; 2], heard: 0.0, limiter: Limiter::NEW, input: 0 }
    }

    /// `block`: in, the game's haptics; out, what the actuators get, within -1 to 1 and 2 ms later than it came in (so
    /// one more block brings out the end). `motors`: what the game asks of the two motors, the heavy one (left) and the
    /// light one, 0 to 1. A new `set` is reached at the block's end.
    pub(super) fn step(&mut self, block: &mut [[f32; 2]], motors: [f32; 2], set: Set) {
        if block.is_empty() {
            return;
        }
        let from = std::mem::replace(&mut self.set, set);
        let tones = [0, 1].map(|m| tone(m, motors[m]));
        let rumbles = [tones, self.tones] != [[0.0; 2]; 2];
        let silent = block.as_flattened().iter().fold(0, |a, x| a | size(*x)) == 0;
        if silent && !rumbles && self.low == [[0.0; 2]; 2] && self.limiter.rests() {
            self.limiter.passed += block.len();
            return;
        }
        let grows = (set.gain - from.gain) / block.len() as f32;
        let (mut loudest, mut low, [b, a1, a2]) = (self.input, self.low, const { low_pass(FELT) });
        for (i, frame) in (1i32..).zip(block.iter_mut()) {
            let gain = from.gain + grows * i as f32;
            for side in 0..2 {
                let raw = clean(frame[side]);
                loudest = loudest.max(size(raw));
                let x = b * raw + low[0][side];
                low[0][side] = 2.0 * b * raw - a1 * x + low[1][side];
                low[1][side] = b * raw - a2 * x;
                frame[side] = x * gain;
            }
        }
        // Silence is to end in nothing, not in next to nothing.
        (self.input, self.low) = (loudest, low.map(|l| l.map(clean)));
        if rumbles {
            self.rumble(block, tones, from.rumble, set.rumble);
        } else {
            self.heard = 0.0;
        }
        self.limiter.step(block);
    }

    /// Whether all of a peak is to fit, nothing of it cut off.
    pub(super) fn whole(&mut self, whole: bool) {
        self.limiter.cut = if whole { 1.0 } else { CUT };
    }

    /// Since the last look.
    pub(super) fn stats(&mut self) -> ShapeStats {
        let l = &mut self.limiter;
        let limited = l.limited as f32 / l.passed.max(1) as f32;
        let told = ShapeStats { input: sized(self.input), output: sized(l.output), limited, depth: 20.0 * (1.0 / l.least).log10() };
        (self.input, l.output, l.passed, l.limited, l.least) = (0, 0, 0, 0, 1.0);
        told
    }

    /// Adds the rumble: its tones on their way to `tones`, its strength from `from` to `to`.
    fn rumble(&mut self, block: &mut [[f32; 2]], tones: [f32; 2], from: f32, to: f32) {
        let grows = (to - from) / block.len() as f32;
        let (mut heard, mut now, mut turns) = (self.heard, self.tones, self.turns);
        for (i, frame) in (1i32..).zip(block.iter_mut()) {
            let loud = (frame[0].abs().max(frame[1].abs()) / LOUD).min(1.0);
            let follows = if loud > heard { pace(DUCKS) } else { pace(RETURNS) };
            // The last bit keeps it from coming next to nothing.
            heard += (loud - heard) * follows + 1e-9;
            let strength = (from + grows * i as f32) * (1.0 - (1.0 - DUCKED) * heard);
            for m in 0..2 {
                now[m] += (tones[m] - now[m]) * pace(FOLLOWS);
                if tones[m] == 0.0 && now[m] < 1e-4 {
                    now[m] = 0.0;
                }
                turns[m] += TONES[m] / RATE;
                if turns[m] >= 1.0 {
                    turns[m] -= 1.0;
                }
                frame[m] += now[m] * strength * sine(turns[m]);
            }
        }
        (self.heard, self.tones, self.turns) = (heard, now, turns);
    }
}

/// Holds each side within -1 to 1. What is louder than `CUT` is turned down to it: smoothly before the peak comes out,
/// for the length of half a wave, and then up again. What still is over 1 is cut off, what is within it stays as it is.
struct Limiter {
    /// `CUT`, or 1.
    cut: f32,
    /// What came in and is still to come out, and the place in it.
    line: [[f32; 2]; AHEAD * STEP],
    at: usize,
    /// The loudest of the step that comes in; how many times `CUT` it was in each of the last steps (1 at least); and what
    /// it goes by.
    peak: [i32; 2],
    peaks: [[f32; 2]; AHEAD + HOLD],
    level: [f32; 2],
    /// How much the last steps let through, and their mean: at the last step's end and at the next one's.
    gains: [[f32; 2]; AHEAD - 1],
    from: [f32; 2],
    to: [f32; 2],
    turn: usize,
    /// Steps of silence in a row.
    calm: usize,
    /// For the log: frames that passed, those that were limited, the loudest that came out, the least let through.
    passed: usize,
    limited: usize,
    output: i32,
    least: f32,
}

impl Limiter {
    const NEW: Self = Self {
        cut: CUT, line: [[0.0; 2]; AHEAD * STEP], at: 0, peak: [0; 2], peaks: [[1.0; 2]; AHEAD + HOLD], level: [1.0; 2],
        gains: [[1.0; 2]; AHEAD - 1], from: [1.0; 2], to: [1.0; 2], turn: 0, calm: 0, passed: 0, limited: 0, output: 0, least: 1.0,
    };

    /// Nothing is in it and nothing is held down: silence in is silence out.
    fn rests(&self) -> bool {
        self.calm >= AHEAD + HOLD && [self.from, self.to] == [[1.0; 2]; 2]
    }

    fn step(&mut self, block: &mut [[f32; 2]]) {
        self.passed += block.len();
        let mut rest = block;
        while !rest.is_empty() {
            let done = self.at % STEP;
            let (now, more) = rest.split_at_mut(rest.len().min(STEP - done));
            let grows = [0, 1].map(|side| (self.to[side] - self.from[side]) / STEP as f32);
            let (from, mut peak, mut output) = (self.from, self.peak, self.output);
            for (i, (frame, late)) in (done as i32 + 1..).zip(now.iter_mut().zip(&mut self.line[self.at..])) {
                for side in 0..2 {
                    peak[side] = peak[side].max(size(frame[side]));
                    let x = std::mem::replace(&mut late[side], frame[side]);
                    frame[side] = (x * (from[side] + grows[side] * i as f32)).clamp(-1.0, 1.0);
                    output = output.max(size(frame[side]));
                }
            }
            (self.peak, self.output, self.at) = (peak, output, (self.at + now.len()) % (AHEAD * STEP));
            if self.at % STEP == 0 {
                self.turn();
            }
            rest = more;
        }
    }

    /// A step has come in, the next is to come out: how much of it is let through at its end. That is the mean of what
    /// the last steps let through, each no more than any peak near it allows: so it is smooth, and never too much.
    fn turn(&mut self) {
        let peak = std::mem::take(&mut self.peak);
        self.calm = if peak == [0; 2] { self.calm + 1 } else { 0 };
        self.peaks[self.turn % (AHEAD + HOLD)] = peak.map(|p| (sized(p) / self.cut).max(1.0));
        let mut level = self.level.map(|l| l * LETS_GO);
        for peak in &self.peaks {
            for side in 0..2 {
                if peak[side] > level[side] {
                    level[side] = peak[side];
                }
            }
        }
        self.level = level;
        self.gains[self.turn % (AHEAD - 1)] = level.map(|l| 1.0 / l);
        self.from = self.to;
        self.to = [0, 1].map(|side| self.gains.iter().map(|g| g[side]).sum::<f32>() / (AHEAD - 1) as f32);
        self.turn += 1;
        let least = self.to[0].min(self.to[1]);
        if least < 1.0 {
            self.limited += STEP;
            self.least = self.least.min(least);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// Numbers from 0 to 1, the same ones each time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn wave(hz: f64, frame: usize) -> f32 {
        (std::f64::consts::TAU * hz * frame as f64 / 48_000.0).sin() as f32
    }

    /// The largest step from one frame to the next, on either side.
    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |a, f| a.max((f[1][0] - f[0][0]).abs()).max((f[1][1] - f[0][1]).abs()))
    }

    fn loudest(of: &[[f32; 2]]) -> f32 {
        of.iter().fold(0.0, |a, f| a.max(f[0].abs()).max(f[1].abs()))
    }

    fn rms(of: &[[f32; 2]], side: usize) -> f32 {
        (of.iter().map(|f| f[side] * f[side]).sum::<f32>() / of.len() as f32).sqrt()
    }

    #[test]
    fn what_was_pushed_is_there_until_it_is_written_over() {
        let ring = Box::new(Ring::new());
        let mut to = [[0.0; 2]; 300];
        assert!(!ring.copy(0, &mut to), "nothing yet");
        for push in 0..50 {
            let at = |i: usize| (push * PUSH + i + 1) as f32 / 100.0;
            ring.push(&std::array::from_fn(at), &std::array::from_fn(|i| -at(i)));
        }
        let got = 50 * PUSH as u64;
        assert_eq!(ring.got(), got);
        let oldest = got - (RING - PUSH) as u64;
        for from in [oldest, oldest + 77, got - 300] {
            assert!(ring.copy(from, &mut to));
            for (i, frame) in to.iter().enumerate() {
                let x = (from as usize + i + 1) as f32 / 100.0;
                assert_eq!(*frame, [x, -x]);
            }
        }
        assert!(!ring.copy(got - 299, &mut to), "not all there yet");
        assert!(!ring.copy(oldest - 1, &mut to), "the next push may be writing there");
    }

    /// One thread writes without a rest, another copies what is oldest: all of it is right or it is told that it is not.
    #[test]
    fn a_reader_that_is_overtaken_notices() {
        static RING_: Ring = Ring::new();
        static ENDS: AtomicBool = AtomicBool::new(false);
        let writer = std::thread::spawn(|| {
            let mut push = 0;
            while !ENDS.load(Relaxed) {
                let x = (push % 4096) as f32 / 8.0 + 1.0;
                RING_.push(&std::array::from_fn(|i| x + i as f32 / 4096.0), &[x; PUSH]);
                push += 1;
            }
        });
        let (mut right, mut lost, mut to) = (0, 0, [[0.0; 2]; 600]);
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < 100 || right == 0 && start.elapsed().as_secs() < 5 {
            for ahead in [0, 1, 700, 7000] {
                let got = RING_.got();
                let from = (got + ahead).saturating_sub((RING - PUSH) as u64);
                if from + 600 > got || !RING_.copy(from, &mut to) {
                    lost += 1;
                    continue;
                }
                right += 1;
                for (i, frame) in (from as usize..).zip(&to) {
                    let x = (i / PUSH % 4096) as f32 / 8.0 + 1.0;
                    assert_eq!(*frame, [x + (i % PUSH) as f32 / 4096.0, x], "frame {i} of {got}");
                }
            }
        }
        ENDS.store(true, Relaxed);
        writer.join().unwrap();
        assert!(right > 0 && lost > 0, "{right} right, {lost} lost");
    }

    /// When the game's pushes come (s): each is due by its clock, `drift` faster than the card's, and `late` by so much.
    fn pushes(seconds: f64, drift: f64, mut late: impl FnMut(usize, f64) -> f64) -> Vec<f64> {
        let mut last = 0.0;
        let one = |i: usize| {
            let due = i as f64 * PUSH as f64 / 48_000.0 / (1.0 + drift);
            last = f64::max(last, due + late(i, due));
            last
        };
        (0..(seconds * 187.5) as usize).map(one).collect()
    }

    struct Played {
        out: Vec<[f32; 2]>,
        feed: Feed,
        /// Of the first seconds, while it learns, and of all after them.
        first: FeedStats,
        rest: FeedStats,
    }

    /// The pushes, with `make(frame)` in them, played in blocks of `n`.
    fn play(times: &[f64], n: usize, learns: f64, make: impl Fn(usize) -> f32) -> Played {
        let (ring, mut feed) = (Box::new(Ring::new()), Feed::new());
        let (mut out, mut next, mut first) = (Vec::new(), 0, None);
        // Not to the very end: there it would run dry.
        while next + 32 < times.len() {
            let now = (out.len() as f64 + 77.0) / 48_000.0;
            while next < times.len() && times[next] <= now {
                let left = std::array::from_fn(|i| make(next * PUSH + i));
                ring.push(&left, &left.map(|x| -x));
                next += 1;
            }
            if now >= learns && first.is_none() {
                first = Some(feed.stats());
            }
            let from = out.len();
            out.resize(from + n, [9.0; 2]);
            feed.take(&ring, &mut out[from..]);
        }
        Played { out, first: first.unwrap_or(FeedStats::NEW), rest: feed.stats(), feed }
    }

    #[test]
    fn a_steady_game_is_played_without_a_gap_in_blocks_of_any_size() {
        for (n, most) in [(32, 8.0), (100, 9.0), (441, 12.0), (480, 12.0), (512, 13.0), (960, 18.0), (4800, 60.0)] {
            let p = play(&pushes(12.0, 0.0001, |_, _| 0.0), n, 4.0, |_| 0.5);
            assert_eq!((p.rest.dry, p.rest.jumps), (0, 0), "{n}: {}", p.rest);
            assert!(p.out[4 * 48_000..].iter().all(|f| (f[0] - 0.5).abs() < 1e-6 && f[1] == -f[0]), "{n}");
            assert!(p.rest.mean / 48.0 < most, "{n}: {}", p.rest);
        }
    }

    /// The game as late as it is at times: after a few seconds it runs dry no more, and what it makes waits no longer than it must.
    #[test]
    fn a_late_game_is_waited_for() {
        let mut dice = Dice(0x1234_5678_9ABC_DEF1);
        let mut woke = 0.0;
        // A loop that sleeps: late by a millisecond at most, one time in a hundred by up to ten.
        let mut sleeps = {
            let mut dice = Dice(99);
            move |_, due: f64| {
                if due > woke {
                    woke = due + dice.roll() * if dice.roll() < 0.01 { 0.010 } else { 0.001 };
                }
                woke - due
            }
        };
        let seconds = 70.0;
        let kinds = [
            ("up to 3 ms", pushes(seconds, 0.0001, |_, _| dice.roll() * 0.003), 12.0),
            ("up to 8 ms", pushes(seconds, 0.0001, |_, _| dice.roll() * 0.008), 15.0),
            ("two at once", pushes(seconds, 0.0001, |i, _| if i % 2 == 0 { 256.0 / 48_000.0 } else { 0.0 }), 15.0),
            ("a loop that sleeps", pushes(seconds, 0.0001, &mut sleeps), 20.0),
        ];
        for (name, times, most) in kinds {
            let p = play(&times, 480, 10.0, |_| 0.5);
            assert!(p.first.dry <= 2 && p.rest.dry <= 2 && p.rest.jumps == 0, "{name}: {}; {}", p.first, p.rest);
            assert!(p.rest.mean / 48.0 < most, "{name}: {}", p.rest);
        }
    }

    #[test]
    fn two_clocks_that_differ_stay_together() {
        for drift in [-0.002, 0.002] {
            let mut dice = Dice(7);
            let p = play(&pushes(60.0, drift, |_, _| dice.roll() * 0.002), 480, 10.0, |_| 0.5);
            assert_eq!((p.rest.dry, p.rest.jumps), (0, 0), "{drift}: {}", p.rest);
            assert!(p.first.dry <= 2 && p.rest.mean / 48.0 < 13.0, "{drift}: {}; {}", p.first, p.rest);
            assert!((f64::from(p.rest.speed) - drift).abs() < 2e-4, "{drift}: {}", p.rest);
        }
    }

    /// The game stands still for 1.5 s (loading), then goes on where it was, or first makes up for it all at once.
    #[test]
    fn a_stop_is_silence_and_nothing_old_comes_after_it() {
        for makes_up in [false, true] {
            let times = pushes(5.0, 0.0, |_, due| if due > 2.0 && (!makes_up || due < 3.5) { if makes_up { 3.5 - due } else { 1.5 } } else { 0.0 });
            // Each frame tells its own number.
            let p = play(&times, 480, 0.0, |frame| (frame + 1) as f32 / 1024.0);
            let number = |at: usize| p.out[at][0] * 1024.0;
            let stop = (2.03 * 48_000.0) as usize;
            assert!(number(2 * 48_000) > 94_000.0);
            assert!(p.out[stop..(3.49 * 48_000.0) as usize].iter().all(|f| *f == [0.0; 2]), "silence");
            let starts = stop + p.out[stop..].iter().position(|f| f[0] != 0.0).unwrap();
            assert!(starts < (3.54 * 48_000.0) as usize, "it is back soon: {starts}");
            // Once faded in: where the game is by then, not where it was.
            let (now, is) = (number(starts + 500), if makes_up { 3.5 } else { 2.0 } * 48_000.0);
            assert!(now > is - 1000.0 && now < is + 2000.0, "{now} for {is}");
            assert_eq!(p.rest.dry, 1, "{}", p.rest);
        }
    }

    /// What a start begins with too much is no difference of the clocks: after some stops in a row there is as much left over
    /// as there should be, not less.
    #[test]
    fn stops_do_not_make_it_misjudge_the_clocks() {
        for late in [0.0, 0.002, 0.004] {
            let p = play(&pushes(16.0, 0.0, |_, due| late + (due / 1.5).floor().min(7.0) * 0.3), 480, 13.5, |_| 0.5);
            assert!(p.rest.dry == 0 && (p.feed.mean - p.feed.target()).abs() < 40.0, "{} for {}; {}", p.feed.mean, p.feed.target(), p.rest);
        }
    }

    #[test]
    fn what_piled_up_is_jumped_over() {
        // It plays, then the game makes 60 ms at once, more than there is time for; and more than the ring holds.
        for many in [12, 100] {
            let mut times = pushes(3.0, 0.0, |_, _| 0.0);
            let at = times.partition_point(|t| *t < 1.5);
            let now = times[at];
            times.splice(at..at, std::iter::repeat_n(now, many));
            let p = play(&times, 480, 1.4, |frame| 0.5 * wave(60.0, frame));
            assert_eq!((p.rest.dry, p.rest.jumps), (0, 1), "{many}: {}", p.rest);
            assert!(p.feed.mean / 48.0 < 10.0, "{many}: {} left over", p.feed.mean);
            assert!(steepest(&p.out) < 0.5 * 0.0079 + 0.5 * 3.0 / 144.0, "{many}: {}", steepest(&p.out));
        }
    }

    /// Dry runs, stops, starts and jumps, with a strong tone all the time.
    #[test]
    fn nothing_ever_clicks() {
        let mut dice = Dice(5);
        let mut times = pushes(20.0, 0.001, |_, due| dice.roll() * 0.009 + if due % 2.0 < 0.1 { 0.03 } else { 0.0 } + if due > 11.0 { 0.7 } else { 0.0 });
        let at = times.partition_point(|t| *t < 5.0);
        times.splice(at..at, std::iter::repeat_n(times[at], 9));
        for n in [32, 480, 1000] {
            let p = play(&times, n, 0.0, |frame| 0.8 * wave(160.0, frame));
            assert!(p.rest.dry > 5 && p.rest.jumps > 0, "{n}: {}", p.rest);
            // The tone's own steps are 0.017; a fade adds 0.0083 at most.
            assert!(steepest(&p.out) < 0.034, "{n}: {}", steepest(&p.out));
            assert!(loudest(&p.out) > 0.79 && loudest(&p.out) < 1.2);
        }
    }

    const LOUDER: Set = Set { gain: 10.0, rumble: 1.0 };
    /// Frames from in to out.
    const DELAY: usize = AHEAD * STEP;

    /// Through a `Shape` that is up already.
    fn shaped(of: &[[f32; 2]], n: usize, motors: [f32; 2], set: Set) -> Vec<[f32; 2]> {
        let mut shape = Shape::new();
        shape.step(&mut [[0.0; 2]; 480], [0.0; 2], set);
        let mut out = of.to_vec();
        out.resize(of.len() + DELAY, [0.0; 2]);
        out.chunks_mut(n).for_each(|block| shape.step(block, motors, set));
        out.split_off(DELAY)
    }

    /// A tone behind the low-pass, which it reaches a little later.
    fn low(hz: f64, frame: usize) -> f32 {
        let r = hz / f64::from(FELT);
        let late = (std::f64::consts::SQRT_2 * r).atan2(1.0 - r * r);
        ((std::f64::consts::TAU * hz * frame as f64 / 48_000.0 - late).sin() / (1.0 + r.powi(4)).sqrt()) as f32
    }

    fn farthest(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
        a.iter().zip(b).fold(0.0, |far, (a, b)| far.max((a[0] - b[0]).abs()).max((a[1] - b[1]).abs()))
    }

    #[test]
    fn the_quiet_is_only_multiplied() {
        for hz in [50.0, 105.0, 340.0] {
            let quiet: Vec<[f32; 2]> = (0..9600).map(|i| [0.09 * wave(hz, i), -0.01 * wave(hz, i)]).collect();
            let out = shaped(&quiet, 480, [0.0; 2], LOUDER);
            let is: Vec<[f32; 2]> = (0..9600).map(|i| [0.9 * low(hz, i), -0.1 * low(hz, i)]).collect();
            assert!(farthest(&out[960..], &is[960..]) < 0.002, "{hz} Hz: {} off", farthest(&out[960..], &is[960..]));
            // To the last bit: whatever is not over 1 is the same, however loud.
            let twice = shaped(&quiet.iter().map(|f| f.map(|x| x / 2.0)).collect::<Vec<_>>(), 480, [0.0; 2], LOUDER);
            assert!(out.iter().zip(&twice).skip(960).all(|(a, b)| *a == b.map(|x| x * 2.0)));
        }
        // What is only heard is not in it.
        let whistle: Vec<[f32; 2]> = (0..9600).map(|i| [0.09 * wave(5000.0, i); 2]).collect();
        assert!(loudest(&shaped(&whistle, 480, [0.0; 2], LOUDER)[960..]) < 0.03);
    }

    #[test]
    fn nothing_goes_over_one() {
        let mut dice = Dice(3);
        let noise: Vec<[f32; 2]> = (0..48_000).map(|i| [0, 1].map(|_| if i / 2400 % 2 == 0 { dice.roll() as f32 * 4.4 - 2.2 } else { 0.01 })).collect();
        let clicks: Vec<[f32; 2]> = (0..48_000).map(|i| [if i % 977 < 9 { 2.2 } else { 0.0 }, if i % 1331 < 20 { -1.1 } else { 0.05 }]).collect();
        let tones: Vec<[f32; 2]> = (0..48_000).map(|i| [2.0 * wave(60.0, i), 0.3 * wave(33.0, i) + 0.3 * wave(170.0, i)]).collect();
        for of in [noise, clicks, tones] {
            let out = shaped(&of, 480, [1.0; 2], LOUDER);
            assert!(loudest(&out) <= 1.0 && loudest(&out) > 0.95, "{}", loudest(&out));
        }
    }

    /// 6 dB of a wave's tops are cut off, however loud it is: it is turned down for the rest, and that does not swing.
    #[test]
    fn a_loud_tone_is_the_same_wave_however_loud() {
        for hz in [60.0, 160.0] {
            let tone: Vec<[f32; 2]> = (0..24_000).map(|i| [0.5 * wave(hz, i), 2.0 * wave(hz, i)]).collect();
            let out = &shaped(&tone, 480, [0.0; 2], LOUDER)[4800..];
            let is: Vec<[f32; 2]> = (4800..24_000).map(|i| [(CUT * low(hz, i) * (1.0 + (hz / 800.0).powi(4)).sqrt() as f32).clamp(-1.0, 1.0); 2]).collect();
            assert!(farthest(out, &is) < 0.01, "{hz} Hz: {} off", farthest(out, &is));
        }
    }

    /// Modelled on the player's shots: one or two decaying waves of 120 Hz, up to 1.2, under a burst of noise.
    /// Most of what clipping would yield is preserved, instead of attenuating the signal until its peak fits.
    #[test]
    fn a_shot_keeps_its_wave() {
        let mut dice = Dice(8);
        let shot: Vec<[f32; 2]> = (0..4800).map(|i| { let t = i as f32 / 48_000.0; let x = 0.9 * wave(120.0, i) * (-t / 0.012).exp() + (dice.roll() as f32 - 0.5) * (-t / 0.003).exp(); [x; 2] }).collect();
        let out = shaped(&shot, 480, [0.0; 2], LOUDER);
        assert!(rms(&out[..960], 0) > 0.65, "{}", rms(&out[..960], 0));
    }

    #[test]
    fn a_bang_does_not_swallow_the_quiet_after_it() {
        // A hit of 20 ms at 2.0 on the left (after the gain 26 dB too loud) in a quiet tone on both sides.
        let both: Vec<[f32; 2]> = (0..24_000).map(|i| { let quiet = 0.02 * wave(160.0, i); [quiet + if (9600..10_560).contains(&i) { 2.0 * wave(50.0, i - 9600) } else { 0.0 }, quiet] }).collect();
        let out = shaped(&both, 480, [0.0; 2], LOUDER);
        assert!(loudest(&out[9600..10_560]) > 0.99, "the hit is there in full");
        assert!(rms(&out[9000..9300], 0) > 0.14, "not down before it");
        let ms = |from: usize, side: usize| rms(&out[10_560 + from * 48..][..300], side) / (0.2 * 0.5f32.sqrt());
        assert!(ms(5, 0) < 0.3 && ms(40, 0) > 0.9 && ms(50, 0) > 0.99, "{} {} {}", ms(5, 0), ms(40, 0), ms(50, 0));
        assert!(ms(0, 1) > 0.99, "and the other side has nothing to do with it");
    }

    /// 60 Hz in the left grip, 120 Hz in the right one, as strong as asked; nothing for what would not turn a motor.
    #[test]
    fn the_rumble_is_the_pads_own() {
        let silence = vec![[0.0; 2]; 48_000];
        for (asked, left, right) in [(1.0, 0.6, 0.6), (0.5, 0.375, 0.35), (0.06, 0.177, 0.13), (0.04, 0.084, 0.06)] {
            let out = &shaped(&silence, 480, [asked, asked], LOUDER)[9600..];
            for (side, strong) in [left, right].into_iter().enumerate() {
                assert!((rms(out, side) * 2f32.sqrt() - strong).abs() < 0.002, "{asked}: {}", rms(out, side) * 2f32.sqrt());
                let waves = out.windows(2).filter(|f| f[0][side] < 0.0 && f[1][side] >= 0.0).count();
                assert!(waves.abs_diff([48, 96][side]) <= 1, "{waves} in 0.8 s");
            }
        }
        for asked in [4.0 / 255.0, 0.02, 0.0, -1.0, f32::NAN] {
            assert_eq!(loudest(&shaped(&silence, 480, [asked; 2], LOUDER)), 0.0, "{asked}");
        }
        let one = shaped(&silence, 480, [0.0, 1.0], LOUDER);
        assert_eq!((rms(&one, 0), rms(&one, 1) > 0.4), (0.0, true));
        assert!(rms(&shaped(&silence, 480, [1.0; 2], Set { rumble: 0.5, ..LOUDER })[9600..], 0) < 0.22);
    }

    #[test]
    fn the_rumble_makes_room_for_the_haptics() {
        // The haptics on the left only for half a second; the right motor turns.
        let both: Vec<[f32; 2]> = (0..72_000).map(|i| [if (24_000..48_000).contains(&i) { 0.08 * wave(80.0, i) } else { 0.0 }, 0.0]).collect();
        let out = shaped(&both, 480, [0.0, 1.0], LOUDER);
        let right = |from: usize| rms(&out[from..][..4800], 1) * 2f32.sqrt();
        assert!((right(19_000) - 0.6).abs() < 0.002 && right(40_000) < 0.15, "{} {}", right(19_000), right(40_000));
        assert!(right(50_000) < 0.45 && right(66_000) > 0.55, "{} {}", right(50_000), right(66_000));
    }

    #[test]
    fn nothing_changes_in_a_step() {
        let mut shape = Shape::new();
        let mut out = Vec::new();
        let sets = [LOUDER, Set { gain: 0.0, rumble: 0.0 }, Set { gain: 5.0, rumble: 2.0 }, LOUDER];
        for i in 0..200 {
            let mut block = [[0.05; 2]; 480];
            shape.step(&mut block, if i % 3 == 0 { [1.0, 0.0] } else { [0.0, 0.5] }, sets[i / 7 % 4]);
            out.extend(block);
        }
        assert!(steepest(&out) < 0.02, "{}", steepest(&out));
        // As it is ended: down in four blocks, and one more for what is on its way.
        out.clear();
        for i in 0..5 {
            let left = 1.0 - (i as f32 + 1.0).min(4.0) / 4.0;
            let mut block = [[0.05; 2]; 480];
            shape.step(&mut block, [1.0; 2], Set { gain: 10.0 * left, rumble: left });
            out.extend(block);
        }
        assert!(loudest(&out[..480]) > 0.4 && steepest(&out) < 0.01);
        assert_eq!(loudest(&out[4 * 480 + DELAY..]), 0.0);
    }

    #[test]
    fn what_is_no_number_is_silence() {
        let tone: Vec<[f32; 2]> = (0..9600).map(|i| [0.05 * wave(100.0, i); 2]).collect();
        let (mut with, mut without) = (tone.clone(), tone);
        for (i, x) in [f32::NAN, f32::INFINITY, -f32::INFINITY, f32::MAX, 1e30, f32::MIN_POSITIVE / 8.0].into_iter().enumerate() {
            with[1000 + i * 700] = [x, -x];
            without[1000 + i * 700] = [0.0; 2];
        }
        assert!(shaped(&with, 480, [1.0; 2], LOUDER) == shaped(&without, 480, [1.0; 2], LOUDER));
        // On its way through `Feed`, too.
        let p = play(&pushes(1.0, 0.0, |_, _| 0.0), 480, 0.0, |frame| if frame % 999 == 0 { f32::NAN } else { 0.5 });
        assert!(loudest(&p.out) <= 0.5 && p.out.iter().flatten().all(|x| x.is_finite()));
    }

    #[test]
    fn silence_in_is_silence_out() {
        let mut shape = Shape::new();
        for i in 0..100 {
            shape.step(&mut std::array::from_fn::<_, 480, _>(|k| [2.0 * wave(60.0, i * 480 + k); 2]), [1.0; 2], LOUDER);
        }
        let mut last = 0;
        for i in 0..100 {
            let mut block = [[0.0; 2]; 480];
            shape.step(&mut block, [0.0; 2], LOUDER);
            if loudest(&block) > 0.0 {
                last = i;
            }
        }
        assert!(last <= 10, "silent after {last} blocks");
        assert!(shape.limiter.rests() && shape.tones == [0.0; 2]);
    }

    #[test]
    fn the_size_of_the_blocks_does_not_matter() {
        let mut dice = Dice(11);
        let of: Vec<[f32; 2]> = (0..20_000).map(|i| [wave(70.0, i) * (i % 7000) as f32 / 7000.0, dice.roll() as f32 * 0.3]).collect();
        let whole = shaped(&of, 480, [0.7, 0.3], LOUDER);
        for n in [1, 32, 333, 4800] {
            let off = farthest(&shaped(&of, n, [0.7, 0.3], LOUDER), &whole);
            assert!(off < 1e-4, "{n}: {off}");
        }
    }

    #[test]
    fn the_log_is_told_in_a_line() {
        let stats = FeedStats { dry: 2, jumps: 1, least: 48.0, mean: 403.0, most: 754.0, speed: -0.00012 };
        assert_eq!(stats.to_string(), "1.0 to 15.7 ms waiting, 8.4 on average; ran dry 2x, jumped 1x; speed -0.012%");
        assert_eq!(Feed::new().stats().to_string(), "nothing came from the game");
        let mut shape = Shape::new();
        shape.step(&mut [[0.0; 2]; 480], [0.0; 2], LOUDER);
        for i in 0..100 {
            shape.step(&mut [[if i < 50 { 0.05 } else { 0.4 }, 0.0]; 480], [0.0; 2], LOUDER);
        }
        assert_eq!(shape.stats().to_string(), "in up to 0.40, out up to 1.00; limited 49.5% of the time, by 6.3 dB at most");
        assert_eq!(shape.stats().to_string(), "in up to 0.00, out up to 0.00; limited 0.0% of the time, by 0.0 dB at most");
    }
}
