//! Balance: while many effects are felt within a few seconds, the small ones are attenuated.
//!
//! A hand adapts to continuous effects, and single events no longer stand out from them: pauses are necessary. Each effect is therefore
//! judged by what has been felt over the last seconds ([`Calm::busy`]) of the other lanes, and to a lesser part of its own one where that has
//! many sources ([`OWN`]): something that is done alone, such as fishing or petting a cat, is never weakened by itself. As long as that is
//! little, nothing changes. The more it is, the weaker the small effects become, and those the most that are faint themselves: a click that is
//! lost among others anyway, while a kerb keeps its strength. Blows, shots, crashes, and the clicks of menus and of the phone are never
//! weakened. After a strong one of the former, the small things wait for a moment ([`RESTS`]).
//!
//! Used by order.rs, which knows the level of each lane. As these levels are those before any attenuation, nothing can oscillate.

/// The rules of an option value: by how much the small things are weakened at most (dB), and the busyness from which on this begins, and at
/// which it is complete.
struct Rule {
    less: f32,
    from: [f32; 2],
}
const RULES: [Rule; 2] = [Rule { less: 9.0, from: [0.12, 0.40] }, Rule { less: 14.0, from: [0.08, 0.32] }];

/// Time constant of the busyness (s): it is the share of the last few seconds in which something was felt.
const LASTS: f32 = 4.0;
/// Levels at the actuators (1: their range) from which on something counts as felt, and at which it counts completely. Several things at
/// once count for more, up to the last value.
const FELT: [f32; 2] = [0.08, 0.40];
const CROWD: f32 = 1.5;
/// Share with which a lane with many sources counts for itself. It is small, as one of them alone can last for a while, such as an engine that
/// is revved at a standstill: that loses 2 dB at most.
const OWN: f32 = 0.25;
/// Levels at the actuators up to which an effect is small, and from which on it is as large as one that matters.
const SIZES: [f32; 2] = [0.10, 0.50];
/// A blow, a shot or a crash from this level on makes the small things wait: by how much they are weakened at first (dB), and for how long (s).
const STRONG: f32 = 0.5;
const RESTS: (f32, f32) = (6.0, 0.35);

/// How a lane takes part.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    /// Blows, shots and crashes: they count, and are never weakened.
    Matters,
    /// Menus and the phone: they neither count nor are weakened.
    Apart,
    /// One thing at a time, such as something in the hands; and several, such as the wheels and the engine.
    One,
    Many,
}

pub(super) struct Calm<const N: usize> {
    busy: [f32; N],
    /// How much is left of the time after a strong effect (1 to 0).
    rest: f32,
}

impl<const N: usize> Calm<N> {
    pub(super) const fn new() -> Self {
        Self { busy: [0.0; N], rest: 0.0 }
    }

    /// Advances by `seconds`, in which the lanes have these levels at the actuators.
    pub(super) fn step(&mut self, lanes: &[f32; N], parts: &[Part; N], seconds: f32) {
        let mut strong = false;
        for ((busy, level), part) in self.busy.iter_mut().zip(lanes).zip(parts) {
            let felt = if *part == Part::Apart { 0.0 } else { ((level - FELT[0]) / (FELT[1] - FELT[0])).clamp(0.0, 1.0) };
            *busy += (felt - *busy) * (seconds / LASTS).min(1.0);
            strong |= *part == Part::Matters && *level >= STRONG;
        }
        self.rest = if strong { 1.0 } else { (self.rest - seconds / RESTS.1).max(0.0) };
    }

    /// The gain of the lane `i` with this level at the actuators. `rule`: value of the option, 0: off.
    pub(super) fn gain(&self, i: usize, part: Part, level: f32, rule: usize) -> f32 {
        let Some(rule) = rule.checked_sub(1).and_then(|n| RULES.get(n)) else { return 1.0 };
        if matches!(part, Part::Matters | Part::Apart) {
            return 1.0;
        }
        let own = if part == Part::Many { OWN } else { 0.0 };
        let busy = self.busy.iter().enumerate().map(|(j, busy)| if i == j { own * busy } else { *busy }).sum::<f32>().min(CROWD);
        let [from, to] = rule.from;
        let many = ((busy - from) / (to - from)).clamp(0.0, 1.0);
        let less = (rule.less * many * many * (3.0 - 2.0 * many)).max(RESTS.0 * self.rest);
        if less == 0.0 {
            return 1.0;
        }
        let large = ((level.max(1e-4) / SIZES[0]).ln() / (SIZES[1] / SIZES[0]).ln()).clamp(0.0, 1.0);
        10f32.powf(-less * (1.0 - large) / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.005;
    /// Shots, things in the hands, the wheels, and menus.
    const PARTS: [Part; 4] = [Part::Matters, Part::One, Part::Many, Part::Apart];

    /// Effects of 60 ms at this level in one lane, `often` times a second, for `seconds`.
    fn runs(calm: &mut Calm<4>, lane: usize, level: f32, often: f32, seconds: f32) {
        for i in 0..(seconds / DT) as usize {
            let t = (i as f32 * DT * often).fract() / often;
            let mut lanes = [0.0; 4];
            lanes[lane] = if t < 0.06 { level } else { 0.0 };
            calm.step(&lanes, &PARTS, DT);
        }
    }

    fn db(calm: &Calm<4>, lane: usize, level: f32) -> f32 {
        20.0 * calm.gain(lane, PARTS[lane], level, 1).log10()
    }

    /// A shot a second changes nothing. Six knocks of the road a second weaken what is faint in the hands, hardly what is large; after some
    /// seconds of rest all is back.
    #[test]
    fn small_things_step_back_only_while_a_lot_happens() {
        let mut calm = Calm::new();
        runs(&mut calm, 2, 0.4, 1.0, 20.0);
        assert_eq!([0.1, 0.4, 1.0].map(|level| db(&calm, 1, level)), [0.0; 3]);
        runs(&mut calm, 2, 0.4, 6.0, 12.0);
        let [faint, some, large] = [0.10, 0.25, 0.6].map(|level| db(&calm, 1, level));
        println!("busy {:.2?}: {faint:.1} dB, {some:.1}, {large:.1}", calm.busy);
        assert!((-9.5..-6.0).contains(&faint) && (-6.0..-2.0).contains(&some) && large == 0.0);
        assert!(calm.gain(1, Part::One, 0.1, 2) < calm.gain(1, Part::One, 0.1, 1) && calm.gain(1, Part::One, 0.1, 0) == 1.0);
        assert_eq!([0, 3].map(|lane| db(&calm, lane, 0.1)), [0.0; 2]);
        runs(&mut calm, 1, 0.0, 1.0, 6.0);
        assert_eq!(db(&calm, 1, 0.10), 0.0);
    }

    /// An effect that occurs alone is not weakened by itself, however often it is felt; and menus do not count.
    #[test]
    fn one_thing_alone_keeps_its_strength() {
        let mut calm = Calm::new();
        runs(&mut calm, 1, 0.3, 8.0, 30.0);
        assert_eq!(db(&calm, 1, 0.1), 0.0);
        assert!(db(&calm, 2, 0.1) < -6.0);
        // The wheels have many sources: there the faint ones step back a little, also while an engine is revved for ten seconds.
        let mut calm = Calm::new();
        for _ in 0..2000 {
            calm.step(&[0.0, 0.0, 0.4, 0.0], &PARTS, DT);
        }
        let [faint, some, large] = [0.1, 0.2, 0.4].map(|level| db(&calm, 2, level));
        println!("wheels: {faint:.1} dB, {some:.1}, {large:.1}");
        assert!((-5.0..-2.0).contains(&faint) && (-2.5..-1.0).contains(&some) && large > -0.8);
        let mut calm = Calm::new();
        runs(&mut calm, 3, 1.0, 8.0, 30.0);
        assert_eq!([1, 2].map(|lane| db(&calm, lane, 0.1)), [0.0; 2]);
    }

    /// After a shot or a crash the small things wait for a moment, also when nothing else has happened before.
    #[test]
    fn a_blow_gets_a_moment_for_itself() {
        let mut calm = Calm::new();
        runs(&mut calm, 0, 0.9, 1.0, 0.06);
        let at_once = db(&calm, 1, 0.1);
        runs(&mut calm, 1, 0.0, 1.0, 0.18);
        let soon = db(&calm, 1, 0.1);
        runs(&mut calm, 1, 0.0, 1.0, 0.2);
        assert!((-6.1..-5.0).contains(&at_once) && (-4.0..-2.0).contains(&soon) && db(&calm, 1, 0.1) == 0.0, "{at_once} {soon}");
        // A faint one does not.
        let mut calm = Calm::new();
        runs(&mut calm, 0, 0.3, 1.0, 0.06);
        assert_eq!(db(&calm, 1, 0.1), 0.0);
    }
}
