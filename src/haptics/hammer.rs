//! A shot as the blow of a hammer: hard, short, and silent at once after it.
//!
//! - How hard an impact feels depends on what follows its first movement: vibrations around 300 Hz that die away within a few periods. The
//!   shell itself swings at 57 Hz, so a drive that is optimized for the highest acceleration contains little of that. Here the drive
//!   changes between both ends of its range, and each part is shorter than the one before. The lengths are chosen such that the parts
//!   above 110 Hz are as strong as possible, and that the shell is at rest at the end.
//! - The first change covers the whole range, which doubles its force: before the shot the drive is moved to one end, like a hammer that is
//!   cocked. That takes long enough not to be felt.
//! - A blow of this kind is over before the shell has moved far. The swinging ones are the opposite: the drive follows the shell for some half
//!   waves at its resonance, each of which adds to the one before, and then stops it within a few milliseconds. The shell moves with
//!   up to twice the force and twice the speed, and what is heard of it is low and faint. Its strongest movement is backwards (push.rs), into the
//!   hands, as that of a gun.
//!
//! recoil.rs decides when a gun fires, and which blows it has.

use super::rain::RATE;

/// Length of a change from one level to the next one, of the first change of a swinging blow, and of its others, which are not to be heard; and of
/// the ways to the end of the range and back (frames).
const EDGE: f32 = 0.0008 * RATE;
const EDGE_FIRST: f32 = 0.0005 * RATE;
const EDGE_LATER: f32 = 0.0015 * RATE;
const COCKS: u32 = (0.040 * RATE) as u32;
const RELEASES: u32 = (0.060 * RATE) as u32;
/// Time from the beginning of a blow to its strongest moment (frames).
pub(super) const PEAK: i32 = (0.006 * RATE) as i32;

/// Kind of a blow: 49 dB above the perception threshold over 3 ms (felt.rs), 45 of them above 110 Hz, and below 25 dB after 22 ms; with more
/// weight: 49 dB, 44 of them above 110 Hz, and below 25 dB after 37 ms.
///
/// The others swing the shell for two to six half waves before they stop it: with a firm grip its strongest acceleration is 12, 15, 16, 17 and
/// 18 m/s², where a light blow has 7 and a heavy one 10, and they are below 25 dB after 29, 40, 51, 60 and 70 ms. Each has 1 to 2 dB more than the
/// one before over 25 ms (44 to 47 dB) and over 100 ms (38 to 43 dB).
///
/// The last one is the click of metal on metal, for one hand: 40 dB over 3 ms, and below 25 dB after 15 ms.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Blow {
    Light,
    Heavy,
    Two,
    Three,
    Four,
    Five,
    Six,
    Click,
}
/// The swinging ones, by the number of their half waves from 2 on.
pub(super) const SWINGS: [Blow; 5] = [Blow::Two, Blow::Three, Blow::Four, Blow::Five, Blow::Six];

/// For each kind: the end of the range where the drive is before it, and its parts: level and length (ms).
const PARTS: [(f32, &[(f32, f32)]); 8] = [
    (1.0, &[(-1.0, 3.7), (1.0, 3.0), (-1.0, 2.2), (1.0, 1.9), (-1.0, 2.8)]),
    (-1.0, &[(1.0, 4.0), (-1.0, 7.7), (1.0, 2.5), (-1.0, 3.65), (1.0, 1.9), (-0.65, 2.3), (0.56, 3.6), (-0.71, 1.65), (0.5, 3.6)]),
    (-1.0, &[(1.0, 7.06), (-1.0, 5.82), (1.0, 3.47), (-1.0, 5.64)]),
    (1.0, &[(-1.0, 7.69), (1.0, 7.77), (-1.0, 5.91), (1.0, 3.72), (-1.0, 6.07)]),
    (-1.0, &[(1.0, 7.88), (-1.0, 8.36), (1.0, 7.87), (-1.0, 5.93), (1.0, 3.88), (-1.0, 6.25)]),
    (1.0, &[(-1.0, 7.96), (1.0, 8.55), (-1.0, 8.46), (1.0, 7.92), (-1.0, 5.93), (1.0, 3.96), (-1.0, 6.39)]),
    (-1.0, &[(1.0, 8.0), (-1.0, 8.63), (1.0, 8.64), (-1.0, 8.51), (1.0, 7.94), (-1.0, 5.93), (1.0, 4.02), (-1.0, 6.42)]),
    (0.0, &[(1.0, 2.0), (-1.0, 2.0), (1.0, 2.0)]),
];
/// Time from the beginning of each swinging blow to its strongest moment (ms).
const STRONGEST: [f32; 5] = [14.3, 22.8, 31.5, 40.3, 49.1];

/// From 0 to 1 without an edge.
fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Blow {
    /// The end of the range where the drive is before it.
    pub(super) fn cocked(self) -> f32 {
        PARTS[self as usize].0
    }

    /// Its whole length (frames).
    pub(super) fn long(self) -> i32 {
        (PARTS[self as usize].1.iter().map(|part| part.1).sum::<f32>() * RATE / 1000.0 + self.edges()[1]).ceil() as i32
    }

    /// Length of its first change, and of the others (frames).
    fn edges(self) -> [f32; 2] {
        if self.swings() { [EDGE_FIRST, EDGE_LATER] } else { [EDGE; 2] }
    }

    pub(super) fn swings(self) -> bool {
        (Self::Two as u8..=Self::Six as u8).contains(&(self as u8))
    }

    /// Time from [`PEAK`] to the moment at which a swinging blow has the most force (frames); 0 for the others.
    pub(super) fn swells(self) -> i32 {
        if self.swings() { (STRONGEST[self as usize - Self::Two as usize] * RATE / 1000.0) as i32 - PEAK } else { 0 }
    }

    /// The drive at this time after its beginning (frames): which share is left of the level at which it began, and what the blow adds.
    fn at(self, t: f32) -> [f32; 2] {
        let [first, later] = self.edges();
        let (mut at, mut edge) = (0.0, first);
        let mut now = |ms: f32| {
            let is = ease((t - at) / edge);
            (at, edge) = (at + ms * RATE / 1000.0, later);
            is
        };
        let (mut left, mut sum, mut was) = (1.0, 0.0, 0.0);
        for (i, &(level, ms)) in PARTS[self as usize].1.iter().enumerate() {
            let is = now(ms);
            left = if i == 0 { 1.0 - is } else { left };
            sum += (level - was) * is;
            was = level;
        }
        [left, sum - was * now(0.0)]
    }
}

/// A blow that plays, or is to come.
#[derive(Clone, Copy)]
struct One {
    of: Blow,
    /// Next frame of it; negative: frames until it begins.
    at: i32,
    /// Level in each hand, and that of the drive as it began.
    loud: [f32; 2],
    from: [f32; 2],
}

/// Maximum number of blows at once: two of one round, and the next round.
const MOST: usize = 3;

/// All blows, and the drive between them. Used on the audio thread.
pub(super) struct Hammers {
    all: [Option<One>; MOST],
    /// Level of the drive now; where it moves without a blow, from where, and how far on the way it is and how long that takes (frames).
    now: [f32; 2],
    to: [f32; 2],
    from: [f32; 2],
    gone: u32,
    long: u32,
    /// The level for which it is held while no blow is scheduled.
    held: [f32; 2],
}

impl Hammers {
    pub(super) const fn new() -> Self {
        Self { all: [None; MOST], now: [0.0; 2], to: [0.0; 2], from: [0.0; 2], gone: 0, long: 1, held: [0.0; 2] }
    }

    /// Schedules a blow whose strongest moment is `after` frames after the start of the next block.
    pub(super) fn put(&mut self, of: Blow, after: i32, loud: [f32; 2]) {
        if let Some(to) = self.all.iter_mut().find(|one| one.is_none()) {
            *to = Some(One { of, at: PEAK - after, loud: loud.map(|x| x.clamp(0.0, 1.0)), from: [0.0; 2] });
        }
    }

    /// From now on the drive is held for a blow of this kind and level, or released (None).
    pub(super) fn holds(&mut self, of: Option<(Blow, [f32; 2])>) {
        self.held = of.map_or([0.0; 2], |(of, loud)| loud.map(|x| of.cocked() * x.clamp(0.0, 1.0)));
    }

    /// Whether a blow plays or is to come.
    pub(super) fn plays(&self) -> bool {
        self.all.iter().any(|one| one.is_some())
    }

    /// Level of the loudest blow, and of the drive that is held.
    pub(super) fn loudest(&self) -> f32 {
        let of = |loud: [f32; 2]| loud[0].abs().max(loud[1].abs());
        self.all.iter().flatten().fold(of(self.now), |top, one| top.max(of(one.loud)))
    }

    /// Adds the drive to `block`, multiplied by `strong`.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], strong: f32) {
        if !self.plays() && [self.now, self.held].iter().flatten().all(|x| *x == 0.0) {
            return;
        }
        for to in block {
            // A later blow replaces what is left of an earlier one.
            let on = (0..MOST).filter(|&i| self.all[i].is_some_and(|one| one.at >= 0)).min_by_key(|&i| self.all[i].map_or(0, |one| one.at));
            if let Some(one) = on.and_then(|i| self.all[i].as_mut()) {
                if one.at == 0 {
                    one.from = self.now;
                }
                let [left, is] = one.of.at(one.at as f32);
                self.now = [0, 1].map(|hand| one.from[hand] * left + one.loud[hand] * is);
                (self.from, self.to, self.gone) = (self.now, [f32::NAN; 2], 0);
            } else {
                // The next blow determines where the drive has to be, and when.
                let next = self.all.iter().flatten().filter(|one| -one.at <= COCKS as i32).max_by_key(|one| one.at);
                let goes = next.map_or(self.held, |one| one.loud.map(|x| one.of.cocked() * x));
                if goes != self.to {
                    let time = if goes == [0.0; 2] { RELEASES } else { next.map_or(COCKS, |one| -one.at as u32) };
                    (self.from, self.to, self.gone, self.long) = (self.now, goes, 0, time.max(1));
                }
                self.gone = (self.gone + 1).min(self.long);
                let part = ease(self.gone as f32 / self.long as f32);
                self.now = [0, 1].map(|hand| self.from[hand] + (goes[hand] - self.from[hand]) * part);
            }
            *to = [to[0] + self.now[0] * strong, to[1] + self.now[1] * strong];
            for (i, one) in self.all.iter_mut().enumerate() {
                if let Some(is) = one {
                    is.at += 1;
                    if is.at >= is.of.long() || is.at > 0 && on.is_some_and(|on| on != i) {
                        *one = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::push::tests::{shell, ways};
    use super::*;

    /// The drive of the right hand for these blows (time of the strongest moment in ms, kind, level), held until `until` (ms).
    fn drive(blows: &[(usize, Blow, f32)], until: usize, long: usize) -> Vec<f32> {
        let (mut hammers, mut all) = (Hammers::new(), vec![[0.0f32; 2]; long * 48]);
        for (i, block) in all.chunks_mut(480).enumerate() {
            hammers.holds((i * 10 < until).then(|| (blows[0].1, [0.9 * blows[0].2, blows[0].2])));
            for &(at, of, loud) in blows.iter().filter(|blow| (i * 10..i * 10 + 10).contains(&(blow.0 - 10))) {
                hammers.put(of, ((at - i * 10) * 48) as i32, [0.9 * loud, loud]);
            }
            hammers.add(block, 1.0);
        }
        assert!(!hammers.plays() && all.as_flattened().iter().all(|x| x.abs() <= 1.0) && all[all.len() - 1] == [0.0; 2]);
        all.iter().map(|x| x[1]).collect()
    }

    fn top(of: &[f32], from: usize, to: usize) -> f32 {
        of[from..to].iter().copied().fold(f32::MIN, f32::max)
    }

    #[test]
    fn it_is_hard_and_over_at_once() {
        for (of, level, metal, long, back) in [(Blow::Light, 49.0, 45.0, 24, 8.0), (Blow::Heavy, 49.0, 44.4, 40, 11.7)] {
            let is = drive(&[(200, of, 1.0)], 200, 500);
            let (all, crisp) = (felt::levels(&is, 3), felt::crisp(&is, 3));
            let (before, on) = (top(&all, 0, 185), (190..260).filter(|&ms| all[ms] > 25.0).count());
            println!("{of:?}: {:.1} dB, {:.1} above 110 Hz, {before:.1} before it, above 25 dB for {on} ms, {:?} m/s2", top(&all, 185, 300), top(&crisp, 185, 300), ways(&shell(&is)));
            assert!((top(&all, 185, 300) - level).abs() < 0.6 && (top(&crisp, 185, 300) - metal).abs() < 0.6 && before < 8.0 && on <= long, "{of:?}");
            assert!((top(&all, 185, 300) - all[200]).abs() < 1.0, "the strongest moment is where it was scheduled");
            assert!((ways(&shell(&is))[0] - back).abs() < 0.6);
        }
    }

    /// The swinging blows: each has more force than the one before, and is over at once.
    #[test]
    fn a_swinging_blow_is_stronger_and_stops() {
        use super::super::push::tests::played;
        let of = |of: Blow| {
            let is = drive(&[(200, of, 1.0)], 200, 600);
            let (fine, moves) = (felt::levels(&is, 3), played(&is));
            let after = (194 * 48 + of.long() as usize + 96)..600 * 48;
            let [most, rest] = [0..moves.len(), after].map(|range| ways(&moves[range]).into_iter().fold(0.0, f64::max));
            let on = (185..400).filter(|&ms| fine[ms] > 25.0).count();
            println!("{of:?}: {most:.1} m/s2, {rest:.1} after it, {:.1} dB over 25 ms, above 25 dB for {on} ms", top(&felt::levels(&is, 25), 0, 600));
            assert!(top(&fine, 0, 185) < 8.0);
            (most, rest, on)
        };
        // Its strongest moment is where it is said to be, and leads backwards, into the hands.
        for blow in SWINGS {
            let moves = played(&drive(&[(200, blow, 1.0)], 200, 600));
            let at = (0..moves.len()).max_by(|&a, &b| moves[a].total_cmp(&moves[b])).unwrap() as f32 / 48.0;
            let [back, forth] = ways(&moves);
            println!("{blow:?}: {back:.1} m/s2 backwards at {:.1} ms, {forth:.1} forwards", at - 194.0);
            assert!(back > 0.98 * forth && (at - 200.0 - blow.swells() as f32 / 48.0).abs() < 1.0, "{blow:?}");
        }
        let dry = of(Blow::Heavy).0;
        let mut before = dry;
        for (blow, long) in SWINGS.into_iter().zip([34, 44, 55, 65, 75]) {
            let (most, rest, on) = of(blow);
            assert!(most > before + 0.4 && rest < 0.2 * most && on < long, "{blow:?}");
            before = most;
        }
        assert!(before > 1.6 * dry);
    }

    /// The drive moves to the end of its range and back without being felt.
    #[test]
    fn a_pull_without_a_shot_is_not_felt() {
        let mut hammers = Hammers::new();
        let mut all = vec![[0.0f32; 2]; 48 * 700];
        for (i, block) in all.chunks_mut(480).enumerate() {
            hammers.holds((10..35).contains(&i).then_some((Blow::Heavy, [1.0; 2])));
            hammers.add(block, 1.0);
        }
        let is: Vec<f32> = all.iter().map(|x| x[0]).collect();
        assert!(top(&felt::levels(&is, 3), 0, 700) < 8.0 && is[48 * 300] == -1.0 && is[is.len() - 1] == 0.0);
    }

    #[test]
    fn a_burst_consists_of_separate_blows() {
        let rounds: Vec<_> = (0..12).map(|n| (200 + n * 1000 / 134 * 10, Blow::Light, 0.85)).collect();
        let last = rounds[11].0;
        let is = felt::levels(&drive(&rounds, last, last + 300), 3);
        let on = is[200..last].iter().filter(|x| **x > 25.0).count() as f32 / (last - 200) as f32;
        println!("above 25 dB for {:.0}% of the time", 100.0 * on);
        assert!(on < 0.33);
        for pair in rounds.windows(2) {
            let (a, b) = (pair[0].0, pair[1].0);
            assert!((top(&is, b - 4, b + 8) - top(&is, 196, 208)).abs() < 1.0 && is[a + 24..b - 10].iter().all(|x| *x < 20.0));
        }
    }

    /// Two blows of one round: the drive is at the end of its range again before the second one.
    #[test]
    fn a_second_blow_has_its_full_force() {
        let is = felt::levels(&drive(&[(200, Blow::Light, 0.85), (231, Blow::Heavy, 1.0)], 200, 500), 3);
        let between = is[210..228].iter().copied().fold(f32::MAX, f32::min);
        println!("{:.1} dB, {between:.1}, {:.1}", top(&is, 190, 212), top(&is, 226, 260));
        assert!(top(&is, 190, 212) > 47.0 && between < 25.0 && top(&is, 226, 260) > 47.8);
    }
}
