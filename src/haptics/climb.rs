//! Haptics for the contacts of a climb, as detected by src/climb.rs. Each contact is a short, dry impact in the hand
//! that makes it; its composition depends on the surface:
//!
//! - Chain-link fence: a thin metallic impact, followed by 3 to 5 weaker, irregular rattles.
//! - Ladder, rail, pipe: a single firm metallic impact with a short ring.
//! - Wall: a dull impact for a hand; for a foot, an additional scrape of the sole.
//! - Wood: an impact with a second, lower one after 24 ms.
//! - Sheet metal: an impact with a low-frequency component close to the actuators' resonance.
//!
//! Each contact is felt in both hands, that of a hand 6 dB more strongly on its side. The level is about 34 dB above
//! the perception threshold: at 21 to 29 dB, or in one hand only, a contact is hardly noticeable during play. On a
//! chain-link fence there are two more events: a soft pulse when the player crosses the top, and a series of rattles
//! when they let go. No effect lasts longer than 0.13 s.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};

use super::grain::{Grains, Shape, Shape::*};
use super::rain::{RATE, mix};
use super::{LOUDER, RING};

/// Category of the climbed surface.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub(crate) enum On {
    /// Rigid material: stone, brick, plaster.
    #[default]
    Wall,
    /// Chain-link fence or wire mesh.
    Mesh,
    /// Rung, rail, pipe or grating.
    Bar,
    Wood,
    /// Hollow sheet metal: container, roof, vehicle body.
    Tin,
    /// Earth, plants, cloth.
    Soft,
}
use On::*;
const ALL: usize = 6;
const EACH: [On; ALL] = [Wall, Mesh, Bar, Wood, Tin, Soft];

/// Type of event: contact of a hand or foot, crossing the top, letting go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Does {
    LeftHand,
    RightHand,
    LeftFoot,
    RightFoot,
    Over,
    LetsGo,
}
use Does::*;
const DOES: [Does; 6] = [LeftHand, RightHand, LeftFoot, RightFoot, Over, LetsGo];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Hold {
    pub does: Does,
    pub on: On,
    /// Strength of the contact, 0 to 1.
    pub hard: f32,
}

/// Queue from the script to the audio thread, as for the steps (feet.rs): each entry is packed into one number, 0 is
/// empty.
static QUEUE: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static PUT: AtomicUsize = AtomicUsize::new(0);
/// Whether hand contacts are tracked, and the time of the last contact in frames of the ring (0: never).
static WATCHED: AtomicBool = AtomicBool::new(false);
static LAST: AtomicU64 = AtomicU64::new(0);

/// From the script. Dropped if the queue is full.
pub(crate) fn holds(hold: Hold) {
    let is = u64::from(hold.hard.clamp(0.0, 1.0).to_bits()) << 32 | (hold.on as u64) << 8 | (hold.does as u64) << 4 | 1;
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, is, Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
    LAST.store(RING.got().max(1), Relaxed);
}

pub(crate) fn watched(now: bool) {
    WATCHED.store(now, Relaxed);
}

/// Whether hand contacts are generated here. The title's clothing sound then no longer triggers a click (clicks.rs).
pub(super) fn has_hands() -> bool {
    WATCHED.load(Relaxed)
}

/// Whether a contact occurred within 0.6 s before `at` (frames). A push-off during that time comes from the climbed
/// surface and is already covered by the foot contact.
pub(super) fn hangs(at: u64) -> bool {
    const LATELY: u64 = 28_800;
    let last = LAST.load(Relaxed);
    has_hands() && last != 0 && at.saturating_add(LATELY / 4) >= last && at.saturating_sub(last) < LATELY
}

/// For tests: all queued entries in order.
#[cfg(test)]
pub(crate) fn taken() -> Vec<Hold> {
    let from = PUT.load(Relaxed);
    (0..QUEUE.len()).filter_map(|i| read(QUEUE[(from + i) % QUEUE.len()].swap(0, Acquire))).collect()
}

fn read(is: u64) -> Option<Hold> {
    let does = *DOES.get((is >> 4 & 15) as usize)?;
    (is != 0).then(|| Hold { does, on: EACH.get((is >> 8 & 15) as usize).copied().unwrap_or_default(), hard: f32::from_bits((is >> 32) as u32) })
}

/// One component: frequency (Hz), shape, level as a share of the actuators' range at 100%.
type Part = (f32, Shape, f32);

/// Composition of a contact: the initial impact, a second component of lower frequency with its delay (s), and up to
/// two further components, each with its delay (s).
struct Contact {
    crack: Part,
    weight: Part,
    late: f32,
    after: [(f32, Part); 2],
}
const NONE: (f32, Part) = (0.0, (100.0, Round, 0.0));

/// Hand and foot contact for each category, in the order of [`On`]. Measured level above the perception threshold: 33
/// to 34 dB for hands and 32 to 34 dB for feet; 29 and 28 dB on soft surfaces.
const CONTACTS: [[Contact; 2]; ALL] = [
    [
        Contact { crack: (126.0, Round, 0.24), weight: (74.0, Round, 0.20), late: 0.0050, after: [NONE; 2] },
        Contact { crack: (140.0, Round, 0.22), weight: (78.0, Round, 0.15), late: 0.0050, after: [NONE; 2] },
    ],
    [
        Contact { crack: (216.0, Crisp, 0.54), weight: (108.0, Crisp, 0.42), late: 0.0030, after: [NONE; 2] },
        Contact { crack: (196.0, Crisp, 0.37), weight: (104.0, Round, 0.25), late: 0.0035, after: [NONE; 2] },
    ],
    [
        Contact { crack: (188.0, Crisp, 0.44), weight: (92.0, Round, 0.24), late: 0.0035, after: [(0.0110, (236.0, Long, 0.18)), (0.0270, (228.0, Long, 0.10))] },
        Contact { crack: (172.0, Crisp, 0.36), weight: (86.0, Round, 0.22), late: 0.0040, after: [(0.0110, (222.0, Long, 0.12)), NONE] },
    ],
    [
        Contact { crack: (152.0, Round, 0.28), weight: (80.0, Round, 0.22), late: 0.0045, after: [(0.0240, (116.0, Round, 0.15)), NONE] },
        Contact { crack: (138.0, Round, 0.22), weight: (76.0, Round, 0.18), late: 0.0050, after: [(0.0240, (108.0, Round, 0.12)), NONE] },
    ],
    [
        Contact { crack: (204.0, Crisp, 0.38), weight: (64.0, Thud, 0.27), late: 0.0040, after: [(0.0120, (226.0, Long, 0.13)), NONE] },
        Contact { crack: (186.0, Crisp, 0.31), weight: (62.0, Thud, 0.24), late: 0.0045, after: [(0.0130, (212.0, Long, 0.09)), NONE] },
    ],
    [
        Contact { crack: (108.0, Round, 0.15), weight: (74.0, Round, 0.11), late: 0.0060, after: [NONE; 2] },
        Contact { crack: (102.0, Round, 0.13), weight: (72.0, Round, 0.10), late: 0.0060, after: [NONE; 2] },
    ],
];

/// Rattles of a chain-link fence: minimum and maximum number, period (s), minimum interval (s), frequency range (Hz),
/// level of the first one relative to the initial impact, level of the last one relative to the first.
const RATTLES: [usize; 2] = [3, 5];
const WHILE: [f32; 2] = [0.016, 0.115];
const APART: f32 = 0.013;
const HIGH: [f32; 2] = [198.0, 296.0];
const LEFT: f32 = 0.50;
const DIES: f32 = 0.60;
/// Scrape of the sole on a wall: number of components, interval (s), first and last frequency (Hz), level relative to
/// the foot contact.
const RUBS: usize = 4;
const RUB: f32 = 0.0125;
const SCRAPES: [f32; 2] = [206.0, 150.0];
const SCRAPE: f32 = 1.05;
/// Crossing the top of a chain-link fence: one soft pulse.
const GIVES: Part = (58.0, Long, 0.17);
/// Letting go of a chain-link fence: level of the first rattle, and number of rattles.
const FREE: f32 = 0.44;
const FREES: usize = 5;
/// Panning of a hand and of a foot contact towards its own side: the other hand is 6 and 2 dB weaker.
const SIDES: [f32; 2] = [0.62, 0.28];
/// Random variation of frequency and level per component.
const UNLIKE: f32 = 0.09;
const STRONGER: f32 = 0.20;
/// Level of the weakest contact of a hand and of a foot relative to the strongest: a hand on a low fence is 4 dB
/// weaker than one that carries the player.
const SOFTEST: [f32; 2] = [0.58, 0.85];
/// A series of contacts, as on a ladder: after this many, each at most the second value (s) after the one before, every
/// further one is weaker by the third value, down to the last one (level as a share).
const ROW: (u32, f32, f32, f32) = (6, 1.2, 0.09, 0.64);

/// Generator on the audio thread.
pub(super) struct Climb {
    grains: Grains,
    next: usize,
    /// Number of contacts in the current series, and time since the last one (s).
    row: u32,
    ago: f32,
    /// For the log: contacts per category, and the highest level.
    told: [u32; ALL],
    top: f32,
}

impl Climb {
    pub(super) fn new(seed: u64) -> Self {
        let mut climb = Self { grains: Grains::new(seed), next: 0, row: 0, ago: 9.0, told: [0; ALL], top: 0.0 };
        // Discards contacts that were queued while no output was active.
        while climb.next().is_some() {}
        climb
    }

    /// Takes the next entry from the queue, as in feet.rs.
    fn next(&mut self) -> Option<Hold> {
        let (at, is) = (0..QUEUE.len()).find_map(|i| {
            let at = (self.next + i) % QUEUE.len();
            let is = if QUEUE[at].load(Relaxed) != 0 { QUEUE[at].swap(0, Acquire) } else { 0 };
            (is != 0).then_some((at, is))
        })?;
        self.next = (at + 1) % QUEUE.len();
        read(is)
    }

    /// Before each block: starts the contacts queued since the last call. `share`: configured strength; 0: discarded.
    pub(super) fn turn(&mut self, share: f32) {
        while let Some(hold) = self.next() {
            if share > 0.0 {
                self.begin(&hold, share);
            }
        }
    }

    fn begin(&mut self, hold: &Hold, share: f32) {
        let hard = if hold.hard.is_finite() { hold.hard.clamp(0.0, 1.0) } else { 1.0 };
        let (many, pause, less, least) = ROW;
        self.row = if self.ago < pause { self.row + 1 } else { 1 };
        self.ago = 0.0;
        let row = (1.0 - less * self.row.saturating_sub(many) as f32).max(least);
        let softest = SOFTEST[usize::from(matches!(hold.does, LeftFoot | RightFoot))];
        let loud = share * mix([softest, 1.0], hard) * row * self.strong();
        let (foot, side) = match hold.does {
            LeftHand => (0, -SIDES[0]),
            RightHand => (0, SIDES[0]),
            LeftFoot => (1, -SIDES[1]),
            RightFoot => (1, SIDES[1]),
            Over => {
                let (hz, shape, strong) = GIVES;
                return self.one(0.0, (hz, shape, strong), loud, 0.0);
            }
            LetsGo => return self.rattles(FREES, [0.0, WHILE[1]], FREE * loud, None),
        };
        self.told[hold.on as usize] += 1;
        let of = &CONTACTS[hold.on as usize][foot];
        let [high, low] = [UNLIKE, 0.7 * UNLIKE].map(|by| self.grains.unlike(by));
        let part = |(hz, shape, strong): Part, by: f32| (hz * by, shape, strong * loud);
        self.top = self.top.max(of.crack.2.max(of.weight.2) * loud);
        self.grains.strike(0.0, part(of.crack, high), part(of.weight, low), of.late, side);
        for (then, what) in of.after {
            self.one(then, what, loud, side);
        }
        match hold.on {
            Mesh => {
                let many = RATTLES[0] + (self.grains.dice.roll() * (RATTLES[1] - RATTLES[0] + 1) as f32) as usize;
                self.rattles(many.min(RATTLES[1]), WHILE, LEFT * of.crack.2 * loud, Some(side));
            }
            // The sole slides briefly before it holds.
            Wall if foot == 1 => {
                let mut at = 0.0;
                for i in 0..RUBS {
                    at += RUB * self.grains.unlike(0.35);
                    let (i, way) = (i as f32 / (RUBS - 1) as f32, SCRAPE * of.crack.2);
                    // The level decreases over the scrape.
                    self.one(at, (mix(SCRAPES, i), Long, way * (1.0 - 0.5 * i)), loud, side);
                }
            }
            _ => {}
        }
    }

    /// `many` rattles at irregular intervals with decreasing level. `side`: panning; None: alternating.
    fn rattles(&mut self, many: usize, [from, to]: [f32; 2], loud: f32, side: Option<f32>) {
        let mut at = from;
        for i in 0..many {
            let part = i as f32 / (many.max(2) - 1) as f32;
            let hz = mix(HIGH, self.grains.dice.roll());
            let side = side.unwrap_or(if i % 2 == 0 { -0.7 } else { 0.7 });
            self.one(at, (hz, Crisp, loud * mix([1.0, DIES], part)), 1.0, side);
            // Random share of the remaining time for each remaining rattle.
            let left = ((to - at) / (many - i) as f32).max(APART);
            at += (left * (0.55 + 0.9 * self.grains.dice.roll())).max(APART);
        }
    }

    fn one(&mut self, after: f32, (hz, shape, strong): Part, loud: f32, side: f32) {
        let (hz, loud) = (hz * self.grains.unlike(UNLIKE), strong * loud * self.strong());
        self.top = self.top.max(loud);
        self.grains.hit(after, hz, shape, loud, side);
    }

    /// Random factor around 1.
    fn strong(&mut self) -> f32 {
        self.grains.unlike(STRONGER)
    }

    /// Adds the output to a part of the block. Returns the level of what is active or about to start (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.ago = (self.ago + to.len() as f32 / RATE).min(9.0);
        self.grains.add(to, 1.0 / LOUDER);
        self.grains.soon(super::order::AHEAD) / LOUDER
    }

    /// Log line for the period since the last call. None: no contacts.
    pub(super) fn told(&mut self) -> Option<String> {
        let (many, top) = (std::mem::take(&mut self.told), std::mem::take(&mut self.top));
        let each: Vec<_> = EACH.iter().zip(many).filter(|m| m.1 > 0).map(|(on, n)| format!("{on:?} {n}x")).collect();
        (!each.is_empty()).then(|| format!("climbs, what was held: {}, up to {top:.2}", each.join(", ")))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::felt;
    use super::*;

    /// Output of a sequence of contacts with their start times (s), as sent to the actuators.
    pub(crate) fn made(seed: u64, holds: &[(f32, Hold)], seconds: f32) -> Vec<[f32; 2]> {
        let mut climb = Climb { grains: Grains::new(seed), next: 0, row: 0, ago: 9.0, told: [0; ALL], top: 0.0 };
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (n, block) in all.chunks_mut(480).enumerate() {
            let now = n as f32 * 0.01;
            holds.iter().filter(|h| (now..now + 0.01).contains(&h.0)).for_each(|h| climb.begin(&h.1, 1.0));
            climb.add(block);
            block.iter_mut().for_each(|x| *x = x.map(|x| x * LOUDER));
        }
        assert!(climb.grains.rests(), "it is over");
        all
    }

    pub(crate) fn one(seed: u64, hold: Hold) -> Vec<[f32; 2]> {
        made(seed, &[(0.0, hold)], 0.4)
    }

    const fn hold(does: Does, on: On) -> Hold {
        Hold { does, on, hard: 0.8 }
    }

    fn seeds() -> impl Iterator<Item = u64> {
        (1..=40u64).map(|n| n.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn hand(of: &[[f32; 2]], side: usize) -> Vec<f32> {
        of.iter().map(|x| x[side]).collect()
    }

    /// Median level over 40 seeds, for the stronger and the weaker hand (dB above the perception threshold).
    fn strong(does: Does, on: On) -> [f32; 2] {
        let mut all: Vec<_> = seeds().map(|seed| { let of = one(seed, hold(does, on)); [0, 1].map(|side| felt::over(&hand(&of, side))) }).collect();
        all.sort_by(|a, b| a[0].max(a[1]).total_cmp(&b[0].max(b[1])));
        let [left, right] = all[all.len() / 2];
        [left.max(right), left.min(right)]
    }

    /// Single effects need 32 dB or more in both hands to be noticed during play.
    #[test]
    fn each_hold_is_noticed_and_none_is_a_blow() {
        for on in EACH {
            let [[hand, far], [foot, both]] = [LeftHand, LeftFoot].map(|does| strong(does, on));
            println!("{on:?}: a hand {hand:.1} dB, the other one {far:.1}; a foot {foot:.1}, the other hand {both:.1}");
            let least = if on == Soft { 27.5 } else { 31.5 };
            assert!((least..35.5).contains(&hand) && (4.5..7.5).contains(&(hand - far)), "{on:?}: a hand {hand}, the other one {far}");
            assert!((least..34.5).contains(&foot) && foot < hand && both > foot - 4.0, "{on:?}: a foot {foot}, the other hand {both}");
        }
        // The strongest contacts remain within the range of the actuators at 100%.
        let peak = |on: On| seeds().flat_map(|seed| one(seed, Hold { does: LeftHand, on, hard: 1.0 })).fold(0.0f32, |top, x| top.max(x[0].abs()));
        println!("peaks: {:.2?}", EACH.map(peak));
        assert!(EACH.iter().all(|&on| peak(on) < 1.0));
        let [over, _] = strong(Over, Mesh);
        let [free, _] = strong(LetsGo, Mesh);
        assert!((28.0..32.0).contains(&over) && (28.0..32.0).contains(&free), "{over} {free}");
    }

    /// The rattles follow the initial impact at a lower level, vary between contacts, and end within 0.13 s.
    #[test]
    fn a_mesh_rattles_on() {
        let mut lasts = Vec::new();
        for seed in seeds() {
            let of = felt::levels(&hand(&one(seed, hold(RightHand, Mesh)), 1), 3);
            let most = |from: usize, to: usize| of[from..to].iter().fold(f32::MIN, |t, x| t.max(*x));
            let (clank, later) = (most(0, 14), most(40, 140));
            assert!((17.0..clank - 2.0).contains(&later), "{seed}: {later} after {clank}");
            // At least one rattle is separated from the impact by a gap.
            let last = (40..140).find(|&i| of[i] == later).unwrap();
            assert!(of[14..last].iter().any(|x| *x < later - 8.0) && most(140, of.len()) < 15.0, "{seed}");
            lasts.push(last);
        }
        lasts.sort();
        assert!(lasts[4] + 25 < lasts[35], "no two are alike: {lasts:?}");
        // On all other surfaces the contact ends within 85 ms.
        for on in [Wall, Bar, On::Wood, Tin, Soft] {
            for does in [LeftHand, LeftFoot] {
                let of = felt::levels(&hand(&one(7, hold(does, on)), 0), 3);
                assert!(of[85..].iter().all(|x| *x < 15.0), "{on:?} {does:?}");
            }
        }
    }

    /// On a ladder, the contacts after the first six become weaker by up to 4 dB. After a pause they have their full
    /// level again.
    #[test]
    fn a_long_series_becomes_weaker() {
        let rungs: Vec<_> = (0..14).map(|i| (0.5 * i as f32, hold([LeftHand, RightHand][i % 2], Bar))).chain([(9.0, hold(LeftHand, Bar))]).collect();
        let mut sums = [0.0f32; 15];
        for seed in seeds() {
            let of = made(seed, &rungs, 9.5);
            for (sum, (at, _)) in sums.iter_mut().zip(&rungs) {
                let from = (at * RATE) as usize;
                *sum += felt::best(&of[from..from + 9600]) / 40.0;
            }
        }
        println!("{sums:.1?}");
        assert!(sums[..6].iter().all(|l| (l - sums[0]).abs() < 0.8) && (3.0..5.0).contains(&(sums[0] - sums[12])) && (sums[14] - sums[0]).abs() < 0.8, "{sums:?}");
    }

    #[test]
    fn the_queue_applies_the_configured_strength() {
        let _one = super::super::tests::one();
        taken();
        let mut climb = Climb::new(3);
        let mut turn = |share: f32, all: &[Hold]| {
            all.iter().for_each(|h| holds(*h));
            climb.turn(share);
            let mut of = vec![[0.0; 2]; 19_200];
            let soon = climb.add(&mut of[..480]);
            of[480..].chunks_mut(480).for_each(|b| _ = climb.add(b));
            (of.iter().fold(0.0f32, |t, x| t.max(x[0].abs())) * LOUDER, soon * LOUDER, climb.told())
        };
        let (whole, soon, _) = turn(1.0, &[hold(LeftHand, Mesh)]);
        let (half, _, _) = turn(0.5, &[hold(LeftHand, Mesh)]);
        assert!(whole > 0.2 && soon > 0.1 && (0.3..0.7).contains(&(half / whole)), "{half} of {whole}, {soon}");
        let (_, _, told) = turn(1.0, &[hold(LeftHand, Mesh), hold(RightFoot, Mesh), hold(Over, Mesh), hold(LeftHand, Bar)]);
        assert!(told.as_deref().is_some_and(|t| t.starts_with("climbs, what was held: Mesh 2x, Bar 1x, up to 0.")), "{told:?}");
        assert_eq!(turn(0.0, &[hold(LeftHand, Bar), hold(LetsGo, Mesh)]), (0.0, 0.0, None));
        assert_eq!(turn(1.0, &[]), (0.0, 0.0, None), "none of them is left");
        // Every combination passes through the queue unchanged; an entry beyond its capacity is dropped.
        let all: Vec<_> = DOES.iter().flat_map(|does| EACH.map(|on| Hold { does: *does, on, hard: 0.25 })).collect();
        for some in all.chunks(8) {
            some.iter().chain((some.len() == 8).then_some(&hold(Over, Wall))).for_each(|h| holds(*h));
            assert_eq!(taken(), some);
        }
        assert_eq!(read(0), None);
    }

    /// While hand contacts are tracked, the click triggered by the title's clothing sound is suppressed, as is the
    /// push-off shortly after a contact.
    #[test]
    fn the_click_of_the_clothing_sound_is_suppressed() {
        let _one = super::super::tests::one();
        let at = |later: i64| (100_000 + later) as u64;
        LAST.store(0, Relaxed);
        assert_eq!([has_hands(), hangs(at(0))], [false, false]);
        holds(hold(LeftHand, Mesh));
        assert_eq!(LAST.load(Relaxed), RING.got().max(1));
        LAST.store(at(0), Relaxed);
        assert!(!hangs(at(0)), "they are not seen");
        watched(true);
        assert_eq!([has_hands(), hangs(at(-480)), hangs(at(9600)), hangs(at(48_000)), hangs(at(-48_000))], [true, true, true, false, false]);
        watched(false);
        taken();
        LAST.store(0, Relaxed);
    }
}
