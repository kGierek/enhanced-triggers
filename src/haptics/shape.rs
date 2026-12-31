//! Signal path of the haptics from the title's mixer to the controller's sound output, without the Windows code.
//! [`Ring`] passes the frames from the title's mixer thread to the mod's audio thread. [`Feed`] reads them there at the
//! pace of the sound card. [`Shape`] scales them to the range of the actuators, adds the ordinary rumble and limits the
//! sum.

use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*, fence};

/// Sample rate of the title's mixer and of the controller (Hz).
const RATE: f32 = 48_000.0;
/// Frames per block of the title's mixer.
const PUSH: usize = 256;
/// Capacity of the ring (frames): 170 ms.
const RING: usize = 8192;

/// Replaces invalid values by silence: values that are not a number, that are beyond the range of the title's mix, or
/// that are far too small to be felt. The latter would decay to denormal numbers, for which arithmetic is slow.
pub(super) fn clean(x: f32) -> f32 {
    let size = x.abs();
    if (size > 1e-7) & (size < 1e3) { x } else { 0.0 }
}

/// Share of the remaining distance that a value covers per frame to follow its target with a time constant of
/// `seconds`.
const fn pace(seconds: f32) -> f32 {
    1.0 / (RATE * seconds)
}

/// Lock-free ring buffer with the latest frames of the title, for one writer (the title's mixer thread) and one reader
/// (the mod's audio thread). The oldest frames are overwritten; a reader that is too late detects this.
pub(super) struct Ring {
    frames: [[AtomicU32; 2]; RING],
    got: AtomicU64,
}

impl Ring {
    pub(super) const fn new() -> Self {
        Self { frames: [const { [const { AtomicU32::new(0) }; 2] }; RING], got: AtomicU64::new(0) }
    }

    /// Called on the title's mixer thread: appends one block.
    pub(super) fn push(&self, left: &[f32; PUSH], right: &[f32; PUSH]) {
        // The previous block may have been pushed by another thread.
        let got = self.got.load(Acquire);
        // A reader that sees a frame of this block also sees at least the current value of `got`. [`Self::copy`] relies
        // on this.
        fence(Release);
        let to = &self.frames[got as usize % RING..][..PUSH];
        for (to, (left, right)) in to.iter().zip(left.iter().zip(right)) {
            to[0].store(left.to_bits(), Relaxed);
            to[1].store(right.to_bits(), Relaxed);
        }
        self.got.store(got + PUSH as u64, Release);
    }

    /// Total number of frames pushed.
    pub(super) fn got(&self) -> u64 {
        self.got.load(Acquire)
    }

    /// Copies the frames from number `from` on. False if not all of them have been pushed yet, or if some have been
    /// overwritten.
    fn copy(&self, from: u64, to: &mut [[f32; 2]]) -> bool {
        if from + to.len() as u64 > self.got() {
            return false;
        }
        for (i, to) in (from as usize..).zip(to.iter_mut()) {
            *to = [0, 1].map(|side| clean(f32::from_bits(self.frames[i % RING][side].load(Relaxed))));
        }
        fence(Acquire);
        // The next block may be in progress, so the frames that it overwrites count as lost.
        self.got.load(Relaxed) + PUSH as u64 <= from + RING as u64
    }
}

/// Length of a fade in or out (frames): 3 ms.
const FADE: usize = 144;
/// Maximum number of frames read from the ring at once.
const CHUNK: usize = 256;
/// One frame in the unit of `Feed::part`.
const ONE: f64 = 4_294_967_296.0;

// Number of frames that wait in the ring (48 are 1 ms), counted as the rest after a block has been taken.
/// Minimum rest: 0.5 ms, as a reserve for the timing of the reading thread.
const SAFE: f32 = 24.0;
/// Unavoidable drop below the average rest, as the title delivers whole blocks.
const BEAT: f32 = PUSH as f32 / 2.0;
/// Maximum of the target for the average rest, however late the title's blocks are.
const DEEPEST: f32 = 960.0;
/// Excess over the target at which the reading position jumps forward.
const TOO_MANY: f32 = 720.0;
/// Maximum increase of the target due to rare delays.
const GROWS: f32 = 240.0;
/// Without a new block for this long (40 ms), the title counts as paused.
const STILL: usize = 1920;
/// Time after a dip below the average at which the dip is evaluated (80 ms). It counts if the title has made up for it
/// by then.
const OVER: usize = 3840;
/// Memory for the delays of the title: number of intervals, and length of an interval (frames, 10 s). 3 minutes in all.
const DIPS: usize = 18;
const DIP: usize = 10 * 48_000;
/// A delay that occurs this often within this many of the latest intervals (40 s) counts as regular. The target covers
/// it.
const OFTEN: usize = 3;
const LATELY: usize = 4;
/// A rare delay beyond the regular ones is bridged: the frames that are left are stretched, down to this share of the
/// normal speed. A lower tone for 10 ms is not perceptible. Only if a delay is too long to be bridged, and occurs twice
/// within the 3 minutes, the target is raised slightly, so that the next one can be bridged.
const SLOWEST: f32 = 0.4;

/// Maximum deviation of the reading speed from the pace of the sound card, apart from bridging.
const FASTEST: f32 = 0.02;
/// Time constants (s): of the average rest; of the correction of an excess; of the changes of the reading speed; and of
/// the estimate of the difference between the two clocks.
const MEAN: f32 = 0.3;
const EVENS: f32 = 1.0;
const EASES: f32 = 0.3;
const KNOWS: f32 = 5.0;
/// Maximum difference between the two clocks.
const APART: f32 = 0.003;
/// Number of frames for which the difference between the clocks is not estimated: after a start (3 s), while the
/// initial excess is corrected, and after a stretched block (1 s), for the same reason.
const SETTLES: usize = 144_000;
const BRIDGED: usize = 48_000;

/// Inserts `x` into the list of the largest values, which is sorted in descending order.
fn sort_in(largest: &mut [f32; OFTEN], mut x: f32) {
    for l in largest {
        if x > *l {
            std::mem::swap(l, &mut x);
        }
    }
}

/// Gain of a fade-in at its frame `i`.
fn ramp(i: usize) -> f32 {
    let t = (i + 1) as f32 / (FADE + 1) as f32;
    t * t * (3.0 - 2.0 * t)
}

/// Reads the ring, which is filled at the pace of the title, in blocks at the pace of the sound card. The title is
/// sometimes late and makes up for it afterwards, and no two clocks run at exactly the same speed. Therefore a few
/// frames always wait in the ring, just enough for the regular delays. Their number is kept constant by a slightly
/// higher or lower reading speed, which is not perceptible. For a rare, longer delay, the remaining frames are
/// stretched over the block. While the title is paused the output is silent, and it starts again once enough frames are
/// waiting.
pub(super) struct Feed {
    /// None during playback, otherwise the number of silent frames so far.
    silent: Option<usize>,
    /// Reading position: the number of the next frame, and the fraction towards the one after it (in 1/2^32).
    at: u64,
    part: u32,
    /// The last frame of the output; the progress of the fade-in; and the signal that fades out beneath it, with its
    /// progress.
    last: [f32; 2],
    fade: usize,
    tail: [[f32; 2]; FADE],
    gone: usize,
    /// Total number of frames pushed at the last call (MAX: there was none), and the number of frames output since it
    /// last changed.
    seen: u64,
    same: usize,
    /// Average rest in the ring; deviation of the reading speed from the pace of the sound card, now and averaged over
    /// some seconds, which is the difference between the clocks; and number of frames output since the start.
    mean: f32,
    speed: f32,
    drift: f32,
    plays: usize,
    /// Number of frames since a block was last stretched.
    even: usize,
    /// Depth of the last dip below the average; sum of the deviations since then; and number of frames since then.
    dip: f32,
    under: f32,
    since: usize,
    /// The deepest dips of each interval, the latest interval first; age of the current interval (frames); and length
    /// of a block (frames).
    dips: [[f32; OFTEN]; DIPS],
    age: usize,
    block: f32,
    stats: FeedStats,
    calls: u32,
}

/// Statistics of [`Feed`] since the last query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FeedStats {
    /// How often the ring ran empty (this includes each pause of the title); how many blocks were stretched by at least
    /// 5%; and how often the position jumped forward because of an excess.
    pub dry: u32,
    pub slowed: u32,
    pub jumps: u32,
    /// Waiting frames: minimum after a block was taken, average, and maximum before a block was taken. 0: the title
    /// pushed nothing.
    pub least: f32,
    pub mean: f32,
    pub most: f32,
    /// Average deviation of the reading speed from the pace of the sound card. Without disturbances, this is the
    /// difference between the clocks.
    pub speed: f32,
}

impl FeedStats {
    const NEW: Self = Self { dry: 0, slowed: 0, jumps: 0, least: f32::MAX, mean: 0.0, most: 0.0, speed: 0.0 };
}

impl fmt::Display for FeedStats {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.most == 0.0 {
            return write!(f, "nothing came from the game");
        }
        let [least, mean, most] = [self.least, self.mean, self.most].map(|frames| frames * 1000.0 / RATE);
        write!(f, "{least:.1} to {most:.1} ms waiting, {mean:.1} on average; ran dry {}x, slowed {}x, jumped {}x", self.dry, self.slowed, self.jumps)?;
        write!(f, "; speed {:+.3}%", self.speed * 100.0)
    }
}

impl Feed {
    pub(super) const fn new() -> Self {
        Self {
            silent: Some(usize::MAX), at: 0, part: 0, last: [0.0; 2], fade: 0, tail: [[0.0; 2]; FADE], gone: FADE, seen: u64::MAX, same: 0,
            mean: 0.0, speed: 0.0, drift: 0.0, plays: 0, even: BRIDGED, dip: 0.0, under: 0.0, since: 0, dips: [[0.0; OFTEN]; DIPS], age: 0, block: 0.0,
            stats: FeedStats::NEW, calls: 0,
        }
    }

    /// Fills `to` (up to 4800 frames) with the title's next frames, and with silence where there are none.
    pub(super) fn take(&mut self, ring: &Ring, to: &mut [[f32; 2]]) {
        to.fill([0.0; 2]);
        if to.is_empty() {
            return;
        }
        let got = ring.got();
        self.block = to.len() as f32;
        self.look(ring, got, to.len());
        let mut played = 0;
        if self.silent.is_none() {
            self.steer(got, to.len());
            let from = self.at as f64 + f64::from(self.part) / ONE;
            played = self.read(ring, got, to);
            let more = played as f64 * (1.0 + f64::from(self.speed)) - (self.at as f64 + f64::from(self.part) / ONE - from);
            self.even = self.even.saturating_add(to.len());
            if more > 1.0 {
                // `more` frames fewer than usual were taken. They remain in the ring once the title has made up for its
                // delay. If blocks are stretched in quick succession, the title does not make up for it but is too
                // slow.
                if self.even > BRIDGED {
                    self.mean += more as f32;
                }
                self.even = 0;
                self.stats.slowed += u32::from(more > to.len() as f64 / 20.0);
            }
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

    /// Number of the next frame to be read, where the last block ends.
    pub(super) fn at(&self) -> u64 {
        self.at
    }

    /// To be called after a pause in playback: discards what the ring has received meanwhile, and fades in again.
    pub(super) fn skips(&mut self) {
        (self.silent, self.seen, self.last, self.gone) = (Some(usize::MAX), u64::MAX, [0.0; 2], FADE);
    }

    /// Returns the statistics since the last call, and resets them.
    pub(super) fn stats(&mut self) -> FeedStats {
        let calls = std::mem::take(&mut self.calls).max(1) as f32;
        let s = std::mem::replace(&mut self.stats, FeedStats::NEW);
        FeedStats { least: s.least.min(s.most), mean: s.mean / calls, speed: s.speed / calls, ..s }
    }

    /// Number of missing frames that can be bridged in this block.
    fn bridge(&self) -> f32 {
        self.block * (1.0 - SLOWEST)
    }

    /// Target for the average rest: enough for the regular delays of the title, and for the part of the rare ones that
    /// cannot be bridged.
    fn target(&self) -> f32 {
        let deepest = |of: &[[f32; OFTEN]]| {
            let mut largest = [0.0; OFTEN];
            of.as_flattened().iter().for_each(|&dip| sort_in(&mut largest, dip));
            largest
        };
        let (often, rarely) = (deepest(&self.dips[..LATELY])[OFTEN - 1], deepest(&self.dips)[1]);
        (often.max((rarely - self.bridge()).min(BEAT + GROWS)).max(BEAT) + SAFE).min(DEEPEST)
    }

    /// Rest in the ring after the next `n` frames.
    fn left(&self, got: u64, n: usize) -> f32 {
        (got - self.at) as f32 - n as f32 * (1.0 + self.speed)
    }

    /// Decides whether the next `n` frames are output, and from which position: after a silence, or with an excess in
    /// the ring.
    fn look(&mut self, ring: &Ring, got: u64, n: usize) {
        let first = self.seen == u64::MAX;
        self.same = if got == self.seen { self.same + n } else { 0 };
        self.seen = got;
        if first || self.silent.is_some() && self.same > STILL {
            // Frames from before a pause are discarded.
            self.at = got;
        }
        let (left, target) = (self.left(got, n), self.target());
        // At a start, the latest block is assumed to have just arrived. This leaves enough frames in any case.
        let (enough, most) = (target + PUSH as f32 / 2.0, target + TOO_MANY);
        if let Some(silent) = self.silent {
            // Rest in the ring if the title had made up for its whole delay.
            let whole = self.mean + silent as f32;
            if silent <= STILL && left >= SAFE.max(whole - (target - SAFE)) && left <= most {
                // The title has made up for a delay that was longer than the reserve. Nothing is skipped, so the
                // reserve is large enough from now on.
                (self.silent, self.mean, self.fade) = (None, whole, 0);
            } else if left >= enough {
                self.start(got, n, target);
            } else {
                self.silent = Some(silent.saturating_add(n));
            }
        } else if left > most && (self.fade.min(self.gone) == FADE || got + PUSH as u64 - self.at > RING as u64) {
            // Only one fade at a time, unless the next frames would be overwritten in the meantime.
            self.let_go(ring, got);
            self.start(got, n, target);
            self.stats.jumps += 1;
        }
    }

    /// Starts the output of the next `n` frames at the position at which the average rest is `mean`.
    fn start(&mut self, got: u64, n: usize, mean: f32) {
        (self.at, self.part) = (got.saturating_sub(n as u64 + mean as u64 + PUSH as u64 / 2), 0);
        (self.silent, self.mean, self.fade, self.dip, self.plays) = (None, mean, 0, 0.0, 0);
    }

    /// Determines the reading speed for the next `n` frames.
    fn steer(&mut self, got: u64, n: usize) {
        let (left, frames) = (self.left(got, n), n as f32);
        self.mean += (left - self.mean) * (frames * pace(MEAN)).min(0.125);
        let under = self.mean - left;
        if under > self.dip {
            (self.dip, self.under, self.since) = (under, 0.0, 0);
        } else {
            self.under += under * frames;
            self.since += n;
            if self.since >= OVER {
                // If the rest stays below the average, the title was not late: these frames will not arrive.
                if self.under / (self.since as f32) < self.dip / 2.0 {
                    sort_in(&mut self.dips[0], self.dip);
                }
                self.dip = 0.0;
            }
        }
        self.age += n;
        if self.age >= DIP {
            self.age = 0;
            self.dips.rotate_right(1);
            self.dips[0] = [0.0; OFTEN];
        }
        let speed = (self.drift + (self.mean - self.target()) * pace(EVENS)).clamp(-FASTEST, FASTEST);
        self.speed += (speed - self.speed) * (frames * pace(EASES)).min(1.0);
        self.plays += n;
        if self.plays > SETTLES && (self.even >= BRIDGED || self.mean < self.target()) {
            self.drift = (self.drift + (speed - self.drift) * (frames * pace(KNOWS)).min(1.0)).clamp(-APART, APART);
        }
        let (s, left) = (&mut self.stats, left.max(0.0));
        (s.least, s.mean, s.most, s.speed) = (s.least.min(left), s.mean + left + frames / 2.0, s.most.max(left + frames), s.speed + self.speed);
        self.calls += 1;
    }

    /// Reads the next frames from the ring and returns their number. If too few are left, they are stretched.
    fn read(&mut self, ring: &Ring, got: u64, to: &mut [[f32; 2]]) -> usize {
        // Each frame is interpolated between two frames of the ring, both of which have to be there.
        let end = ((got - self.at).saturating_sub(1) << 32).saturating_sub(self.part.into());
        let step = (((1.0 + f64::from(self.speed)) * ONE) as u64).min((end / to.len() as u64).max((f64::from(SLOWEST) * ONE) as u64));
        let there = (end + step - 1) / step;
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
                let t = at as u32 as f32 / ONE as f32;
                *to = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            (self.at, self.part) = (self.at + (next >> 32), next as u32);
            done += to.len();
        }
        done
    }

    /// Prepares the fade-out beneath the next signal: the frames that would have come next, or the last frame if there
    /// are none.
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

/// Levels of the two parts of the signal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Set {
    /// Gain of the title's haptics: 10.0 is +20 dB.
    pub gain: f32,
    /// Level of the ordinary rumble: 1.0 is that of the controller's own rumble.
    pub rumble: f32,
}

// Model of the controller's own rumble (measured): each motor is one steady tone in its own grip, a low one for the
// heavy motor (left) and a higher one for the light motor (right). Its level varies, its frequency does not.
/// Frequencies of the two tones (Hz).
const TONES: [f32; 2] = [60.0, 120.0];
/// Level of each tone at the lowest strength that the controller plays; it is already clearly perceptible.
const FAINTEST: [f32; 2] = [0.15, 0.10];
/// Increase of the level up to full strength. The total of 0.6 leaves room for the haptics.
const STRONGER: [f32; 2] = [0.45, 0.50];
/// Up to the first of these strengths a motor would not turn, and there is no tone: the title requests 1 to 4 of 255
/// nearly all the time. The tone fades in up to the second one, without a step.
const COMES_IN: [f32; 2] = [0.02, 0.06];
/// Time constant with which a tone follows the requested strength (s).
const FOLLOWS: f32 = 0.010;
/// At this level of the haptics or above, the rumble is reduced to `DUCKED` of its strength, as both convey the same
/// event.
const LOUD: f32 = 0.5;
const DUCKED: f32 = 0.2;
/// Time constants of the reduction and of the recovery (s).
const DUCKS: f32 = 0.003;
const RETURNS: f32 = 0.150;

/// Level of the tone of the motor `m` for the strength that the title requests.
fn tone(m: usize, asked: f32) -> f32 {
    let asked = if asked > 0.0 { asked.min(1.0) } else { 0.0 };
    let [from, full] = COMES_IN;
    (FAINTEST[m] + STRONGER[m] * asked) * ((asked - from) / (full - from)).clamp(0.0, 1.0)
}

/// Cutoff frequency of the haptics (Hz). Higher frequencies are not felt and hardly reproduced by the actuators, but
/// they are audible, and the noise of a gunshot would take up the range that its wave needs.
const FELT: f32 = 800.0;
/// How a signal beyond the range of the actuators is handled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Fits {
    /// Attenuated to `CUT`, and the peaks above 1 are clipped: strong, but it buzzes.
    Cut,
    /// Attenuated until the peaks fit, for half a wave.
    Whole,
    /// Attenuated until the peaks fit, with an immediate release, and equally in both hands. Only the peaks themselves
    /// are reduced, and they stay round: as strong as with `Cut`, but without a buzz. The signal after a peak keeps its
    /// level, so that impacts differ in their decay.
    Quick,
}

/// A signal above this level is attenuated to it (to 1 if nothing is to be clipped). Whatever then exceeds 1, by up to
/// 6 dB, is clipped. A gunshot is a high peak on a wave of 20 ms: if it were attenuated until the whole peak fits,
/// almost nothing of the wave would be left.
const CUT: f32 = 2.0;
/// Frames per step of the limiter: 0.33 ms.
const STEP: usize = 16;
/// Look-ahead (steps). It delays the signal by 80 frames, 1.7 ms.
const AHEAD: usize = 5;
/// Steps for which the attenuation is held after a peak: half a wave of 60 Hz (8.3 ms), so that the gain does not
/// follow the wave of a low tone.
const HOLD: usize = 25;
/// Release per step: 600 dB/s. 15 dB are recovered in 25 ms.
const LETS_GO: f32 = 0.977_237; // 10^(-600 / 20 * STEP / RATE)
/// The same for [`Fits::Quick`]: a hold of 1 ms and a release of 1500 dB/s. 12 dB are recovered in 10 ms.
const HOLD_QUICK: usize = 3;
const LETS_GO_QUICK: f32 = 0.944_061; // 10^(-1500 / 20 * STEP / RATE)

/// Coefficients of a second-order low-pass filter (Butterworth) with the cutoff frequency `hz`.
pub(super) const fn low_pass(hz: f32) -> [f32; 3] {
    let x = std::f32::consts::PI * hz / RATE;
    // The tangent, accurate to 1e-6 for a value this small.
    let k = x + x * x * x / 3.0;
    let all = 1.0 + std::f32::consts::SQRT_2 * k + k * k;
    [k * k / all, 2.0 * (k * k - 1.0) / all, (1.0 - std::f32::consts::SQRT_2 * k + k * k) / all]
}

/// Sine of a phase in turns (0 to 1), accurate to 0.001.
fn sine(turn: f32) -> f32 {
    let x = turn - 0.5;
    let y = 16.0 * x * (x.abs() - 0.5);
    y + 0.225 * (y * y.abs() - y)
}

/// Magnitude of a number as an integer that is larger for a larger number. The maximum of integers is found much
/// faster.
fn size(x: f32) -> i32 {
    x.abs().to_bits() as i32
}

fn sized(size: i32) -> f32 {
    f32::from_bits(size as u32)
}

/// Amplifies the haptics, adds the ordinary rumble, and limits the sum to the range of the actuators.
pub(super) struct Shape {
    /// Settings at the end of the last block.
    set: Set,
    /// State of the low-pass filter.
    low: [[f32; 2]; 2],
    /// Levels of the two tones of the rumble, and their phases (turns).
    tones: [f32; 2],
    turns: [f32; 2],
    /// Smoothed level of the haptics (1: `LOUD` or above).
    heard: f32,
    limiter: Limiter,
    input: i32,
}

/// Statistics of [`Shape`] since the last query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShapeStats {
    /// Peak level of the title's haptics at the input, and of the output.
    pub input: f32,
    pub output: f32,
    /// Share of the time in which the limiter attenuated the signal (0 to 1), and its maximum attenuation (dB).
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

    /// Processes one block. `block`: at the input the title's haptics, at the output the signal of the actuators,
    /// within -1 to 1 and delayed by 1.7 ms, so that the end needs one more block. `motors`: strength that the title
    /// requests for the heavy motor (left) and for the light one, 0 to 1. A new `set` is reached at the end of the
    /// block.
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
        // In silence the state of the filter becomes exactly zero, not a denormal number.
        (self.input, self.low) = (loudest, low.map(|l| l.map(clean)));
        if rumbles {
            self.rumble(block, tones, from.rumble, set.rumble);
        } else {
            self.heard = 0.0;
        }
        self.limiter.step(block);
    }

    /// Sets how a signal that is too loud is handled, from the next block on.
    pub(super) fn fits(&mut self, how: Fits) {
        self.limiter.fits = how;
    }

    /// Returns the statistics since the last call, and resets them.
    pub(super) fn stats(&mut self) -> ShapeStats {
        let l = &mut self.limiter;
        let limited = l.limited as f32 / l.passed.max(1) as f32;
        let told = ShapeStats { input: sized(self.input), output: sized(l.output), limited, depth: 20.0 * (1.0 / l.least).log10() };
        (self.input, l.output, l.passed, l.limited, l.least) = (0, 0, 0, 0, 1.0);
        told
    }

    /// Adds the rumble. The levels of its tones approach `tones`, and its strength changes from `from` to `to` over the
    /// block.
    fn rumble(&mut self, block: &mut [[f32; 2]], tones: [f32; 2], from: f32, to: f32) {
        let grows = (to - from) / block.len() as f32;
        let (mut heard, mut now, mut turns) = (self.heard, self.tones, self.turns);
        for (i, frame) in (1i32..).zip(block.iter_mut()) {
            let loud = (frame[0].abs().max(frame[1].abs()) / LOUD).min(1.0);
            let follows = if loud > heard { pace(DUCKS) } else { pace(RETURNS) };
            // The small constant prevents denormal numbers.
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

/// Limits each side to the range from -1 to 1. A signal above `CUT` (or above 1, see [`Fits`]) is attenuated to it:
/// smoothly, before the peak is output, then held for half a wave and released. What still exceeds 1 is clipped. A
/// signal within the range is not changed.
struct Limiter {
    fits: Fits,
    /// Delay line, and the position in it.
    line: [[f32; 2]; AHEAD * STEP],
    at: usize,
    /// Peak of the current step; factor by which each of the last steps was too loud (at least 1); and the factor that
    /// is applied.
    peak: [i32; 2],
    peaks: [[f32; 2]; AHEAD + HOLD],
    level: [f32; 2],
    /// Gains of the last steps, and their mean at the end of the last step and at the end of the next one.
    gains: [[f32; 2]; AHEAD - 1],
    from: [f32; 2],
    to: [f32; 2],
    turn: usize,
    /// Number of consecutive silent steps.
    calm: usize,
    /// Statistics: number of frames, number of attenuated frames, peak of the output, and lowest gain.
    passed: usize,
    limited: usize,
    output: i32,
    least: f32,
}

impl Limiter {
    const NEW: Self = Self {
        fits: Fits::Cut, line: [[0.0; 2]; AHEAD * STEP], at: 0, peak: [0; 2], peaks: [[1.0; 2]; AHEAD + HOLD], level: [1.0; 2],
        gains: [[1.0; 2]; AHEAD - 1], from: [1.0; 2], to: [1.0; 2], turn: 0, calm: 0, passed: 0, limited: 0, output: 0, least: 1.0,
    };

    /// Whether the delay line is empty and nothing is attenuated, so that silence at the input gives silence at the
    /// output.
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

    /// Called after each step of the input: determines the gain at the end of the next step of the output. It is the
    /// mean of the gains of the last steps, each of which is low enough for all peaks near it. The gain is therefore
    /// smooth and never too high.
    fn turn(&mut self) {
        const ALL: usize = AHEAD + HOLD;
        let (cut, goes, steps) = match self.fits {
            Fits::Cut => (CUT, LETS_GO, ALL),
            Fits::Whole => (1.0, LETS_GO, ALL),
            Fits::Quick => (1.0, LETS_GO_QUICK, AHEAD + HOLD_QUICK),
        };
        let mut peak = std::mem::take(&mut self.peak);
        self.calm = if peak == [0; 2] { self.calm + 1 } else { 0 };
        if self.fits == Fits::Quick {
            // Both sides are attenuated equally. Otherwise a loud signal on the left with half of it on the right would
            // move to the middle.
            peak = [peak[0].max(peak[1]); 2];
        }
        self.peaks[self.turn % ALL] = peak.map(|p| (sized(p) / cut).max(1.0));
        let mut level = self.level.map(|l| l * goes);
        for back in 0..steps {
            let peak = self.peaks[(self.turn + ALL - back) % ALL];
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

    /// Reproducible random numbers from 0 to 1.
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

    /// Largest difference between two successive frames, on either side.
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

    /// One thread writes without a pause while another one copies the oldest frames: each copy is either correct or
    /// reported as incomplete.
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

    /// Times at which the title pushes its blocks (s). Each is due by the title's clock, which runs faster than that of
    /// the sound card by `drift`, and is delayed by `late`.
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
        /// Statistics of the first seconds, during which the target adapts, and of the time after them.
        first: FeedStats,
        rest: FeedStats,
    }

    /// Plays the blocks of the title, which contain `make(frame)`, in blocks of `n` frames.
    fn play(times: &[f64], n: usize, learns: f64, make: impl Fn(usize) -> f32) -> Played {
        let (ring, mut feed) = (Box::new(Ring::new()), Feed::new());
        let (mut out, mut next, mut first) = (Vec::new(), 0, None);
        // Ends early enough that the ring does not run empty.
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

    /// With typical delays, the ring does not run empty after the first seconds, and frames do not wait longer than
    /// necessary.
    #[test]
    fn a_late_game_is_waited_for() {
        let mut dice = Dice(0x1234_5678_9ABC_DEF1);
        let mut woke = 0.0;
        // A loop with a sleep: late by up to 1 ms, in 1% of the cases by up to 10 ms.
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

    /// The title pauses for 1.5 s (loading). Then it either continues where it stopped, or first makes up for
    /// everything at once.
    #[test]
    fn a_stop_is_silence_and_nothing_old_comes_after_it() {
        for makes_up in [false, true] {
            let times = pushes(5.0, 0.0, |_, due| if due > 2.0 && (!makes_up || due < 3.5) { if makes_up { 3.5 - due } else { 1.5 } } else { 0.0 });
            // Each frame contains its own number.
            let p = play(&times, 480, 0.0, |frame| (frame + 1) as f32 / 1024.0);
            let number = |at: usize| p.out[at][0] * 1024.0;
            let stop = (2.03 * 48_000.0) as usize;
            assert!(number(2 * 48_000) > 94_000.0);
            assert!(p.out[stop..(3.49 * 48_000.0) as usize].iter().all(|f| *f == [0.0; 2]), "silence");
            let starts = stop + p.out[stop..].iter().position(|f| f[0] != 0.0).unwrap();
            assert!(starts < (3.54 * 48_000.0) as usize, "it is back soon: {starts}");
            // After the fade-in, the position is the current one of the title, not that before the pause.
            let (now, is) = (number(starts + 500), if makes_up { 3.5 } else { 2.0 } * 48_000.0);
            assert!(now > is - 1000.0 && now < is + 2000.0, "{now} for {is}");
            assert_eq!(p.rest.dry, 1, "{}", p.rest);
        }
    }

    /// The excess at a start is not a difference between the clocks: after several pauses in succession, the rest in
    /// the ring is that of the target, not less.
    #[test]
    fn stops_do_not_make_it_misjudge_the_clocks() {
        for late in [0.0, 0.002, 0.004] {
            let p = play(&pushes(16.0, 0.0, |_, due| late + (due / 1.5).floor().min(7.0) * 0.3), 480, 13.5, |_| 0.5);
            assert!(p.rest.dry == 0 && (p.feed.mean - p.feed.target()).abs() < 40.0, "{} for {}; {}", p.feed.mean, p.feed.target(), p.rest);
        }
    }

    #[test]
    fn what_piled_up_is_jumped_over() {
        // In the middle of the playback the title pushes 64 ms at once, which exceeds the permitted excess, or more
        // than the ring holds.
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

    /// Rare delays do not raise the target but are bridged. There is no silence, and the change of the tone is not
    /// perceptible.
    #[test]
    fn what_is_late_only_now_and_then_is_bridged() {
        // One block in 20 s is 5 ms late, in the first seconds and after them.
        let p = play(&pushes(300.0, 0.0001, |i, _| if i % 3757 == 1900 { 0.005 } else { 0.0 }), 480, 10.0, |frame| 0.5 * wave(100.0, frame));
        assert_eq!((p.first.dry, p.rest.dry, p.rest.jumps), (0, 0, 0), "{}; {}", p.first, p.rest);
        assert!((5..=20).contains(&p.rest.slowed) && p.rest.mean / 48.0 < 9.0, "{}", p.rest);
        // Intervals between the upward zero crossings: 100 Hz with an occasional longer wave, but never as long as two
        // waves.
        let up: Vec<usize> = (48_000..p.out.len()).filter(|&i| p.out[i - 1][0] < 0.0 && p.out[i][0] >= 0.0).collect();
        let long = up.windows(2).filter(|w| w[1] - w[0] > 500).count();
        assert!(up.windows(2).all(|w| (460..=830).contains(&(w[1] - w[0]))) && long <= 30, "{long}");
        // A single delay that is too long to be bridged causes one gap, and the target is not raised for it.
        let p = play(&pushes(100.0, 0.0, |i, _| if i == 9000 { 0.015 } else { 0.0 }), 480, 40.0, |_| 0.5);
        assert!(p.rest.dry == 1 && p.rest.mean / 48.0 < 9.5, "{}", p.rest);
        // With two such delays per minute, the target is raised after the second one, just enough to bridge the others.
        let p = play(&pushes(300.0, 0.0, |i, _| if i % 5625 == 2000 { 0.010 } else { 0.0 }), 480, 90.0, |_| 0.5);
        assert!(p.first.dry <= 2 && p.rest.dry == 0 && p.rest.mean / 48.0 < 13.0, "{}; {}", p.first, p.rest);
    }

    /// The title is too slow for two seconds and delivers 10% too little: the signal is stretched without a gap. Just
    /// after that slightly more frames wait than necessary, a few seconds later as many as before.
    #[test]
    fn a_game_that_is_too_slow_for_a_while_is_heard_on() {
        let slow = |due: f64| ((due - 10.0).clamp(0.0, 2.0)) * 0.1;
        let p = play(&pushes(20.0, 0.0, |_, due| slow(due)), 480, 9.0, |_| 0.5);
        assert_eq!((p.first.dry, p.rest.dry, p.rest.jumps), (0, 0, 0), "{}", p.rest);
        assert!(p.out[9 * 48_000..19 * 48_000].iter().all(|f| (f[0] - 0.5).abs() < 1e-6));
        assert!((p.feed.mean - p.feed.target()).abs() < 48.0, "{} for {}", p.feed.mean, p.feed.target());
        let p = play(&pushes(14.0, 0.0, |_, due| slow(due)), 480, 13.0, |_| 0.5);
        assert!(p.rest.slowed == 0 && p.rest.mean / 48.0 < 14.0, "a second later: {}", p.rest);
    }

    /// An empty ring, pauses, starts and jumps, with a strong tone all the time.
    #[test]
    fn nothing_ever_clicks() {
        let mut dice = Dice(5);
        let mut times = pushes(20.0, 0.001, |_, due| dice.roll() * 0.009 + if due % 2.0 < 0.1 { 0.06 } else { 0.0 } + if due > 11.0 { 0.7 } else { 0.0 });
        let at = times.partition_point(|t| *t < 5.0);
        times.splice(at..at, std::iter::repeat_n(times[at], 9));
        for n in [32, 480, 1000] {
            let p = play(&times, n, 0.0, |frame| 0.8 * wave(160.0, frame));
            assert!(p.rest.dry > 5 && p.rest.jumps > 0, "{n}: {}", p.rest);
            // The largest difference within the tone itself is 0.017; a fade adds 0.0083 at most.
            assert!(steepest(&p.out) < 0.034, "{n}: {}", steepest(&p.out));
            assert!(loudest(&p.out) > 0.79 && loudest(&p.out) < 1.2);
        }
    }

    const LOUDER: Set = Set { gain: 10.0, rumble: 1.0 };
    /// Delay from the input to the output (frames).
    const DELAY: usize = AHEAD * STEP;

    /// Output of a [`Shape`] that has already reached its settings.
    fn shaped(of: &[[f32; 2]], n: usize, motors: [f32; 2], set: Set) -> Vec<[f32; 2]> {
        fitted(Fits::Cut, of, n, motors, set)
    }

    fn fitted(fits: Fits, of: &[[f32; 2]], n: usize, motors: [f32; 2], set: Set) -> Vec<[f32; 2]> {
        let mut shape = Shape::new();
        shape.fits(fits);
        shape.step(&mut [[0.0; 2]; 480], [0.0; 2], set);
        let mut out = of.to_vec();
        out.resize(of.len() + DELAY, [0.0; 2]);
        out.chunks_mut(n).for_each(|block| shape.step(block, motors, set));
        out.split_off(DELAY)
    }

    /// A tone after the low-pass filter, with its attenuation and its phase shift.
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
            // Below 1 the result is exactly proportional to the input.
            let twice = shaped(&quiet.iter().map(|f| f.map(|x| x / 2.0)).collect::<Vec<_>>(), 480, [0.0; 2], LOUDER);
            assert!(out.iter().zip(&twice).skip(960).all(|(a, b)| *a == b.map(|x| x * 2.0)));
        }
        // A frequency that is only audible is removed.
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
            for fits in [Fits::Cut, Fits::Whole, Fits::Quick] {
                let out = fitted(fits, &of, 480, [1.0; 2], LOUDER);
                assert!(loudest(&out) <= 1.0 && loudest(&out) > 0.95, "{fits:?}: {}", loudest(&out));
            }
        }
    }

    /// Share of the signal that does not belong to a tone of `hz`.
    fn harmonics(of: &[[f32; 2]], hz: f64) -> f32 {
        let [sin, cos] = [0.0, 0.25].map(|turn| (0..of.len()).map(|i| of[i][0] * wave(hz, i + (turn * 48_000.0 / hz) as usize)).sum::<f32>() * 2.0 / of.len() as f32);
        let all = of.iter().map(|f| f[0] * f[0]).sum::<f32>() / of.len() as f32;
        (1.0 - (sin * sin + cos * cos) / 2.0 / all).max(0.0).sqrt()
    }

    /// A signal that is four times too loud, as in a crash: clipped it is a buzz, but with `Quick` it is still the
    /// tone.
    #[test]
    fn the_quick_one_does_not_buzz() {
        for (hz, most) in [(60.0, 0.09), (100.0, 0.05), (160.0, 0.03), (300.0, 0.02)] {
            let tone: Vec<[f32; 2]> = (0..48_000).map(|i| [0.4 * wave(hz, i); 2]).collect();
            let [cut, quick] = [Fits::Cut, Fits::Quick].map(|fits| harmonics(&fitted(fits, &tone, 480, [0.0; 2], LOUDER)[24_000..], hz));
            println!("{hz} Hz: {:.1}% cut off, {:.1}% quick", cut * 100.0, quick * 100.0);
            assert!(cut > 0.15 && quick < most, "{hz} Hz: {cut} {quick}");
        }
    }

    /// The first peak of an impact is four times too high for 3 ms, but its body fits. With `Quick` the body keeps its
    /// level, and so does whatever follows. With a hold of half a wave, about 60% of the body is lost.
    #[test]
    fn only_the_top_of_a_blow_gives_way() {
        let blow = |tall: f32| -> Vec<[f32; 2]> {
            (0..9600).map(|i| {
                let t = i as f32 / 48_000.0;
                let top = if t < 0.003 { 0.1 * tall * (std::f32::consts::PI * t / 0.003).sin() } else { 0.0 };
                [top + if t < 0.003 { 0.0 } else { 0.08 * wave(100.0, i - 144) * (-(t - 0.003) / 0.02).exp() }; 2]
            }).collect()
        };
        let body = |fits: Fits, tall: f32| rms(&fitted(fits, &blow(tall), 480, [0.0; 2], LOUDER)[384..1440], 0);
        let is = body(Fits::Quick, 0.5);
        println!("its body beside what it is: quick {:.2}, whole {:.2}", body(Fits::Quick, 4.0) / is, body(Fits::Whole, 4.0) / is);
        assert!(body(Fits::Quick, 4.0) > 0.93 * is && body(Fits::Whole, 4.0) < 0.80 * is);
        // If nothing is too loud, the three modes give exactly the same result.
        let [cut, whole, quick] = [Fits::Cut, Fits::Whole, Fits::Quick].map(|fits| fitted(fits, &blow(0.9), 480, [0.0; 2], LOUDER));
        assert!(cut == whole && whole == quick);
    }

    /// A signal that is four times too loud on the left and twice on the right keeps its position.
    #[test]
    fn a_loud_one_stays_on_its_side() {
        let of: Vec<[f32; 2]> = (0..9600).map(|i| [0.4 * wave(90.0, i), 0.2 * wave(90.0, i)]).collect();
        let sides = |fits: Fits| { let out = fitted(fits, &of, 480, [0.0; 2], LOUDER); rms(&out[2400..], 0) / rms(&out[2400..], 1) };
        assert!((sides(Fits::Quick) - 2.0).abs() < 0.01 && sides(Fits::Whole) < 1.1, "{} {}", sides(Fits::Quick), sides(Fits::Whole));
    }

    /// Always 6 dB of the peaks are clipped, however loud the tone is. The rest is attenuated, with a gain that does
    /// not follow the wave.
    #[test]
    fn a_loud_tone_is_the_same_wave_however_loud() {
        for hz in [60.0, 160.0] {
            let tone: Vec<[f32; 2]> = (0..24_000).map(|i| [0.5 * wave(hz, i), 2.0 * wave(hz, i)]).collect();
            let out = &shaped(&tone, 480, [0.0; 2], LOUDER)[4800..];
            let is: Vec<[f32; 2]> = (4800..24_000).map(|i| [(CUT * low(hz, i) * (1.0 + (hz / 800.0).powi(4)).sqrt() as f32).clamp(-1.0, 1.0); 2]).collect();
            assert!(farthest(out, &is) < 0.01, "{hz} Hz: {} off", farthest(out, &is));
        }
    }

    /// A gunshot: a decaying wave of 120 Hz with an amplitude of 0.9, under a burst of noise. Most of the level that
    /// clipping would give is kept, as the signal is not attenuated until its peak fits.
    #[test]
    fn a_shot_keeps_its_wave() {
        let mut dice = Dice(8);
        let shot: Vec<[f32; 2]> = (0..4800).map(|i| { let t = i as f32 / 48_000.0; let x = 0.9 * wave(120.0, i) * (-t / 0.012).exp() + (dice.roll() as f32 - 0.5) * (-t / 0.003).exp(); [x; 2] }).collect();
        let out = shaped(&shot, 480, [0.0; 2], LOUDER);
        assert!(rms(&out[..960], 0) > 0.65, "{}", rms(&out[..960], 0));
    }

    #[test]
    fn a_bang_does_not_swallow_the_quiet_after_it() {
        // An impact of 20 ms at 2.0 on the left (26 dB too loud after the gain), within a quiet tone on both sides.
        let both: Vec<[f32; 2]> = (0..24_000).map(|i| { let quiet = 0.02 * wave(160.0, i); [quiet + if (9600..10_560).contains(&i) { 2.0 * wave(50.0, i - 9600) } else { 0.0 }, quiet] }).collect();
        let out = shaped(&both, 480, [0.0; 2], LOUDER);
        assert!(loudest(&out[9600..10_560]) > 0.99, "the hit is there in full");
        assert!(rms(&out[9000..9300], 0) > 0.14, "not down before it");
        let ms = |from: usize, side: usize| rms(&out[10_560 + from * 48..][..300], side) / (0.2 * 0.5f32.sqrt());
        assert!(ms(5, 0) < 0.3 && ms(40, 0) > 0.9 && ms(50, 0) > 0.99, "{} {} {}", ms(5, 0), ms(40, 0), ms(50, 0));
        assert!(ms(0, 1) > 0.99, "and the other side is not affected");
    }

    /// 60 Hz in the left grip and 120 Hz in the right one, at the level that belongs to the strength. No tone for a
    /// strength at which a motor would not turn.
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
        // The haptics are on the left only, for half a second, while the right motor is on.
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
        // The end of the playback: a fade-out over four blocks, and one more block for the delay line.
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
        // The same on the way through [`Feed`].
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
        for fits in [Fits::Cut, Fits::Quick] {
            let whole = fitted(fits, &of, 480, [0.7, 0.3], LOUDER);
            for n in [1, 32, 333, 4800] {
                let off = farthest(&fitted(fits, &of, n, [0.7, 0.3], LOUDER), &whole);
                assert!(off < 1e-4, "{fits:?} {n}: {off}");
            }
        }
    }

    #[test]
    fn the_log_is_told_in_a_line() {
        let stats = FeedStats { dry: 2, slowed: 3, jumps: 1, least: 48.0, mean: 403.0, most: 754.0, speed: -0.00012 };
        assert_eq!(stats.to_string(), "1.0 to 15.7 ms waiting, 8.4 on average; ran dry 2x, slowed 3x, jumped 1x; speed -0.012%");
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
