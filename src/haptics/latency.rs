//! Output latency of the haptics: the time from handing a frame to the audio output until the controller's body
//! responds. Every effect that has to coincide with a picture, a sound, a trigger or the light bar reads it here
//! ([`output_ms`]).
//!
//! In shared mode it is 72 ms after a stream starts and changes with every stall of the PC (43 to 82 ms measured); in
//! exclusive mode about 22 ms. `IAudioClock` does not report these values. The controller's accelerometer does: once a
//! second the output signal is correlated with the measured motion, and the lag of the best match is the latency.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::rain::RATE;

/// Ring buffers with one sample per millisecond, 4 s long: time in microseconds (from bit 24 on) and value (16 bits).
/// The output signal (mean of both sides), and the acceleration along the controller's z axis.
const RING: usize = 4096;
static SAMPLES: [[AtomicU64; RING]; 2] = [const { [const { AtomicU64::new(0) }; RING] }; 2];
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
const OUTPUT: usize = 0;
pub(super) const MOTION: usize = 1;

/// Current latency (ms, `f32` bits; the initial value applies before any stream has started), whether it was measured,
/// and a counter that changes with every new stream.
static LATENCY: AtomicU32 = AtomicU32::new(60f32.to_bits());
static MEASURED: AtomicU32 = AtomicU32::new(0);
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// Shared mode, directly after a stream starts (71.5 to 72.1 ms in five sessions).
pub(super) const SHARED_MS: f32 = 72.0;
/// Exclusive mode, without the block length: 33.5 ms with blocks of 5 ms for a stream that directly follows another one, as `runs_up` in
/// haptics.rs provides it. Without that it is 53.5 ms (measured).
pub(super) const EXCLUSIVE_MS: f32 = 28.5;

/// Latency from handing a frame to the output until the controller's body responds (ms).
pub(crate) fn output_ms() -> f32 {
    f32::from_bits(LATENCY.load(Relaxed))
}

/// Whether the current value was measured; otherwise it is the typical value of the output mode.
pub(super) fn is_measured() -> bool {
    MEASURED.load(Relaxed) != 0
}

/// A new stream has been opened: start from its typical latency.
pub(super) fn reset(ms: f32) {
    LATENCY.store(ms.to_bits(), Relaxed);
    MEASURED.store(0, Relaxed);
    GENERATION.fetch_add(1, AcqRel);
}

/// Changes with every new stream; measurements of an earlier one are invalid.
pub(super) fn generation() -> u32 {
    GENERATION.load(Acquire)
}

pub(super) fn set_measured(ms: f32) {
    LATENCY.store(ms.to_bits(), Relaxed);
    MEASURED.store(1, Relaxed);
}

pub(super) fn record(channel: usize, now: u64, value: i16) {
    let n = COUNTS[channel].load(Relaxed);
    SAMPLES[channel][n as usize % RING].store(now << 24 | u64::from(value as u16), Relaxed);
    COUNTS[channel].store(n + 1, Release);
}

/// Time base of the motion samples. Some launchers read the reports up to 14 ms late, then several at once (about once
/// a second), so the time of reading is not the time of the sample. Each report contains the sensor's own timestamp in
/// 1/3 µs. Its offset to the mod's clock is the smallest delay observed so far, which is constant within 0.1 ms.
struct SensorClock {
    timestamp: u32,
    /// Sum of the timestamp's steps since the last reset, and the offset (microseconds).
    elapsed: u64,
    offset: f64,
}

impl SensorClock {
    /// Upper limit for the drift between both clocks (measured: 30 ppm).
    const DRIFT: f64 = 200e-6;
    /// A longer step (1 s) is not a missing report, but another controller or a restart of the sensor.
    const MAX_STEP: u32 = 3_000_000;

    /// Time of the sample (microseconds) with this `timestamp`, in a report that is read at `now`.
    fn time(&mut self, timestamp: u32, now: u64) -> u64 {
        let step = timestamp.wrapping_sub(std::mem::replace(&mut self.timestamp, timestamp));
        // The reports do not contain a timestamp, or this one is read twice.
        if step == 0 {
            return now;
        }
        if step > Self::MAX_STEP {
            (self.elapsed, self.offset) = (0, now as f64);
            return now;
        }
        self.elapsed += u64::from(step);
        let at = self.elapsed as f64 / 3.0;
        self.offset = (self.offset + f64::from(step) / 3.0 * Self::DRIFT).min(now as f64 - at);
        (self.offset + at).max(0.0) as u64
    }
}

/// Called for each complete input report, on the thread that reads it. `at`: offset of the buttons.
pub(crate) fn on_report(report: &[u8], at: usize) {
    static CLOCK: Mutex<SensorClock> = Mutex::new(SensorClock { timestamp: 0, elapsed: 0, offset: 0.0 });
    if super::plays() && let Some(&[a, b, t0, t1, t2, t3]) = report.get(at + 18..at + 24) {
        let now = super::recoil::micros();
        let time = CLOCK.try_lock().map_or(now, |mut clock| clock.time(u32::from_le_bytes([t0, t1, t2, t3]), now));
        record(MOTION, time, i16::from_le_bytes([a, b]));
    }
}

/// Records the output signal on the playback thread, reduced to one sample per millisecond.
pub(super) struct OutputTap {
    sum: f32,
    n: usize,
    /// Time of the next sample (microseconds). It advances evenly and follows the times of the blocks slowly, which
    /// removes their jitter.
    at: f64,
}

impl OutputTap {
    /// Frames per sample.
    const EACH: usize = (RATE / 1000.0) as usize;
    /// Deviation from the block's time (microseconds) above which the time is set anew, and the share of a smaller one
    /// that is corrected per block.
    const OFF: f64 = 6000.0;
    const FOLLOWS: f64 = 0.03;

    pub(super) const fn new() -> Self {
        Self { sum: 0.0, n: 0, at: 0.0 }
    }

    pub(super) fn push(&mut self, now: u64, block: &[[f32; 2]]) {
        let off = now as f64 - self.n as f64 * 1e6 / f64::from(RATE) - self.at;
        self.at += if off.abs() > Self::OFF { off } else { off * Self::FOLLOWS };
        for x in block {
            self.sum += x[0] + x[1];
            self.n += 1;
            if self.n == Self::EACH {
                record(OUTPUT, self.at.max(0.0) as u64, (self.sum / (2 * Self::EACH) as f32 * 32_000.0).clamp(-32_000.0, 32_000.0) as i16);
                (self.sum, self.n) = (0.0, 0);
                self.at += 1000.0;
            }
        }
    }
}

/// Length of the correlated window (ms).
const WINDOW: usize = 2048;
/// Range of possible latencies (ms).
const LAGS: [usize; 2] = [6, 125];
const LAG_COUNT: usize = LAGS[1] - LAGS[0] + 1;
/// Below this frequency (Hz) the actuators' resonance at 57 Hz shifts the phase.
const HIGH_PASS_HZ: f32 = 110.0;
/// Minimum RMS of the output signal for a usable window (1: full scale).
const MIN_RMS: f32 = 0.0035;
/// A periodic signal correlates at multiples of its period as well. Several windows are therefore added up, earlier
/// ones with this weight per window: the period varies between them, the latency does not.
const DECAY: f32 = 0.8;
/// Requirements for the peak of that sum: average correlation, ratio to the highest value elsewhere, and total weight.
const MIN_CORRELATION: f32 = 0.42;
const PEAK_RATIO: f32 = 1.10;
const MIN_WEIGHT: f32 = 2.4;
/// Required ratio to the value at the current latency before a different one is accepted.
const SWITCH_RATIO: f32 = 1.2;

/// Fourth-order Butterworth high-pass for one sample per millisecond.
fn high_pass(samples: &mut [f32]) {
    let k = (std::f32::consts::PI * HIGH_PASS_HZ / 1000.0).tan();
    for q in [0.5412, 1.3066] {
        let norm = 1.0 / (1.0 + k / q + k * k);
        let (b, a1, a2) = (norm, 2.0 * (k * k - 1.0) * norm, (1.0 - k / q + k * k) * norm);
        let [mut x1, mut x2, mut y1, mut y2] = [samples[0], samples[0], 0.0, 0.0];
        for x in samples.iter_mut() {
            let y = b * (*x - 2.0 * x1 + x2) - a1 * y1 - a2 * y2;
            ((x2, x1), (y2, y1)) = ((x1, *x), (y1, y));
            *x = y;
        }
    }
}

/// Normalised cross-correlation of `motion` with `output` (one sample per millisecond each) for every lag in `LAGS`.
/// None: the output signal is too weak.
fn correlation(output: &[f32], motion: &[f32]) -> Option<[f32; LAG_COUNT]> {
    let n = output.len().min(motion.len()).checked_sub(LAGS[1])?;
    let power = |of: &[f32]| of.iter().map(|x| f64::from(x * x)).sum::<f64>();
    let total = power(&output[..n]);
    (total >= n as f64 * f64::from(MIN_RMS * MIN_RMS)).then(|| {
        std::array::from_fn(|i| {
            let of = &motion[LAGS[0] + i..][..n];
            let both: f64 = output[..n].iter().zip(of).map(|(x, a)| f64::from(x * a)).sum();
            (both / (total * power(of)).sqrt().max(1e-12)) as f32
        })
    })
}

/// Position (ms) and height of the highest peak. None: another one is nearly as high.
fn peak(values: &[f32; LAG_COUNT]) -> Option<(f32, f32)> {
    let best = (1..LAG_COUNT - 1).max_by(|&a, &b| values[a].total_cmp(&values[b]))?;
    let other = (0..LAG_COUNT).filter(|i| i.abs_diff(best) > 3).map(|i| values[i]).fold(0.0, f32::max);
    let [a, b, c] = [values[best - 1], values[best], values[best + 1]];
    let between = if a + c < 2.0 * b { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    (b > other * PEAK_RATIO).then_some(((LAGS[0] + best) as f32 + between, b))
}

/// Measures the latency, outside the playback thread.
pub(super) struct Estimator {
    /// Weighted sum of the last correlations, and its total weight.
    sum: [f32; LAG_COUNT],
    weight: f32,
    /// Usable windows since the last log line; the stream they belong to, and the output samples recorded when it was
    /// opened.
    windows: u32,
    generation: u32,
    since: u64,
}

impl Estimator {
    pub(super) const fn new() -> Self {
        Self { sum: [0.0; LAG_COUNT], weight: 0.0, windows: 0, generation: 0, since: 0 }
    }

    /// The window of one signal that ends at `until`, interpolated to even milliseconds. None: more than `missing` of
    /// them lie between samples that are 3.5 ms or more apart.
    fn window(channel: usize, until: u64, mut missing: usize) -> Option<Vec<f32>> {
        let all = COUNTS[channel].load(Acquire);
        let from = until.checked_sub(WINDOW as u64 * 1000)?;
        // Without the oldest entries, which are being overwritten, and in ascending order of time.
        let mut samples: Vec<(u64, f32)> = Vec::with_capacity(RING);
        for n in all.saturating_sub(RING as u64 - 64)..all {
            let x = SAMPLES[channel][n as usize % RING].load(Relaxed);
            let (at, value) = (x >> 24, f32::from(x as u16 as i16));
            if samples.last().is_none_or(|last| at > last.0) {
                samples.push((at, value));
            }
        }
        let (first, last) = (samples.first()?.0, samples.last()?.0);
        if first > from || last + 20_000 < until {
            return None;
        }
        let mut i = 0;
        (0..WINDOW as u64).map(|ms| {
            let at = from + ms * 1000;
            while samples.get(i + 1).is_some_and(|next| next.0 <= at) {
                i += 1;
            }
            let (one, two) = (samples[i], *samples.get(i + 1).unwrap_or(&samples[i]));
            if two.0.saturating_sub(one.0) >= 3500 {
                missing = missing.checked_sub(1)?;
            }
            Some(if two.0 > one.0 { one.1 + (two.1 - one.1) * (at.saturating_sub(one.0) as f32 / (two.0 - one.0) as f32).min(1.0) } else { one.1 })
        }).collect()
    }

    /// To be called about once a second. Whether the window was usable.
    pub(super) fn update(&mut self, now: u64) -> bool {
        // Only samples of the current stream count.
        if self.generation != generation() {
            *self = Self { generation: generation(), since: COUNTS[OUTPUT].load(Acquire), windows: self.windows, ..Self::new() };
        }
        if COUNTS[OUTPUT].load(Acquire) < self.since + WINDOW as u64 + 200 {
            return false;
        }
        let until = now.saturating_sub(5_000);
        // A pause in the output is a stall, after which the latency may differ: that window is not used. Single missing
        // reports do not matter, but a controller that reports only every 4 ms cannot resolve the frequencies used.
        let (Some(mut output), Some(mut motion)) = (Self::window(OUTPUT, until, 0), Self::window(MOTION, until, WINDOW / 20)) else { return false };
        output.iter_mut().for_each(|x| *x /= 32_000.0);
        high_pass(&mut output);
        high_pass(&mut motion);
        // The first samples contain the filters' transient.
        correlation(&output[64..], &motion[64..]).inspect(|values| self.accumulate(values)).is_some()
    }

    fn accumulate(&mut self, values: &[f32; LAG_COUNT]) {
        self.sum.iter_mut().zip(values).for_each(|(sum, x)| *sum = *sum * DECAY + x);
        (self.weight, self.windows) = (self.weight * DECAY + 1.0, self.windows + 1);
        let current = output_ms();
        let at_current = (0..LAG_COUNT).filter(|i| ((LAGS[0] + i) as f32 - current).abs() < 2.0).map(|i| self.sum[i]).fold(0.0, f32::max);
        let accepted = |&(ms, height): &(f32, f32)| {
            self.weight >= MIN_WEIGHT && height >= MIN_CORRELATION * self.weight && ((ms - current).abs() < 2.5 || height > SWITCH_RATIO * at_current)
        };
        if let Some((ms, _)) = peak(&self.sum).filter(accepted) {
            set_measured(ms);
        }
    }

    /// For the log, since the last call.
    pub(super) fn summary(&mut self) -> String {
        let windows = std::mem::take(&mut self.windows);
        let source = if is_measured() { "measured by the controller's accelerometer" } else { "typical value, not measured yet" };
        format!("output latency {:.1} ms ({source}, {windows} windows)", output_ms())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A signal in bursts (or a tone), and a response to it `late` ms later with noise added.
    fn signals(late: f32, tone: bool) -> [Vec<f32>; 2] {
        let mut dice = 1u32;
        let mut noise = || {
            dice ^= dice << 13;
            dice ^= dice >> 17;
            dice ^= dice << 5;
            dice as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        let output: Vec<f32> = (0..WINDOW).map(|i| {
            let on = if tone { 1.0 } else { f32::from(u8::from(i % 400 < 60)) };
            let x = noise();
            0.1 * on * if tone { (std::f32::consts::TAU * 0.125 * i as f32).sin() } else { x }
        }).collect();
        let at = |t: f32| if t < 0.0 { 0.0 } else { let i = t as usize; output[i] + (output[(i + 1).min(WINDOW - 1)] - output[i]) * t.fract() };
        let motion = (0..WINDOW).map(|i| 4000.0 * at(i as f32 - late) + 40.0 * noise()).collect();
        [output, motion]
    }

    #[test]
    fn latency_is_found_by_correlation() {
        for late in [12.0, 20.5, 22.5, 44.5, 60.0, 71.9, 81.3] {
            let [mut output, mut motion] = signals(late, false);
            high_pass(&mut output);
            high_pass(&mut motion);
            let (ms, height) = peak(&correlation(&output[64..], &motion[64..]).unwrap()).unwrap();
            assert!((ms - late).abs() < 0.6 && height > 0.45, "{late}: {ms} {height}");
        }
        // A tone is ambiguous, silence is not usable.
        let [output, motion] = signals(30.0, true);
        assert_eq!(peak(&correlation(&output, &motion).unwrap()), None);
        assert_eq!(correlation(&vec![0.0; WINDOW], &motion), None);
    }

    #[test]
    fn sample_times_are_independent_of_late_reads() {
        let mut clock = SensorClock { timestamp: 0, elapsed: 0, offset: 0.0 };
        // One report per 943.67 µs of the sensor's clock, which drifts by 30 ppm and overflows after 1 s. It is read
        // 0.2 to 0.4 ms later, but every 700 ms for 10 ms not at all, and then all reports at once.
        let mut worst = 0.0f64;
        for n in 0..4000u32 {
            let sampled = 1_000_000.0 + f64::from(n) * 2831.0 / 3.0 * 1.000_03;
            let read = sampled + 200.0 + f64::from(n * 37 % 200);
            let late = (read / 1000.0) % 700.0;
            let read = if late < 10.0 { read + 1000.0 * (10.0 - late) } else { read };
            let time = clock.time((u32::MAX - 3_000_000).wrapping_add(n * 2831), read as u64) as f64;
            if n > 100 {
                worst = worst.max((time - sampled - 200.0).abs());
            }
        }
        assert!(worst < 60.0, "{worst} µs");
        // Another controller: its first report defines the offset anew.
        assert_eq!(clock.time(7, 9_000_000), 9_000_000);
        assert_eq!(clock.time(7 + 3000, 9_001_200), 9_001_000);
        // Without timestamps the time of reading is used. The offset is kept.
        assert_eq!([9_002_000, 9_003_100].map(|now| clock.time(3007, now)), [9_002_000, 9_003_100]);
        assert_eq!(clock.time(3007 + 9000, 9_004_500), 9_004_000);
    }

    #[test]
    fn several_windows_resolve_periodic_signals_and_a_new_stream_resets() {
        reset(SHARED_MS);
        let mut estimator = Estimator::new();
        // Correlation of a tone of `hz` at a latency of `ms`: nearly equal peaks one period away.
        let of = |ms: usize, hz: f32| {
            let mut all = [0.0; LAG_COUNT];
            all[ms - LAGS[0]] = 0.7;
            for period in [-1.0, 1.0] {
                if let Some(x) = all.get_mut((ms as f32 + period * 1000.0 / hz) as usize - LAGS[0]) {
                    *x = 0.72;
                }
            }
            all
        };
        estimator.accumulate(&of(44, 90.0));
        estimator.accumulate(&of(44, 90.0));
        assert_eq!((output_ms(), is_measured()), (SHARED_MS, false), "two windows are not sufficient");
        [71.0, 104.0, 83.0].into_iter().for_each(|hz| estimator.accumulate(&of(44, hz)));
        assert_eq!((output_ms(), is_measured()), (44.0, true), "varying tones");
        (0..12).for_each(|_| estimator.accumulate(&of(44, 90.0)));
        assert_eq!(output_ms(), 44.0, "a steady tone does not change the result");
        [71.0, 104.0, 83.0, 93.0, 77.0].into_iter().for_each(|hz| estimator.accumulate(&of(71, hz)));
        assert_eq!(output_ms(), 71.0, "latency changed by a stall");
        reset(EXCLUSIVE_MS + 5.0);
        assert_eq!((output_ms(), is_measured()), (EXCLUSIVE_MS + 5.0, false));
        assert!(!estimator.update(0) && estimator.weight == 0.0, "measurements of the previous stream are discarded");
        assert!(estimator.summary().contains("33.5 ms (typical value"));
        // Initial value, as expected by other tests.
        reset(60.0);
    }
}
