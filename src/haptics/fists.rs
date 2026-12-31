//! Blows of the player's bare hands and feet, as detected by src/fists.rs. Strikes with a weapon are in melee.rs.
//!
//! A blow that lands is one short, dry event on the side of the hand or foot that strikes: a blunt knock into a person, and
//! otherwise a push towards the player (push.rs) with a click at its peak. The other hand receives the same at the same moment,
//! weaker. The material determines the weight of the push, the pitch of the click and what follows within 45 ms ([`FEELS`]); the
//! strength of the title's move determines the level ([`force`]). A blow that hits nothing has no effect.
//!
//! The title's own sound of a blow begins 45 to 110 ms after the strike and has the same level in both hands. It is muted
//! ([`muted`]), as it would be perceived as a second blow. The push does not wait for it, but is scheduled so that it is
//! felt when that sound is heard. In shared mode this is almost at once and compensates for the output latency.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use super::RING;
use super::grain::{self, Grains, Shape, Shape::*};
use super::heard::{Reader, What};
use super::rain::RATE;
use super::push::{Push, Pushes};

/// What a fist, a foot or a weapon hits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Met {
    /// A ped: its body, which yields, or its head, which does not.
    Body,
    Head,
    /// Stone, concrete and similar materials.
    Wall,
    Metal,
    /// Wood and all other hollow materials.
    Wood,
    Glass,
    /// Fabric, soil, foliage.
    Soft,
    /// A punching bag: heavy, and it gives way.
    Bag,
}
use Met::*;
pub(super) const MET: [Met; 8] = [Body, Head, Wall, Metal, Wood, Glass, Soft, Bag];

/// A blow that hits something.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Blow {
    pub met: Met,
    /// Whether it is hollow sheet metal, as the body of a vehicle.
    pub sheet: bool,
    /// Whether it is a kick, and whether it is made with the right hand or foot.
    pub foot: bool,
    pub right: bool,
    /// Strength of the title's move.
    pub hard: u8,
}

/// Effect of a strong blow ([`STRONG`]) at 100%, in the hand that strikes; 1 is the full range of the actuators.
struct Feels {
    push: (Push, f32),
    /// The click at the peak of the push: frequency (Hz) and level.
    click: (f32, f32),
    /// Grains after the peak: shape, frequency (Hz), level and delay (s).
    then: &'static [(Shape, f32, f32, f32)],
}
/// In the order of [`MET`]. Above the perception threshold (felt.rs) they have 41 dB, a person 47 dB, glass 40 dB, soft materials
/// 37.5 dB, and the bag 45.5 dB. The signal is over 45 ms after its peak at the latest.
const FEELS: [Feels; MET.len()] = [
    // A person: one blunt knock with the whole range of the actuators, without a push and an edge. A head is harder than the body.
    Feels { push: (Push::Heavy, 0.0), click: (0.0, 0.0), then: &[(Knock, 82.0, 0.925, AHEAD)] },
    Feels { push: (Push::Heavy, 0.0), click: (0.0, 0.0), then: &[(Knock, 92.0, 0.925, AHEAD), (Tick, 186.0, 0.23, AHEAD)] },
    // Hard: a click and a lower one.
    Feels { push: (Push::Sharp, 0.415), click: (252.0, 0.52), then: &[(Crisp, 122.0, 0.27, 0.009)] },
    // Rings with decreasing level.
    Feels {
        push: (Push::Sharp, 0.415),
        click: (244.0, 0.46),
        then: &[(Long, 232.0, 0.28, 0.005), (Long, 232.0, 0.196, 0.0145), (Long, 232.0, 0.137, 0.024), (Long, 232.0, 0.096, 0.0335)],
    },
    // Hollow: a delayed low pulse.
    Feels { push: (Push::Sharp, 0.42), click: (170.0, 0.33), then: &[(Round, 114.0, 0.25, 0.013)] },
    // Splinters at irregular intervals.
    Feels {
        push: (Push::Sharp, 0.38),
        click: (262.0, 0.48),
        then: &[(Crisp, 330.0, 0.29, 0.006), (Crisp, 290.0, 0.24, 0.014), (Crisp, 370.0, 0.20, 0.023), (Crisp, 310.0, 0.16, 0.033), (Crisp, 350.0, 0.12, 0.044)],
    },
    Feels { push: (Push::First, 0.31), click: (120.0, 0.06), then: &[] },
    // Leather over a heavy filling.
    Feels { push: (Push::Heavy, 0.68), click: (108.0, 0.42), then: &[] },
];
/// Such a knock: its level in the other hand (-6 dB), the lower limit of the factor of its level ([`force`]), and its delay after the
/// moment of the blow, at which it is the strongest (s).
const OTHER_OF_KNOCK: f32 = 0.55;
const LEAST_OF_KNOCK: f32 = 0.95;
const AHEAD: f32 = -0.0085;

/// Hollow sheet metal: it booms.
const SHEET: Feels = Feels { push: (Push::First, 0.435), click: (205.0, 0.31), then: &[(Long, 156.0, 0.25, 0.010), (Long, 150.0, 0.155, 0.025)] };

/// Factor of all levels.
const LEVEL: f32 = 1.0;
/// Level in the other hand (-9 dB).
const OTHER: f32 = 0.355;
/// Strength of the title's move for which the levels of [`FEELS`] apply: a kick has 50 to 70, a punch 10 to 40, a finishing
/// blow 200. The exponent by which the level grows with it, and the limits of that factor: -5 dB up to a strength of 15,
/// and +3 dB from 100 on.
const STRONG: f32 = 50.0;
const POWER: f32 = 0.48;
const LIMITS: [f32; 2] = [0.562, 1.413];
/// A lower strength does not describe the blow, as with a shove or a takedown. It is taken for the second value.
const LEAST: u8 = 10;
const UNKNOWN: f32 = 35.0;
/// Frequencies of a kick relative to those of a punch.
const KICK: f32 = 0.87;
/// Random variation of the levels and of the frequencies.
const UNLIKE: [f32; 2] = [0.06, 0.04];

/// Several objects hit within this time belong to the same blow (frames: 120 ms).
const ONCE: u64 = 5760;
/// Time from the strike to the title's sound of it (frames): the initial value of the average (65 ms), the weight of a new
/// one, and the range in which a sound counts (25 to 130 ms).
const LATE: f32 = 3120.0;
const FOLLOWS: f32 = 0.2;
const RANGE: [u64; 2] = [1200, 6240];
/// Peak of that sound after its start (frames: 8 ms).
const PEAK: u64 = 384;
/// Banks of the title's sounds of blows; and those of the parts of an object that is hit, such as the panels of a vehicle.
const BLOWS: [u32; 5] = [14, 436, 1483, 1627, 1631];
const PARTS: [u32; 5] = [45, 704, 885, 1603, 1640];
/// Time after a strike within which they belong to it (frames: 200 and 250 ms).
const SOUNDS: [u64; 2] = [9600, 12_000];

/// The last blow for the audio thread. 0: none; otherwise 1, the material, whether it is sheet metal, whether it is a kick
/// and whether it is made with the right limb, the strength, and from bit 16 on the position in the title's mix
/// (`Ring::got`).
static NEXT: AtomicU64 = AtomicU64::new(0);
/// Position of the last blow (0: none yet), and in the lowest bit whether an object was hit.
static LAST: AtomicU64 = AtomicU64::new(0);
/// Diagnostic builds: level of the last push, and the time from the strike to its peak (ms).
static GIVEN: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

impl Blow {
    fn pack(self, at: u64) -> u64 {
        1 | (self.met as u64) << 1 | u64::from(self.sheet) << 4 | u64::from(self.foot) << 5 | u64::from(self.right) << 6 | u64::from(self.hard) << 8 | at << 16
    }

    fn unpack(n: u64) -> Option<(Self, u64)> {
        let is = |bit: u32| n >> bit & 1 != 0;
        is(0).then(|| (Self { met: MET[(n >> 1 & 7) as usize], sheet: is(4), foot: is(5), right: is(6), hard: (n >> 8) as u8 }, n >> 16))
    }

    fn feels(self) -> &'static Feels {
        match self.met {
            Metal if self.sheet => &SHEET,
            met => &FEELS[met as usize],
        }
    }
}

/// Reports a blow. Called on the title's thread while the title processes the strike.
pub(crate) fn hits(blow: Blow) {
    let (at, before) = (RING.got().max(1), last());
    if before == 0 || at.saturating_sub(before) >= ONCE {
        LAST.store(at << 1 | u64::from(!matches!(blow.met, Body | Head)), Relaxed);
        NEXT.store(blow.pack(at), Release);
    }
}

/// Position of the last blow in the title's mix; 0: none yet.
pub(crate) fn last() -> u64 {
    LAST.load(Relaxed) >> 1
}

/// Whether a sound of the title that begins now belongs to the last blow, whose effect replaces it.
pub(super) fn muted(what: What) -> bool {
    let What::Bank(bank) = what else { return false };
    let (last, thing) = (last(), LAST.load(Relaxed) & 1 != 0);
    let since = RING.got().saturating_sub(last);
    last != 0 && (BLOWS.contains(&bank) && since < SOUNDS[0] || thing && PARTS.contains(&bank) && since < SOUNDS[1])
}

/// Diagnostic builds: the effect of the last blow, as text for the log.
pub(crate) fn given() -> String {
    let [push, after] = GIVEN.each_ref().map(|x| f32::from_bits(x.load(Relaxed)));
    format!("push {push:.2}, {after:.0} ms after the strike")
}

/// Factor of the levels for a move of this strength.
fn force(hard: u8) -> f32 {
    let hard = if hard < LEAST { UNKNOWN } else { f32::from(hard) };
    (hard / STRONG).powf(POWER).clamp(LIMITS[0], LIMITS[1])
}

/// Source of the effect, used on the audio thread.
pub(super) struct Fists {
    pushes: Pushes,
    grains: Grains,
    heard: Reader,
    /// A blow whose push has not been scheduled yet, and the position of the last one whose sound has not been heard yet
    /// (0: none).
    waits: Option<(Blow, u64)>,
    sounds: u64,
    /// Average time from a strike to the title's sound of it (frames).
    late: f32,
    /// For the log: number of punches and of kicks.
    came: [u32; 2],
}

impl Fists {
    pub(super) fn new(seed: u64) -> Self {
        // A blow from before the start of playback is discarded.
        NEXT.store(0, Relaxed);
        Self { pushes: Pushes::new(), grains: Grains::new(seed), heard: Reader::new(), waits: None, sounds: 0, late: LATE, came: [0; 2] }
    }

    /// Called before each block of `frames`, whose first one has the position `from` in the title's mix. `strong`: the
    /// configured strength; 1 is 100%, 0 is off.
    pub(super) fn hears(&mut self, from: u64, frames: usize, strong: f32) {
        if NEXT.load(Relaxed) != 0
            && let Some((blow, at)) = Blow::unpack(NEXT.swap(0, Acquire))
            && strong > 0.0
        {
            (self.waits, self.sounds) = (Some((blow, at)), at);
        }
        for sound in self.heard.by_ref() {
            if self.sounds != 0
                && (self.sounds + RANGE[0]..self.sounds + RANGE[1]).contains(&sound.at)
                && matches!(sound.what, What::Bank(bank) if BLOWS.contains(&bank))
            {
                self.late += FOLLOWS * ((sound.at - self.sounds) as f32 - self.late);
                self.sounds = 0;
            }
        }
        if let Some((blow, at)) = self.waits {
            let due = (at + self.late as u64 + PEAK).saturating_sub(super::scenes::sooner());
            let (after, lead) = (due.saturating_sub(from).min(1 << 20) as i32, blow.feels().push.0.lead());
            if after < lead + frames as i32 {
                self.waits = None;
                let after = after.max(lead);
                let push = self.begin(blow, after, strong);
                let late = (from + after as u64).saturating_sub(at) as f32 * 1000.0 / RATE;
                GIVEN.iter().zip([push, late]).for_each(|(to, x)| to.store(x.to_bits(), Relaxed));
            }
        }
    }

    /// Schedules the effect of a blow, with the peak of its push `after` frames after the start of the block. Returns the
    /// level of the push.
    fn begin(&mut self, blow: Blow, after: i32, strong: f32) -> f32 {
        let feels = blow.feels();
        let knocks = feels.push.1 == 0.0;
        let by = LEVEL * strong * if knocks { force(blow.hard).max(LEAST_OF_KNOCK) } else { force(blow.hard) } * self.grains.unlike(UNLIKE[0]);
        let pitch = if blow.foot { KICK } else { 1.0 };
        let side = grain::side(if knocks { OTHER_OF_KNOCK } else { OTHER }) * if blow.right { 1.0 } else { -1.0 };
        let (push, at) = (feels.push.1 * by, after as f32 / RATE);
        if !knocks {
            self.pushes.put(feels.push.0, after, grain::hands(side).map(|hand| hand * push));
            let hz = feels.click.0 * pitch * self.grains.unlike(UNLIKE[1]);
            // The first crest of the click coincides with the peak of the push.
            self.grains.click(at - 0.25 / hz, hz, feels.click.1 * by, side, true);
        }
        let mut top = push;
        for &(shape, hz, loud, delay) in feels.then {
            let (hz, loud) = (hz * pitch * self.grains.unlike(UNLIKE[1]), (loud * by * self.grains.unlike(UNLIKE[0])).min(1.0));
            self.grains.hit((at + delay).max(0.0), hz, shape, loud, side);
            top = top.max(loud);
        }
        self.came[usize::from(blow.foot)] += 1;
        top
    }

    /// Adds the effect to a part of the block. Returns its level in the near future (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        super::canopy::blend(&mut self.pushes, &mut self.grains, to)
    }

    /// Text for the log about the time since the last call. None: there was no blow.
    pub(super) fn told(&mut self) -> Option<String> {
        let [punches, kicks] = std::mem::take(&mut self.came);
        (punches + kicks > 0).then(|| format!("fists: {punches} punches, {kicks} kicks; the title's sound {:.0} ms after the strike", self.late * 1000.0 / RATE))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, LOUDER, felt, heard, kinds::Kind, latency};
    use super::*;

    /// Source numbers that no other test uses.
    const ID: u16 = 3340;
    /// Frames of the title's mixer by which the output lags behind it.
    const LAG: usize = 3;

    const PUNCH: Blow = Blow { met: Head, sheet: false, foot: false, right: true, hard: 50 };

    /// The title's mixer and the audio thread behind it, for exclusive use by one test.
    struct Pad {
        fists: Fists,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = super::super::tests::one();
            LAST.store(0, Relaxed);
            latency::reset(72.0);
            (0..400).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { fists: Fists::new(5), _one: one }
        }

        /// Runs for `frames` frames of the mixer, with these blows and these sounds of the title, each in the frame given.
        /// Returns the signal at the actuators.
        fn with(&mut self, frames: usize, strong: f32, blows: &[(usize, Blow)], sounds: &[(usize, u32)]) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..frames {
                blows.iter().filter(|b| b.0 == n).for_each(|b| hits(b.1));
                for (id, sound) in (ID..).zip(sounds).filter(|(_, s)| s.0 == n) {
                    heard::plays(id, What::Bank(sound.1), n as u32, [0.1; 2], RING.got(), || (Kind::Fights, 200.0));
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                self.fists.hears(RING.got() - (LAG * FRAME) as u64, FRAME, strong);
                let mut block = [[0.0; 2]; FRAME];
                block.chunks_mut(100).for_each(|piece| _ = self.fists.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all
        }

        /// The same for one blow at 100% and the title's sound of it 64 ms later.
        fn one(&mut self, blow: Blow) -> Vec<[f32; 2]> {
            self.with(60, 1.0, &[(0, blow)], &[(12, 436)])
        }
    }

    fn hand(of: &[[f32; 2]], i: usize) -> Vec<f32> {
        of.iter().map(|x| x[i]).collect()
    }

    /// Mean strength in the left and in the right hand (dB above the perception threshold), the time from the peak to the end
    /// of the signal (ms) and the pitch of the first 6 ms from the peak on, for several blows of the same kind.
    fn felt(pad: &mut Pad, blow: Blow) -> ([f32; 2], f32, f32) {
        const MANY: usize = 24;
        let (mut strong, mut long, mut pitch) = ([0.0; 2], 0.0f32, 0.0);
        for _ in 0..MANY {
            let of = pad.one(blow);
            let hands = [0, 1].map(|i| hand(&of, i));
            assert!(hands.iter().flatten().all(|x| x.abs() <= 1.0));
            let mine = &hands[usize::from(blow.right)];
            let peak = (0..mine.len()).max_by(|a, b| mine[*a].abs().total_cmp(&mine[*b].abs())).unwrap();
            long = long.max((mine.iter().rposition(|x| x.abs() > 0.02).unwrap() - peak) as f32 / 48.0);
            let part = &mine[peak - 48..peak + 240];
            pitch += RATE / std::f32::consts::TAU * part.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / part.iter().map(|x| x.abs()).sum::<f32>() / MANY as f32;
            (0..2).for_each(|i| strong[i] += felt::over(&hands[i]) / MANY as f32);
        }
        (strong, long, pitch)
    }

    #[test]
    fn a_blow_comes_through_as_it_is_reported() {
        let _pad = Pad::new();
        for (n, met) in MET.into_iter().enumerate() {
            let blow = Blow { met, sheet: n % 3 == 0, foot: n % 2 == 0, right: n % 4 < 2, hard: [0, 15, 50, 200, 255][n % 5] };
            assert_eq!(Blow::unpack(blow.pack(123_456_789_012)), Some((blow, 123_456_789_012)));
        }
        assert_eq!(Blow::unpack(0), None);
    }

    /// 47 to 48 dB for a blow to a ped, 43 dB for a light one to a bag, 37 to 41 dB for one to an object; less in the other hand; over 50 ms
    /// after the peak at the latest.
    #[test]
    fn each_material_has_its_own_blow_on_the_side_that_strikes() {
        let mut pad = Pad::new();
        for (met, hard, is) in [(Head, 15, 47.0), (Head, 50, 47.4), (Head, 200, 48.0), (Body, 15, 47.0), (Body, 50, 47.4), (Body, 200, 48.0), (Bag, 30, 43.4), (Wall, 50, 41.0), (Metal, 50, 41.0), (Wood, 50, 41.0), (Glass, 50, 40.0), (Soft, 50, 37.5)] {
            for (sheet, right) in [(false, true), (false, false), (true, true)] {
                let (strong, long, pitch) = felt(&mut pad, Blow { met, sheet, foot: false, right, hard });
                let [other, mine] = if right { strong } else { [strong[1], strong[0]] };
                println!("{met:?} {hard}{}: {mine:.1} dB, the other hand {other:.1} dB, {long:.0} ms, {pitch:.0} Hz", if sheet { ", sheet" } else { "" });
                assert!((mine - is).abs() < 0.8, "{met:?} {hard}: {mine:.1} dB");
                let less = if matches!(met, Head | Body) { 4.5..6.0 } else { 8.0..10.0 };
                assert!(less.contains(&(mine - other)) && long < 50.0, "{met:?} {hard}: {other:.1} dB in the other hand, {long:.0} ms");
            }
        }
    }

    /// A head is brighter than a body, and a kick is deeper than a punch. Both are short.
    #[test]
    fn a_head_is_brighter_than_a_body() {
        let mut pad = Pad::new();
        let [head, body] = [Head, Body].map(|met| felt(&mut pad, Blow { met, ..PUNCH }));
        assert!(head.2 > 1.1 * body.2 && head.1 < 25.0 && body.1 < 25.0, "{} {} Hz, {} {} ms", head.2, body.2, head.1, body.1);
        let [punch, kick] = [false, true].map(|foot| felt(&mut pad, Blow { met: Wall, foot, ..PUNCH }).2);
        assert!(kick < 0.95 * punch, "{punch} {kick} Hz");
    }

    #[test]
    fn a_stronger_move_is_a_stronger_blow() {
        let db = |hard| 20.0 * force(hard).log10();
        let all = [10, 15, 25, 40, 50, 70, 200].map(db);
        assert!(all.windows(2).all(|w| w[1] >= w[0]) && all[4] == 0.0, "{all:?}");
        assert!((all[1] + 5.0).abs() < 0.1 && (all[6] - 3.0).abs() < 0.1 && (-3.5..-2.5).contains(&all[2]), "{all:?}");
        // The strength is unknown.
        assert!([0, 4, 5].map(db).iter().all(|x| (-2.0..-1.0).contains(x)));
        // The strength in the menu.
        let mut pad = Pad::new();
        let [half, off] = [0.5, 0.0].map(|strong| pad.with(60, strong, &[(0, PUNCH)], &[]));
        assert!((felt::over(&hand(&half, 1)) - 41.4).abs() < 1.0);
        assert!(off.iter().all(|x| *x == [0.0; 2]) && pad.fists.told().as_deref() == Some("fists: 1 punches, 0 kicks; the title's sound 65 ms after the strike"));
    }

    /// Position of the peak after the strike (ms, as counted by the title's mixer).
    fn peak(of: &[[f32; 2]]) -> f32 {
        let at = (0..of.len()).max_by(|a, b| of[*a][1].abs().total_cmp(&of[*b][1].abs())).unwrap();
        (at as f32 - ((LAG - 1) * FRAME) as f32) / 48.0
    }

    /// With the latency of the shared mode the push begins almost at once; with that of the exclusive mode it peaks with the
    /// title's sound. The delay of that sound is measured.
    #[test]
    fn it_is_felt_as_the_titles_sound_is_heard() {
        const WALL: Blow = Blow { met: Wall, ..PUNCH };
        let mut pad = Pad::new();
        for (output, sound) in [(72.0, 12), (72.0, 16), (20.0, 12), (20.0, 16)] {
            latency::reset(output);
            (0..30).for_each(|_| _ = pad.with(60, 1.0, &[(0, WALL)], &[(sound, 436)]));
            let is = peak(&pad.with(60, 1.0, &[(0, WALL)], &[(sound, 436)]));
            let meant = sound as f32 * 256.0 / 48.0 + 8.0 - (output - 20.0f32).max(0.0);
            assert!((is - meant).abs() < 2.0, "{output}, {sound}: {is} ms, not {meant}");
        }
        // Without a sound of the title it comes at the same time.
        let is = peak(&pad.with(60, 1.0, &[(0, WALL)], &[]));
        assert!((is - 93.3).abs() < 2.0, "{is}");
    }

    /// Several objects hit at the same time are one blow; three blows a second are separate events.
    #[test]
    fn a_series_of_blows_stays_distinct() {
        let mut pad = Pad::new();
        let wall = Blow { met: Wall, ..PUNCH };
        pad.with(80, 1.0, &[(0, PUNCH), (0, wall), (4, wall), (12, PUNCH)], &[]);
        assert!(pad.fists.told().unwrap().starts_with("fists: 1 punches"));
        let left = Blow { right: false, foot: true, ..PUNCH };
        let of = pad.with(260, 1.0, &[(0, PUNCH), (62, left), (124, PUNCH), (186, PUNCH)], &[]);
        assert!(pad.fists.told().unwrap().starts_with("fists: 3 punches, 1 kicks"));
        let levels = felt::levels(&hand(&of, 1), 3);
        for n in 0..4 {
            let at = n * 331;
            let top = |from: usize, to: usize| levels[at + from..at + to].iter().copied().fold(f32::MIN, f32::max);
            assert!(top(0, 100) > 30.0 && top(120, 300) < 10.0, "{n}: {} and {} dB", top(0, 100), top(120, 300));
        }
    }

    /// The title's sound of the blow is muted, and with an object those of its parts; not the ones of other events.
    #[test]
    fn the_titles_sound_of_it_is_muted() {
        let _pad = Pad::new();
        let all = || [436, 14, 1483, 1627, 1631, 704, 885, 1603, 253, 433].map(|bank| muted(What::Bank(bank)));
        assert_eq!(all(), [false; 10], "without a blow");
        let later = |blow: Blow, frames: usize| {
            LAST.store(0, Relaxed);
            hits(blow);
            (0..frames).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            all()
        };
        let ped = [true, true, true, true, true, false, false, false, false, false];
        let thing = [true, true, true, true, true, true, true, true, false, false];
        assert_eq!([0, 12, 35].map(|n| later(PUNCH, n)), [ped; 3]);
        assert_eq!([0, 12, 35].map(|n| later(Blow { met: Metal, sheet: true, ..PUNCH }, n)), [thing; 3]);
        assert_eq!([PUNCH, Blow { met: Bag, ..PUNCH }].map(|blow| later(blow, 48)), [[false; 10]; 2]);
        assert!(!muted(What::Piece(436)));
    }
}
