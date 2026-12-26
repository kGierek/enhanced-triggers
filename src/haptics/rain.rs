//! Rain as haptic feedback: the title mixes almost nothing for it. Each drop is a single soft pulse, about one
//! wave long, ranging from many small drops to few large ones; they arrive in gusts, at times a few together,
//! never evenly. In a downpour there are too many to distinguish: these form a low, slowly modulated murmur
//! beneath the larger ones. On a roof everything is duller, denser and more even, and felt in both hands.
//!
//! Added to the title's output before `Shape`, so that all of it follows the configured strengths.

use super::LOUDER;

/// Frames a second.
pub(super) const RATE: f32 = 48_000.0;

// All levels are of what the actuators get at 100%, 1 is all they can.
/// The peak of the smallest drops, what is added to it on average (few are much larger: that falls off as the sizes of
/// real drops do), in a drizzle and in a downpour, and the largest.
const SMALLEST: f32 = 0.10;
const ADDS: [f32; 2] = [0.045, 0.075];
const LARGEST: f32 = 0.35;
/// RMS of the murmur in a downpour, on the player and on a roof, and the rain intensity from which it occurs.
const MURMUR: [f32; 2] = [0.070, 0.085];
const MURMURS: [f32; 2] = [0.35, 0.15];

/// Pitch of a drop (Hz): smallest and largest, on the player; and on a roof. The roundest are a third lower.
const PITCH: [[f32; 2]; 2] = [[150.0, 82.0], [126.0, 78.0]];
/// Drops per second in the lightest drizzle and in a downpour, on the player; on a roof, more but smaller
/// drops; and in an open vehicle, which drives into them.
const DROPS: [f32; 2] = [3.0, 22.0];
const ROOF: [f32; 2] = [1.7, 0.75];
const OPEN: f32 = 1.25;
/// So many drops bring some more with them, smaller, at most so much later each (s).
const BRINGS: f32 = 0.22;
const AFTER: f32 = 0.060;
/// Gust modulation of the rate, on the player and on a roof (1: at times about a factor of e more or less).
const GUSTS: [f32; 2] = [0.55, 0.22];
/// How long a gust is about, and the shorter flurries in it (s).
const LASTS: [f32; 2] = [3.5, 0.7];

/// Seconds in which it begins, ends or goes from one place to another; and in which it follows how hard it rains.
const FADES: f32 = 0.3;
const FOLLOWS: f32 = 0.8;
/// Frames in which nothing but the drops and the murmur themselves change.
pub(super) const STEP: usize = 64;
/// Most drops at once, the ones about to come too.
const MOST: usize = 32;
/// Places in a drop's wave.
const WAVE: usize = 256;

/// Where it falls.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum On {
    /// No precipitation, or none at the player's position.
    #[default]
    Nothing,
    /// On foot in the open.
    Him,
    /// The player is driving without a roof.
    Open,
    Roof,
}

/// The rain now.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct How {
    /// From the lightest drizzle (0) to a downpour (1).
    pub hard: f32,
    pub on: On,
    /// Its own strength in the menu.
    pub strength: f32,
}

#[derive(Clone, Copy)]
struct Drop {
    /// Where in the wave it is; below 0 it is still to come. And how far a frame takes it.
    at: f32,
    goes: f32,
    /// The far hand feels it so much later (in the wave's places).
    late: f32,
    loud: [f32; 2],
    /// Between the two waves.
    round: f32,
}

/// Numbers by chance (xorshift).
pub(super) struct Dice(pub(super) u64);

impl Dice {
    /// From 0 to 1, neither of them.
    pub(super) fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 42) as f32 + 0.5) / (1u32 << 22) as f32
    }

    /// As far apart as things that come by chance: 1 on average.
    pub(super) fn gap(&mut self) -> f32 {
        -self.roll().ln()
    }

    /// Around 0, 1 away from it as a rule and never far more.
    pub(super) fn about(&mut self) -> f32 {
        (0..4).map(|_| self.roll() - 0.5).sum::<f32>() * 1.732
    }
}

/// What wanders around 0 by itself, without a jump or a rhythm.
#[derive(Clone, Copy, Default)]
pub(super) struct Wanders([f32; 2]);

impl Wanders {
    /// A step further; it is about so many seconds away from where it was.
    pub(super) fn step(&mut self, dice: &mut Dice, seconds: f32) -> f32 {
        let part = 2.0 * STEP as f32 / (RATE * seconds);
        // Twice over: the second makes the first smooth. It is 1 away from 0 as a rule.
        self.0[0] += dice.about() * (4.0 * part).sqrt() - self.0[0] * part;
        self.0[1] += (self.0[0] - self.0[1]) * part;
        self.0[1]
    }
}

/// From `a` to `b`.
pub(super) fn mix([a, b]: [f32; 2], part: f32) -> f32 {
    a + (b - a) * part
}

pub(crate) struct Rain {
    dice: Dice,
    /// A drop's two waves, the second rounder.
    waves: [[f32; WAVE + 1]; 2],
    drops: [Drop; MOST],
    falls: usize,
    /// Frames until the next one, were it to rain as on average.
    next: f32,
    /// How far it is there (0 to 1), how much of it is on a roof, in an open vehicle, how hard it is, and its strength.
    there: f32,
    roof: f32,
    open: f32,
    hard: f32,
    strength: f32,
    gusts: [Wanders; 2],
    side: Wanders,
    breath: Wanders,
    murmur: Murmur,
    /// Frames of the step that are still to come, and how `there` and the strength change in them.
    left: usize,
    rises: f32,
    grows: f32,
}

/// What so many small drops come to.
#[derive(Default)]
pub(super) struct Murmur {
    pub(super) loud: f32,
    pub(super) grows: f32,
    /// What its filters keep: one from below, two from above.
    kept: [[f32; 2]; 6],
    /// How far up it goes.
    pub(super) up: f32,
}

impl Murmur {
    /// Frequency (Hz) below which it is not perceptible; and its upper limit, on the player and on a roof.
    const FROM: f32 = 38.0;
    const TO: [f32; 2] = [155.0, 130.0];
    /// Its RMS at the filter output before any gain: measured, on the player and on a roof.
    const IS: [f32; 2] = [0.0127, 0.0095];

    pub(super) fn add(&mut self, dice: &mut Dice, to: &mut [[f32; 2]]) {
        const DOWN: f32 = std::f32::consts::TAU * Murmur::FROM / RATE;
        let (up, mut kept) = (self.up, self.kept);
        for (i, frame) in (1i32..).zip(to) {
            let loud = self.loud + self.grows * i as f32;
            // One number for both hands: its two halves have nothing to do with each other.
            dice.roll();
            let noise = [dice.0 as u32 as i32, (dice.0 >> 32) as u32 as i32].map(|n| n as f32 / 4_294_967_296.0);
            for side in 0..2 {
                // Both hands feel some of the same.
                let mut x = noise[side] + 0.5 * noise[1 - side];
                for k in 0..4 {
                    kept[k][side] += (x - kept[k][side]) * up;
                    x = kept[k][side];
                }
                for k in 4..6 {
                    kept[k][side] += (x - kept[k][side]) * DOWN;
                    x -= kept[k][side];
                }
                frame[side] += x * loud;
            }
        }
        self.kept = kept;
    }
}

impl Rain {
    pub(crate) fn new(seed: u64) -> Self {
        // A knock: up at once but round, over after a wave and a half. The other goes up slower and is over after one.
        let wave = |waves: f32, fades: f32, rises: f32| -> [f32; WAVE + 1] {
            let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
            let edges = |p: f32| ease(p / rises) * ease((1.0 - p) / 0.35);
            let place = |i: usize| i as f32 / WAVE as f32;
            let mut wave = std::array::from_fn(|i| (std::f32::consts::TAU * waves * place(i)).sin() * (-fades * place(i)).exp() * edges(place(i)));
            // It leaves the actuator where it was.
            let part = wave.iter().sum::<f32>() / (0..=WAVE).map(|i| edges(place(i))).sum::<f32>();
            wave.iter_mut().enumerate().for_each(|(i, x)| *x -= part * edges(place(i)));
            let peak = wave.iter().fold(0.0f32, |a, x| a.max(x.abs()));
            wave.map(|x| x / peak)
        };
        Self {
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            waves: [wave(1.5, 2.6, 0.16), wave(1.0, 1.2, 0.34)],
            drops: [Drop { at: 0.0, goes: 0.0, late: 0.0, loud: [0.0; 2], round: 0.0 }; MOST],
            falls: 0, next: 0.0, there: 0.0, roof: 0.0, open: 0.0, hard: 0.0, strength: 0.0, gusts: Default::default(),
            side: Wanders::default(), breath: Wanders::default(), murmur: Murmur::default(), left: 0, rises: 0.0, grows: 0.0,
        }
    }

    /// Adds the rain to `block`. Nothing is done where there is none.
    pub(crate) fn add(&mut self, block: &mut [[f32; 2]], how: How) {
        let mut rest = block;
        while !rest.is_empty() {
            if self.left == 0 && !self.step(how) {
                return;
            }
            let (now, more) = rest.split_at_mut(rest.len().min(self.left));
            let mut made = [[0.0; 2]; STEP];
            let made = &mut made[..now.len()];
            if self.murmur.loud > 0.0 || self.murmur.grows > 0.0 {
                self.murmur.add(&mut self.dice, made);
                self.murmur.loud += self.murmur.grows * now.len() as f32;
            }
            let waves = &self.waves;
            self.drops[..self.falls].iter_mut().for_each(|drop| drop.add(waves, made));
            for (i, (to, made)) in (1i32..).zip(now.iter_mut().zip(made)) {
                let there = self.there + self.rises * i as f32;
                let loud = there * there * (3.0 - 2.0 * there) * (self.strength + self.grows * i as f32) / LOUDER;
                *to = [to[0] + made[0] * loud, to[1] + made[1] * loud];
            }
            self.there += self.rises * now.len() as f32;
            self.strength += self.grows * now.len() as f32;
            self.left -= now.len();
            rest = more;
        }
    }

    /// What the next [`STEP`] frames are to be like. False: silence.
    fn step(&mut self, how: How) -> bool {
        let falls = how.on != On::Nothing && how.strength > 0.0 && how.hard.is_finite();
        self.there = self.there.clamp(0.0, 1.0);
        if self.there < 1e-4 {
            if !falls {
                (self.there, self.falls, self.murmur) = (0.0, 0, Murmur::default());
                return false;
            }
            if self.there == 0.0 {
                // It begins as it is now, not as the last one was.
                (self.hard, self.strength, self.next) = (how.hard.clamp(0.0, 1.0), how.strength, 0.0);
                (self.roof, self.open) = ((how.on == On::Roof).into(), (how.on == On::Open).into());
            }
        }
        const FADE: f32 = STEP as f32 / (RATE * FADES);
        let ramp = |is: f32, to: bool| if to { FADE.min(1.0 - is) } else { -FADE.min(is) };
        self.rises = ramp(self.there, falls) / STEP as f32;
        self.grows = 0.0;
        if falls {
            // As it ends all stays as it was: only that is quieter.
            self.roof += ramp(self.roof, how.on == On::Roof);
            self.open += ramp(self.open, how.on == On::Open);
            self.hard += (how.hard.clamp(0.0, 1.0) - self.hard) * (STEP as f32 / (RATE * FOLLOWS));
            self.grows = (how.strength - self.strength) * 0.05 / STEP as f32;
        }
        let gust = 0.8 * self.gusts[0].step(&mut self.dice, LASTS[0]) + 0.6 * self.gusts[1].step(&mut self.dice, LASTS[1]);
        let gust = (gust * mix(GUSTS, self.roof)).clamp(-1.2, 1.0);
        let side = (self.side.step(&mut self.dice, 5.0) * 0.12).clamp(-0.25, 0.25);
        let breath = self.breath.step(&mut self.dice, 1.1);
        self.come(gust, side);
        self.murmur(gust, breath);
        self.left = STEP;
        true
    }

    /// The drops of the next step.
    fn come(&mut self, gust: f32, side: f32) {
        let mut n = 0;
        for i in 0..self.falls {
            if self.drops[i].at - self.drops[i].late.abs() < WAVE as f32 {
                self.drops[n] = self.drops[i];
                n += 1;
            }
        }
        self.falls = n;
        // The murmur takes over what no hand tells apart: so they grow more by their size than by their number.
        let rate = mix(DROPS, self.hard) * mix([1.0, ROOF[0]], self.roof) * mix([1.0, OPEN], self.open) * gust.exp() / RATE;
        let mut at = 0.0;
        while (STEP as f32 - at) * rate > self.next {
            at += self.next / rate;
            self.next = self.dice.gap();
            let size = self.dice.gap() * mix(ADDS, self.hard) * (0.4 * gust).exp();
            self.knock(at, SMALLEST + size, side);
            if self.dice.roll() < BRINGS {
                let (mut after, more) = (at, 1 + (self.dice.roll() * 2.5) as usize);
                for _ in 0..more {
                    after += (0.25 + 0.75 * self.dice.roll()) * AFTER * RATE;
                    let part = 0.35 + 0.4 * self.dice.roll();
                    self.knock(after, (SMALLEST + size) * part, side);
                }
            }
        }
        self.next -= (STEP as f32 - at) * rate;
    }

    /// One drop, so many frames from now.
    fn knock(&mut self, after: f32, loud: f32, side: f32) {
        if self.falls == MOST {
            return;
        }
        let loud = loud.min(LARGEST);
        let roof = self.dice.roll() < self.roof;
        let of = usize::from(roof);
        let large = ((loud - SMALLEST) / (LARGEST - SMALLEST)).clamp(0.0, 1.0).sqrt();
        let hz = mix(PITCH[of], large) * (0.16 * self.dice.about()).exp();
        // One and a half waves are the whole of it.
        let goes = WAVE as f32 * hz / (1.5 * RATE);
        // A roof vibrates as a whole; a drop on the player lands on one side and is barely perceptible on the other.
        let place = (self.dice.roll() + side).clamp(0.0, 1.0);
        let far = if roof { 0.55 + 0.4 * self.dice.roll() } else { 0.10 + 0.80 * (1.0 - (2.0 * place - 1.0).abs()) };
        let loud = loud * mix([1.0, ROOF[1]], if roof { 1.0 } else { 0.0 });
        let late = (1.0 - far) * 0.003 * RATE * goes;
        let (loud, late) = if place < 0.5 { ([loud, loud * far], late) } else { ([loud * far, loud], -late) };
        let round = if roof { 0.6 + 0.4 * self.dice.roll() } else { 0.7 * self.dice.roll() };
        self.drops[self.falls] = Drop { at: -after * goes, goes, late, loud, round };
        self.falls += 1;
    }

    /// The murmur at the end of the next step.
    fn murmur(&mut self, gust: f32, breath: f32) {
        let from = mix(MURMURS, self.roof);
        let much = ((self.hard - from) / (1.0 - from)).clamp(0.0, 1.0);
        let loud = mix(MURMUR, self.roof) * much.powf(0.7) * (0.35 * gust + 0.22 * breath).clamp(-0.8, 0.45).exp();
        let up = mix(Murmur::TO, self.roof);
        self.murmur.up = std::f32::consts::TAU * up / RATE;
        self.murmur.grows = (loud / mix(Murmur::IS, self.roof) - self.murmur.loud) * 0.1 / STEP as f32;
    }
}

impl Drop {
    fn add(&mut self, waves: &[[f32; WAVE + 1]; 2], to: &mut [[f32; 2]]) {
        let wave = |at: f32| {
            if at <= 0.0 || at >= WAVE as f32 {
                return 0.0;
            }
            let (i, part) = (at as usize, at.fract());
            let of = |w: &[f32; WAVE + 1]| w[i] + (w[i + 1] - w[i]) * part;
            of(&waves[0]) + (of(&waves[1]) - of(&waves[0])) * self.round
        };
        // The later hand: the right one, or the left one where it is below 0.
        let late = [(-self.late).max(0.0), self.late.max(0.0)];
        let ends = self.at + self.goes * to.len() as f32;
        if ends > 0.0 {
            for (i, frame) in (1i32..).zip(to) {
                let at = self.at + self.goes * i as f32;
                *frame = [frame[0] + self.loud[0] * wave(at - late[0]), frame[1] + self.loud[1] * wave(at - late[1])];
            }
        }
        self.at = ends;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIM: fn(f32) -> How = |hard| How { hard, on: On::Him, strength: 1.0 };
    const DRY: How = How { hard: 0.0, on: On::Nothing, strength: 1.0 };

    /// So many seconds of it, as loud as the actuators get it.
    fn felt(rain: &mut Rain, seconds: f32, how: How) -> Vec<[f32; 2]> {
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        all.chunks_mut(480).for_each(|block| rain.add(block, how));
        all.iter().map(|f| f.map(|x| x * LOUDER)).collect()
    }

    fn rms(of: &[[f32; 2]]) -> f32 {
        (of.as_flattened().iter().map(|x| x * x).sum::<f32>() / of.as_flattened().len() as f32).sqrt()
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.as_flattened().iter().fold(0.0, |a, x| a.max(x.abs()))
    }

    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |a, f| a.max((f[1][0] - f[0][0]).abs()).max((f[1][1] - f[0][1]).abs()))
    }

    /// What part of the energy is above so many Hz (of the fourth order, so a little from below it counts too).
    fn above(hz: f32, of: &[[f32; 2]]) -> f32 {
        let k = (std::f32::consts::PI * hz / RATE).tan();
        let all = 1.0 + std::f32::consts::SQRT_2 * k + k * k;
        let (a1, a2) = (2.0 * (k * k - 1.0) / all, (1.0 - std::f32::consts::SQRT_2 * k + k * k) / all);
        let mut x = of.to_vec();
        for _ in 0..2 {
            let mut kept = [[0.0f32; 2]; 2];
            for frame in &mut x {
                for side in 0..2 {
                    let raw = frame[side];
                    let y = raw / all + kept[0][side];
                    kept[0][side] = -2.0 * raw / all - a1 * y + kept[1][side];
                    kept[1][side] = raw / all - a2 * y;
                    frame[side] = y;
                }
            }
        }
        (rms(&x) / rms(of)).powi(2)
    }

    /// How loud it is by the millisecond: the loudest within 8 ms.
    fn hull(of: &[[f32; 2]]) -> Vec<f32> {
        let ms: Vec<f32> = of.chunks(48).map(peak).collect();
        ms.windows(8).map(|w| w.iter().fold(0.0, |a: f32, &x| a.max(x))).collect()
    }

    #[test]
    fn where_none_falls_nothing_is_done() {
        let mut rain = Rain::new(1);
        let mut block = [[0.5, -0.25]; 480];
        for how in [DRY, How { strength: 0.0, ..HIM(1.0) }, HIM(f32::NAN), How { hard: 1.0, ..DRY }] {
            rain.add(&mut block, how);
            assert!(block == [[0.5, -0.25]; 480] && rain.left == 0);
        }
    }

    /// Below 200 Hz nearly all of it, so that it is felt and not heard; and hardly any so low that it is not felt.
    #[test]
    fn all_of_it_is_soft() {
        for on in [On::Him, On::Open, On::Roof] {
            for hard in [0.0, 0.1, 0.5, 1.0] {
                let all = felt(&mut Rain::new(5), 40.0, How { on, ..HIM(hard) });
                let (high, low) = (above(200.0, &all), 1.0 - above(35.0, &all));
                println!("{on:?} {hard}: {:.1}% above 200 Hz, {:.1}% below 35, peak {:.2}, rms {:.3}", high * 100.0, low * 100.0, peak(&all), rms(&all));
                assert!(high < 0.05 && low < 0.30, "{on:?} {hard}: {high} {low}");
                assert!((0.1..0.75).contains(&peak(&all)));
                assert!(steepest(&all) < 0.012, "{}", steepest(&all));
            }
        }
    }

    /// Single drops, some seconds with hardly any in a drizzle, and many in a downpour.
    #[test]
    fn the_harder_it_rains_the_more_drops() {
        let drops = |how: How| {
            let hull = hull(&felt(&mut Rain::new(9), 60.0, how));
            // One counts where it is the loudest for 25 ms, and well above what was before it.
            (25..hull.len() - 25).filter(|&i| {
                let before = hull[i - 25..i].iter().fold(9.0, |a: f32, &x| a.min(x));
                hull[i] > 0.05 && hull[i] > before * 1.6 && hull[i - 25..i].iter().all(|&x| x < hull[i]) && hull[i..i + 25].iter().all(|&x| x <= hull[i])
            }).count() as f32 / 60.0
        };
        let [drizzle, rain, downpour] = [0.0, 0.5, 1.0].map(|hard| drops(HIM(hard)));
        println!("{drizzle:.1}, {rain:.1} and {downpour:.1} a second");
        assert!((1.5..6.0).contains(&drizzle) && (7.0..16.0).contains(&rain) && (11.0..24.0).contains(&downpour) && rain < downpour);
        let loud = |on, hard| (1..5).map(|seed| rms(&felt(&mut Rain::new(seed), 60.0, How { on, ..HIM(hard) }))).sum::<f32>();
        assert!(loud(On::Him, 0.0) * 2.0 < loud(On::Him, 0.5) && loud(On::Him, 0.5) * 1.3 < loud(On::Him, 1.0));
        assert!(loud(On::Open, 0.5) > loud(On::Him, 0.5) && loud(On::Roof, 0.5) > loud(On::Him, 0.5));
    }

    #[test]
    fn a_downpour_murmurs_and_a_drizzle_does_not() {
        for (on, is) in [(On::Him, MURMUR[0]), (On::Roof, MURMUR[1])] {
            let mut rain = Rain::new(3);
            // Without its drops.
            let mut all = vec![[0.0; 2]; 60 * 48_000];
            for block in all.chunks_mut(STEP) {
                rain.add(block, How { on, ..HIM(1.0) });
                rain.falls = 0;
            }
            // The drop that begins within a step is still in that.
            let loud = rms(&all[48_000..]) * LOUDER;
            println!("{on:?}: {loud:.4}, meant to be {is}: {:.1}% above 200 Hz, {:.1}% below 35", above(200.0, &all) * 100.0, 100.0 - above(35.0, &all) * 100.0);
            assert!((loud / is - 1.0).abs() < 0.15, "{on:?}: {loud}, not {is}");
        }
        let mut rain = Rain::new(3);
        felt(&mut rain, 5.0, HIM(0.2));
        assert_eq!(rain.murmur.loud, 0.0);
    }

    /// Nothing in it comes back after a time: neither the drops nor the murmur are a machine's.
    #[test]
    fn it_has_no_rhythm() {
        for how in [HIM(0.3), HIM(1.0), How { on: On::Roof, ..HIM(1.0) }] {
            let hull = hull(&felt(&mut Rain::new(11), 60.0, how));
            let mean = hull.iter().sum::<f32>() / hull.len() as f32;
            let like = |later: usize| hull.iter().zip(&hull[later..]).map(|(a, b)| (a - mean) * (b - mean)).sum::<f32>();
            let whole = like(0);
            // Gusts make what is near alike, less and less. A rhythm would make it more alike again later on.
            let (mut least, mut most) = (like(60), 0.0f32);
            for like in (60..1000).map(like) {
                least = least.min(like);
                most = most.max((like - least) / whole);
            }
            println!("{how:?}: {most:.2}");
            assert!(most < 0.12, "{how:?}: {most}");
        }
    }

    /// However the blocks are cut it is the same rain: so none of their edges is felt.
    #[test]
    fn it_does_not_go_by_the_blocks() {
        let make = |sizes: &[usize]| {
            let (mut rain, mut all) = (Rain::new(21), vec![[0.0f32; 2]; 96_000]);
            let (mut rest, mut sizes) = (&mut all[..], sizes.iter().cycle());
            while !rest.is_empty() {
                let (now, more) = rest.split_at_mut(rest.len().min(*sizes.next().unwrap()));
                rain.add(now, HIM(0.8));
                rest = more;
            }
            all
        };
        let one = make(&[480]);
        for sizes in [&[1][..], &[441, 7, 64, 1000], &[4800]] {
            assert!(make(sizes).iter().zip(&one).all(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 5e-5), "{sizes:?}");
        }
    }

    /// Indoors, into a car, out, a strength changed in the menu: all without a click, and silence soon after the last.
    #[test]
    fn it_comes_and_goes_softly() {
        let mut rain = Rain::new(33);
        let still = steepest(&felt(&mut rain, 20.0, HIM(1.0)));
        for how in [How { on: On::Roof, ..HIM(1.0) }, HIM(0.0), How { strength: 2.0, ..HIM(1.0) }, HIM(1.0), How { on: On::Open, ..HIM(0.2) }, HIM(1.0)] {
            for _ in 0..8 {
                let now = steepest(&[felt(&mut rain, 0.41, how), felt(&mut rain, 0.13, DRY)].concat());
                assert!(now < still * 2.2, "{how:?}: {now}, else {still}");
            }
        }
        felt(&mut rain, 0.4, HIM(1.0));
        let ends = felt(&mut rain, 0.5, DRY);
        assert!(peak(&ends[..9600]) > 0.02 && peak(&ends[15_000..]) == 0.0 && rain.left == 0);
        // And there again.
        assert!(rms(&felt(&mut rain, 2.0, HIM(1.0))) > 0.02);
    }

    /// What one block costs (for the log of the tests).
    #[test]
    fn it_costs_next_to_nothing() {
        for how in [HIM(0.1), HIM(1.0), How { on: On::Roof, ..HIM(1.0) }, DRY] {
            let (mut rain, mut block) = (Rain::new(1), [[0.0; 2]; 480]);
            let began = std::time::Instant::now();
            (0..5000).for_each(|_| rain.add(std::hint::black_box(&mut block), how));
            let us = began.elapsed().as_secs_f32() * 1e6 / 5000.0;
            println!("{how:?}: {us:.2} us for 10 ms");
            assert!(us < 500.0);
        }
    }
}
