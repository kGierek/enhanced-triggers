//! Weapon-specific effects (menu page "Weapon specials"): effect sequences on L2 and R2 that follow the operation of
//! the gun in hand, one per kind of gun.
//!
//! The other weapon options add a single effect each, such as a wall or a buzz. Here R2 simulates the gun's own
//! trigger:
//!
//! - The pull is a resistance up to the break. The break coincides with the shot, with every launcher (sear.rs).
//! - The recoil kick follows on R2, for some guns also on L2. A shotgun throws R2 all the way out: with the shot, and
//!   again as the player lets go of it.
//! - Then the mechanism of the gun: a closing slide on R2, the strokes of a pump or a bolt on L2.
//! - R2 stays free until it is released to the reset point. There it clicks, and the resistance is back, even while a pump
//!   or a bolt is still being operated.
//!
//! Further options apply to every gun, with or without an effect sequence: the last rounds of a magazine, a silencer, a
//! heartbeat while aiming through a scope, and hit feedback on L2. After a flashbang both triggers tremble for a
//! moment.
//!
//! The timing is taken from the title: the rounds as seen by the script (shot.rs); the gun's own timer, which shows
//! when the gun is ready again; reloading and the rounds left; and the title's haptic sounds of a pump and a bolt
//! (jolts.rs), so that triggers and grips are synchronous. Everything else is synthetic and kept weak.
//!
//! A gun without an effect sequence, or with the option off, keeps its other effects unchanged. Revolvers and thrown
//! weapons are excluded from all of this: their existing effects are kept as they are.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::haptics::strokes::By;
use crate::hits::Strike;
use crate::sear::{Did, Sear};
use crate::trigger::{self, Shot, Trigger, group};
use crate::vh::Api;

/// Indices of the options in [`trigger::Options::specials`]; each is 0 off, 1 light, 2 normal, 3 strong.
pub(crate) const SEMI: usize = 0;
pub(crate) const SHOTGUN: usize = 1;
pub(crate) const SNIPER: usize = 2;
/// Heartbeat on L2 while aiming through a scope.
pub(crate) const PULSE: usize = 3;
pub(crate) const AUTOMATIC: usize = 4;
pub(crate) const LAUNCHER: usize = 5;
/// The last rounds of a magazine, and the first pull after a reload: any gun, with or without an effect sequence.
pub(crate) const MAGAZINE: usize = 6;
/// Attenuated shots with a silencer: any gun, on or off only.
pub(crate) const SILENCER: usize = 7;
/// Hit feedback on L2, the effect of a round on the ped being aimed at: any gun.
pub(crate) const STRIKES: usize = 8;
/// Both triggers tremble after a flashbang, except with revolvers and thrown weapons.
pub(crate) const DAZED: usize = 9;
pub(crate) const HOW_MANY: usize = 10;

// ---- Pulses and sequences --------------------------------------------------

/// One pulse of a trigger's motor against the finger: delay after its event (ms), strength (1 to 8), duration (ms; 0:
/// no pulse), and `to`, the outermost zone to which it may push the trigger. A finger that presses firmly holds against
/// the motor's full force, a relaxed one yields. A push out to the reset point counts as a release, so only the kick of a
/// shotgun goes that far ([`Throw`]). `hz` above 0: a vibration at this frequency (Hz) instead of a push.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Beat {
    after: u16,
    hard: u8,
    lasts: u16,
    to: u8,
    hz: u8,
}

const fn beat(after: u16, hard: u8, lasts: u16) -> Beat {
    hit(after, hard, lasts, 0)
}
const fn hit(after: u16, hard: u8, lasts: u16, to: u8) -> Beat {
    Beat { after, hard, lasts, to, hz: 0 }
}
const fn shake(after: u16, hard: u8, lasts: u16, hz: u8) -> Beat {
    Beat { after, hard, lasts, to: 0, hz }
}
const REST: Beat = beat(0, 0, 0);

/// A sequence of pulses on one trigger.
type Score = [Beat; 4];

/// A sequence in progress.
#[derive(Clone, Copy, Debug)]
struct Play {
    since: Instant,
    score: Score,
    /// Speed of the gun's time relative to real time: in slow motion its mechanism is slower as well.
    pace: f32,
    /// The current pulse, identified by its delay, and its trigger effect. The effect is determined when the pulse
    /// begins and does not follow the finger.
    is: Option<(u16, Trigger)>,
}

impl Play {
    fn ms(&self, at: Instant) -> f32 {
        at.saturating_duration_since(self.since).as_secs_f32() * 1000.0 * self.pace
    }

    /// The pulse that is active at this time.
    fn now(&self, at: Instant) -> Option<Beat> {
        let ms = self.ms(at);
        self.score.into_iter().find(|b| b.lasts > 0 && (f32::from(b.after)..f32::from(b.after + b.lasts)).contains(&ms))
    }

    fn over(&self, at: Instant) -> bool {
        self.ms(at) >= self.score.iter().map(|b| f32::from(b.after + b.lasts)).fold(0.0, f32::max)
    }
}

/// Trigger characteristics of a kind of gun, at the level "normal".
struct Make {
    /// Resistance of R2 per zone (0 to 8) up to the break, which is behind the last zone above 0.
    pull: [u8; 8],
    /// R2 position (0 to 255) at which the title receives the pull. The title fires 65 to 105 ms later, so this
    /// position is before the end of the wall, but beyond the last position at which a finger rests without the
    /// intention to fire. Measured in slow pulls: in a wall over the zones 5 and 6 a finger rests at 139 and at 155 and
    /// breaks through from 189 on; at a wall in one zone it rests at 170 and breaks through from 177 on. For sniper
    /// rifles the position is behind the wall ([`Kind::sniper`]).
    told: u8,
    /// Reset point (R2 position, 0 to 255). Not close to 0, because in rapid pulls R2 is not released completely
    /// (measured: only to 74).
    catches: u8,
    /// Pulses of a round: on R2 the recoil kick and the mechanism; on L2 the recoil in the supporting hand.
    round: Score,
    left: Score,
    /// The click at the reset point.
    tick: Beat,
}

/// A pulse at the option's level. "Strong" also lengthens it, as most pulses already have the maximum strength.
fn push(b: Beat, level: u8) -> Beat {
    if b.lasts == 0 {
        return b;
    }
    // Consecutive vibrations adjoin each other, so their duration stays the same.
    let long = |lasts: u16| if b.hz > 0 { b.lasts } else { lasts };
    match level {
        1 => Beat { hard: trigger::as_strong(b.hard, 1), lasts: long((b.lasts * 4 / 5).max(12)), ..b },
        3 => Beat { hard: (b.hard + 2).min(8), lasts: long(b.lasts * 4 / 3), ..b },
        _ => b,
    }
}

/// A pulse attenuated by a silencer: half the strength, two thirds of the duration.
fn quiet(b: Beat) -> Beat {
    Beat { hard: trigger::as_strong(b.hard, 1), lasts: (b.lasts * 2 / 3).max(12).min(b.lasts), ..b }
}

/// Resistance of one zone of the pull at the option's level.
fn weight(s: u8, level: u8) -> u8 {
    match (s, level) {
        (0, _) => 0,
        (_, 1) => ((2 * s + 1) / 3).max(1),
        (_, 3) => (s + (s + 2) / 3).min(8),
        _ => s,
    }
}

// ---- The kinds of guns -----------------------------------------------------

/// The kinds of guns with an effect sequence.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Pistols: standard; compact; single-action, with a crisp break; the .50.
    Pistol,
    Pocket,
    Single,
    Heavy,
    /// Rifles that fire once per pull; the .22.
    Marksman,
    Small,
    /// Shotguns: pump-action; self-loading; break-action with one or two barrels.
    Pump,
    Loader,
    Barrels,
    /// Sniper rifles: bolt-action; the self-loading .50.
    Bolt,
    Anti,
    /// Automatic weapons: submachine guns, assault rifles, machine guns; an automatic shotgun.
    Smg,
    Assault,
    Machine,
    Repeats,
    /// Grenade launcher; rocket launcher; the speargun, driven by a tensioned band.
    Grenades,
    Rocket,
    Speargun,
}

/// Guns that differ from the others of their group, by weapon hash (names from Kerosene).
const ODD: [(u32, Kind); 19] = [
    (0x6370_1876, Kind::Single), // Duke 1922
    (0x29EB_8AE0, Kind::Heavy),  // Fairview Kalinga .50
    (0xA0F6_D6A7, Kind::Pocket), // Scorpio Nipper .38
    (0xE685_E32F, Kind::Marksman), // Hawk & Little Mediator
    (0xACBF_3E81, Kind::Marksman), // Hillinger M306
    (0xCF33_9C0D, Kind::Marksman), // Hillinger M306 TMR
    (0x7708_0F3E, Kind::Marksman), // Wortham W-14
    (0x5694_B416, Kind::Small),  // Wortham W-22
    (0x2E40_179C, Kind::Loader), // Girardi AZ1200
    (0xA4C5_1AAE, Kind::Loader), // Girardi Super400
    (0x218C_BD7D, Kind::Loader), // Girardi Verro
    (0x6EE1_85AC, Kind::Barrels), // Mason & Keen Longshot
    (0xDD26_FA33, Kind::Barrels), // Mason & Keen Shortstraw
    (0x3A7F_4DE1, Kind::Barrels), // Shrewsbury Drifter
    (0xF6A4_9C8C, Kind::Barrels), // Shrewsbury Hobo
    (0xF6F0_83A9, Kind::Anti),   // Fairview FF-50
    (0x6231_5124, Kind::Repeats), // Kozlov KVGA-12
    (0x7115_D13A, Kind::Grenades), // Deever Tech GLR40
    (trigger::BULLHEAD, Kind::Speargun),
];

impl Kind {
    /// Kind of the gun with this hash and group (the group used for R2, [`trigger::r2_group`]). `pumps`: whether the
    /// gun's timer has shown further strokes after the wait that follows a shot, if known. None: no effect sequence.
    fn of(group: u32, hash: u32, pumps: Option<bool>) -> Option<Self> {
        let odd = ODD.iter().find(|o| o.0 == hash).map(|o| o.1);
        match group {
            group::PISTOL => Some(odd.unwrap_or(Kind::Pistol)),
            group::SMG => Some(Kind::Smg),
            group::RIFLE => Some(odd.unwrap_or(Kind::Assault)),
            group::REPEATER => Some(odd.unwrap_or(Kind::Marksman)),
            group::MG | group::HEAVY => Some(Kind::Machine),
            group::LAUNCHER => Some(odd.unwrap_or(Kind::Rocket)),
            group::SHOTGUN => Some(match (odd, pumps) {
                (Some(odd @ (Kind::Barrels | Kind::Repeats)), _) => odd,
                (_, Some(true)) => Kind::Pump,
                (_, Some(false)) => Kind::Loader,
                (odd, None) => odd.unwrap_or(Kind::Pump),
            }),
            group::SNIPER => Some(odd.unwrap_or(Kind::Bolt)),
            _ => None,
        }
    }

    /// Index of the option that applies.
    fn special(self) -> usize {
        match self {
            Kind::Pistol | Kind::Pocket | Kind::Single | Kind::Heavy | Kind::Marksman | Kind::Small => SEMI,
            Kind::Pump | Kind::Loader | Kind::Barrels => SHOTGUN,
            Kind::Bolt | Kind::Anti => SNIPER,
            Kind::Smg | Kind::Assault | Kind::Machine | Kind::Repeats => AUTOMATIC,
            Kind::Grenades | Kind::Rocket | Kind::Speargun => LAUNCHER,
        }
    }

    /// Whether the slide or the bolt stays open after the last round.
    fn locks(self) -> bool {
        !matches!(self, Kind::Pump | Kind::Barrels | Kind::Bolt | Kind::Grenades | Kind::Rocket | Kind::Speargun)
    }

    fn fires_on(self) -> bool {
        self.special() == AUTOMATIC
    }

    /// Sniper rifles: the title receives the pull only behind the wall, and R2 is free from there on, before the round
    /// is fired. At the level "strong" the wall keeps its place, and the resistance behind it lasts until the shot.
    /// At the lower levels there must be no resistance behind the wall, neither until the shot nor afterwards: with one,
    /// the break is indistinct and the trigger feels elastic.
    fn sniper(self) -> bool {
        self.special() == SNIPER
    }

    /// Whether the next round is chambered by hand, which has an effect on L2.
    fn by_hand(self) -> bool {
        matches!(self, Kind::Pump | Kind::Bolt)
    }

    /// Time until the gun can fire again, for when its timer is not available (ms; measured: pistols 160, a pump-action
    /// shotgun 639, a sniper rifle 600).
    fn takes(self) -> u64 {
        match self {
            Kind::Pump | Kind::Bolt | Kind::Anti | Kind::Grenades | Kind::Rocket | Kind::Speargun => 640,
            Kind::Loader | Kind::Barrels | Kind::Repeats => 300,
            _ => 160,
        }
    }

    fn make(self) -> Make {
        const NONE: Score = [REST; 4];
        const fn one(b: Beat) -> Score {
            [b, REST, REST, REST]
        }
        let make = |pull: [u8; 8], [told, catches]: [u8; 2], round: Score, left: Score, tick: Beat| Make { pull, told, catches, round, left, tick };
        match self {
            // Free, then a light take-up, then the wall. The recoil kick, then the closing slide.
            Kind::Pistol => make([0, 0, 1, 1, 1, 5, 5, 0], [164, 134], [hit(0, 8, 36, 7), hit(78, 6, 22, 8), REST, REST], NONE, beat(0, 6, 22)),
            // Compact: the resistance increases over the pull, as with a revolver.
            Kind::Pocket => make([0, 2, 2, 3, 3, 4, 4, 0], [164, 84], [hit(0, 7, 28, 8), hit(62, 5, 18, 8), REST, REST], NONE, beat(0, 5, 20)),
            // No take-up, then a thin, hard wall; the reset point is just in front of it.
            Kind::Single => make([0, 0, 0, 0, 0, 6, 0, 0], [148, 124], [hit(0, 8, 46, 6), hit(92, 7, 22, 8), REST, REST], NONE, beat(0, 6, 20)),
            Kind::Heavy => make([0, 1, 1, 2, 2, 7, 7, 0], [164, 120], [hit(0, 8, 66, 5), hit(130, 8, 28, 8), REST, REST], one(beat(0, 5, 40)), beat(0, 6, 24)),
            Kind::Marksman => make([0, 0, 1, 1, 1, 6, 6, 0], [164, 134], [hit(0, 8, 50, 6), hit(98, 6, 22, 8), REST, REST], one(beat(0, 4, 36)), beat(0, 6, 22)),
            Kind::Small => make([0, 0, 0, 1, 1, 3, 3, 0], [164, 134], [hit(0, 6, 22, 8), hit(56, 4, 16, 8), REST, REST], NONE, beat(0, 5, 18)),
            // Heavy from the start and over the whole pull. The kicks throw R2 all the way out.
            Kind::Pump => make([1, 3, 5, 6, 7, 7, 7, 0], [166, 100], one(beat(0, 8, 110)), one(beat(0, 7, 60)), beat(0, 6, 24)),
            Kind::Loader => make([0, 2, 3, 4, 5, 6, 6, 0], [166, 100], [beat(0, 8, 90), hit(150, 7, 28, 7), REST, REST], one(beat(0, 6, 52)), beat(0, 6, 24)),
            Kind::Barrels => make([1, 3, 5, 7, 7, 7, 7, 0], [166, 100], one(beat(0, 8, 120)), one(beat(0, 8, 70)), beat(0, 6, 24)),
            // A light take-up, then a thin, hard wall against which the finger rests.
            Kind::Bolt => make([0, 0, 0, 1, 1, 1, 7, 0], [201, 100], one(hit(0, 8, 80, 4)), one(beat(0, 7, 60)), beat(0, 5, 22)),
            Kind::Anti => make([0, 0, 1, 2, 2, 2, 8, 0], [201, 100], [hit(0, 8, 115, 4), hit(215, 8, 36, 7), REST, REST], one(beat(0, 8, 90)), beat(0, 6, 26)),
            // A short pull, as the trigger is meant to be held, with the wall of a rifle. For automatic weapons, the pulses here are those
            // of the first round; `Kind::burst` has the following ones.
            Kind::Smg => make([0, 2, 3, 4, 4, 0, 0, 0], [122, 84], one(hit(0, 8, 30, 7)), NONE, beat(0, 5, 20)),
            Kind::Assault => make([0, 0, 1, 1, 1, 4, 4, 0], [164, 126], one(hit(0, 8, 44, 5)), one(beat(0, 5, 34)), beat(0, 6, 22)),
            // The hardest wall of all guns; then kicks that alternate between R2 and L2.
            Kind::Machine => make([2, 3, 4, 5, 6, 7, 8, 0], [166, 100], one(hit(0, 8, 50, 5)), one(beat(54, 5, 30)), beat(0, 7, 26)),
            Kind::Repeats => make([0, 2, 3, 4, 5, 6, 6, 0], [166, 100], one(hit(0, 8, 64, 4)), one(beat(0, 6, 46)), beat(0, 6, 24)),
            // The striker, the kick of the launch, then a weak pulse of the empty tube.
            Kind::Grenades => make([1, 2, 3, 4, 5, 6, 6, 0], [166, 100], [hit(0, 5, 20, 8), hit(34, 8, 58, 4), hit(130, 4, 50, 8), REST], one(beat(34, 7, 50)), beat(0, 6, 24)),
            // The longest and heaviest pull. After the shot R2 is free for 45 ms, then a long push, then a decaying
            // vibration while the rocket flies away.
            Kind::Rocket => make(
                [2, 3, 4, 5, 6, 7, 8, 8], [196, 100],
                [hit(45, 8, 150, 4), shake(205, 6, 130, 26), shake(335, 4, 150, 24), shake(485, 2, 170, 22)],
                [beat(45, 8, 110), shake(205, 6, 130, 26), shake(335, 4, 150, 24), shake(485, 2, 170, 22)],
                beat(0, 6, 26),
            ),
            // A tensioned band: the resistance increases over the whole pull. It snaps, and rebounds once.
            Kind::Speargun => make([1, 2, 3, 4, 5, 6, 7, 0], [166, 100], [hit(0, 8, 34, 5), hit(74, 4, 18, 8), REST, REST], one(beat(0, 5, 40)), beat(0, 6, 24)),
        }
    }

    /// Pulses of the `row`th round (from 1 on) of a pull with an automatic weapon, on R2 and on L2. The first round has
    /// the strongest kick; the following ones are weaker and vary from round to round. With an automatic shotgun all
    /// rounds are the same.
    fn burst(self, row: u32) -> (Score, Score) {
        let turn = |of: [u8; 5]| of[row as usize % 5];
        let one = |b: Beat| [b, REST, REST, REST];
        match self {
            _ if row <= 1 => (self.make().round, self.make().left),
            // The light bolt of a small gun: short taps against a finger that rests on a spring ([`SPRING`]).
            Kind::Smg => (one(hit(0, turn([8, 7, 8, 7, 8]), turn([20, 18, 20, 18, 19]).into(), 8)), one(REST)),
            // At or close to the controller's maximum strength, for 33 to 44 ms: the strongest kicks that still leave a
            // pause before the next round.
            Kind::Assault if row == 2 => (one(hit(0, 8, 40, 6)), one(REST)),
            Kind::Assault => (one(hit(0, turn([8, 8, 7, 8, 7]), turn([36, 33, 38, 35, 38]).into(), turn([6, 7, 6, 7, 7]))), one(if row % 3 == 0 { beat(0, 3, 22) } else { REST })),
            Kind::Machine if row == 2 => (one(hit(0, 8, 44, 5)), one(beat(54, 5, 28))),
            Kind::Machine => (one(hit(0, 8, turn([42, 37, 42, 39, 43]).into(), turn([5, 6, 5, 6, 6]))), one(beat(54, turn([5, 4, 5, 4, 4]), 28))),
            _ => (self.make().round, self.make().left),
        }
    }
}

/// Resistance of R2 between the rounds of a submachine gun: from this zone on, with this strength.
const SPRING: (u8, u8) = (3, 2);

/// Pull for the second barrel. Its trigger is behind the first one, which is free after its shot: the wall comes later
/// and is harder.
const SECOND: [u8; 8] = [0, 0, 0, 0, 3, 8, 8, 0];

/// Pulses on L2 for the strokes of a pump and of a bolt, back and forward. The lock of a bolt is felt in the right hand, and
/// as the click of R2 when the gun is ready.
const PUMP: [Beat; 2] = [beat(0, 5, 60), beat(0, 8, 42)];
const BOLT: [Beat; 2] = [beat(0, 4, 26), beat(0, 6, 46)];
/// Duration of a stroke of the pump by the gun's own timer (ms).
const STROKE: u16 = 55;

// ---- The gun's own timer ---------------------------------------------------

/// Offsets in the title's object of the weapon in hand, build 1.0.2.1 (the same as in the companion mod Berserk): the
/// interval between two shots (s), and the pointer to the timer. In the timer, three values (s): the time in the
/// current state, the time since the gun became ready (0: not ready), and the time spent waiting.
const GAP: usize = 0x11AC;
const TIMER: usize = 0x780;
const TIMES: usize = 0x30;

/// State of the gun in hand, as read from its timer.
#[derive(Clone, Copy, Debug)]
struct Says {
    at: Instant,
    hash: u32,
    ready: bool,
    times: [f32; 3],
    /// Number of waits since the gun was last ready: one after each shot; a pump adds two, its strokes back and
    /// forward.
    waits: u8,
    /// Whether the gun has a pump, once its shots have shown it; and the number of consecutive shots without a stroke.
    /// One such shot is not conclusive, as there is no stroke after the last shell.
    pumps: Option<bool>,
    plain: u8,
}

impl Says {
    fn new(at: Instant, hash: u32, times: [f32; 3], pumps: Option<bool>) -> Self {
        Self { at, hash, ready: times[1] > 0.0, times, waits: 0, pumps, plain: 0 }
    }

    /// Processes the next frame of the same gun. `loads`: it is being reloaded, which also appears as a wait.
    fn step(&mut self, at: Instant, times: [f32; 3], loads: bool) {
        let ([then, ..], [now, ready, wait]) = (self.times, times);
        // When the gun fires, the time of its state restarts, and there has been no wait yet.
        let fires = ready > 0.0 && ready == now && wait == 0.0 && now < then;
        let is = ready > 0.0 && !fires;
        if fires || is {
            if self.waits > 1 && !loads {
                (self.pumps, self.plain) = (Some(true), 0);
            } else if self.waits == 1 && !loads {
                self.plain = self.plain.saturating_add(1);
                if self.plain >= 2 {
                    self.pumps = Some(false);
                }
            }
            self.waits = 0;
        } else if now < then || self.waits == 0 {
            self.waits = if loads { 0 } else { self.waits.saturating_add(1) };
        }
        (self.at, self.times, self.ready) = (at, times, is);
    }
}

static SAYS: Mutex<Option<Says>> = Mutex::new(None);
/// By weapon hash: whether the gun has a pump, for every gun whose shots have shown it.
static PUMPS: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());

/// Whether this mod's weapon effects and at least one weapon-specific option are enabled. Otherwise nothing is queried
/// or read.
fn chosen() -> bool {
    let o = crate::settings::options();
    o.guns && o.specials.iter().any(|&level| level > 0)
}

/// Called in the title's own frame, on its thread. `held`: address of the title's object of the weapon in hand.
pub(crate) fn works(held: usize, hash: u32) {
    if hash == 0 || !chosen() {
        return;
    }
    let times = || {
        let gap = crate::loader::peek::<f32>(held + GAP).filter(|gap| (0.02..5.0).contains(gap))?;
        let timer = crate::loader::peek::<usize>(held + TIMER)?;
        let times = crate::loader::peek::<[f32; 3]>(timer.checked_add(TIMES)?)?;
        // The wait can be negative: the companion mod Berserk sets such values.
        let sound = (0.0..3600.0).contains(&times[0]) && (0.0..3600.0).contains(&times[1]) && (-60.0..3600.0).contains(&times[2]) && gap > 0.0;
        sound.then_some(times)
    };
    let times = times();
    let mut says = SAYS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(times) = times else {
        *says = None;
        return;
    };
    let at = Instant::now();
    let mut all = PUMPS.lock().unwrap_or_else(|e| e.into_inner());
    let known = all.iter().position(|p| p.0 == hash);
    let says = match says.as_mut().filter(|s| s.hash == hash) {
        Some(says) => says,
        None => says.insert(Says::new(at, hash, times, known.map(|n| all[n].1))),
    };
    let was = says.pumps;
    says.step(at, times, crate::ammo::loading());
    if let Some(pumps) = says.pumps.filter(|_| says.pumps != was) {
        tracing::info!("weapon: {hash:#010x} {}", if pumps { "has a pump or a bolt that is worked after each shot" } else { "is ready after its shot without a stroke" });
        match known {
            Some(n) => all[n].1 = pumps,
            None => all.push((hash, pumps)),
        }
    }
}

// ---- The magazine, the silencer, the scope ---------------------------------

/// Natives, named as in ragetools' vi-natives: _GET_CURRENT_PED_WEAPON_GUID (ped, output location) and
/// GET_AMMO_IN_CLIP_BY_INVENTORY_UID (ped, output location, location of the GUID) return whether there is a value;
/// _IS_PED_CURRENT_WEAPON_SILENCED (ped); IS_FIRST_PERSON_AIM_CAM_ACTIVE.
const WHOSE: u64 = 0xC498_B5E2_4B6D_E1D7;
const IN_CLIP: u64 = 0x767F_0AE9_9870_FF7A;
const IS_SILENCED: u64 = 0x272E_FAD1_4226_3DCA;
const IS_SCOPED: u64 = 0xB491_3DED_09CE_CB3A;

/// The gun in hand has a silencer; the player aims through a scope.
static SILENCED: AtomicBool = AtomicBool::new(false);
static SCOPED: AtomicBool = AtomicBool::new(false);

/// Rounds in the magazine of the gun in hand, as reported by the title. The count is used only once it has proved
/// correct, that is, one lower after a round.
struct Clip {
    weapon: u32,
    left: u32,
    /// The count expected after the last round, and the number of frames in which the title has not reported it yet.
    due: Option<(u32, u8)>,
    right: u32,
    wrong: u32,
    /// Highest count seen, by weapon hash.
    whole: Vec<(u32, u32)>,
    /// Result for the gun in hand, if its count is reliable: weapon hash, rounds left, magazine size.
    now: Option<(u32, u32, u32)>,
}

static CLIP: Mutex<Clip> = Mutex::new(Clip::NEW);

impl Clip {
    const NEW: Self = Self { weapon: 0, left: 0, due: None, right: 0, wrong: 0, whole: Vec::new(), now: None };

    /// Processes one frame. `says`: the count that the title reports; `new`: a round is fired in this frame. The title
    /// may count that round a few frames later.
    fn step(&mut self, weapon: u32, says: u32, new: bool) {
        if weapon != self.weapon {
            (self.weapon, self.left, self.due) = (weapon, says, None);
        }
        if new {
            self.due = Some((self.left.saturating_sub(1), 0));
        }
        self.left = match &mut self.due {
            Some((due, frames)) if says > *due && *frames < 3 => {
                *frames += 1;
                *due
            }
            Some((due, _)) => {
                self.right += u32::from(says == *due);
                self.wrong += u32::from(says > *due);
                self.due = None;
                says
            }
            None => says,
        };
        let known = match self.whole.iter().position(|w| w.0 == weapon) {
            Some(n) => n,
            None => {
                self.whole.push((weapon, 0));
                self.whole.len() - 1
            }
        };
        let whole = &mut self.whole[known].1;
        *whole = (*whole).max(self.left);
        self.now = (self.right > 0 && self.right >= 4 * self.wrong).then_some((weapon, self.left, *whole));
    }
}

/// Rounds left in the gun in hand, and its magazine size; None: not known.
fn clip(weapon: u32) -> Option<(u32, u32)> {
    CLIP.lock().unwrap_or_else(|e| e.into_inner()).now.filter(|now| now.0 == weapon).map(|now| (now.1, now.2))
}

/// Number of rounds that count as the end of a magazine of this size: a fifth of it, 8 at most, and none for a magazine
/// of fewer than 5 rounds.
fn lasts(whole: u32) -> u32 {
    if whole < 5 { 0 } else { (whole / 5).min(8) }
}

/// Output buffer for the title's natives. Larger than any of their known outputs, as a precaution.
#[repr(align(16))]
struct Put([u64; 32]);

/// Called by the script, every frame with a gun in hand, before the round is passed to shot.rs. `player`: the player's
/// ped; `new`: a round is fired in this frame.
pub(crate) fn poll(api: &Api, player: [u64; 2], weapon: u32, new: bool) {
    let o = crate::settings::options();
    let is = |wanted: bool, id: u64, args: &[u64]| wanted && o.guns && api.has(id) && api.ask(id, args)[0] & 0xFF != 0;
    SILENCED.store(is(o.specials[SILENCER] > 0, IS_SILENCED, &player), Relaxed);
    SCOPED.store(is(o.specials[PULSE] > 0, IS_SCOPED, &[]), Relaxed);
    let kind = Kind::of(crate::title::r2_group(), weapon, None);
    let counts = kind.is_some() && o.specials[MAGAZINE] > 0 || kind == Some(Kind::Barrels) && o.specials[SHOTGUN] > 0;
    let mut clip = CLIP.lock().unwrap_or_else(|e| e.into_inner());
    if !chosen() || !counts && !TEST || ![WHOSE, IN_CLIP].iter().all(|&id| api.has(id)) {
        clip.now = None;
        return;
    }
    let (mut whose, mut many) = (Put([0; 32]), Put([0; 32]));
    let (to, count) = (&raw mut whose.0, &raw mut many.0);
    let is = api.ask(WHOSE, &[player[0], player[1], to as u64])[0] & 0xFF != 0 && api.ask(IN_CLIP, &[player[0], player[1], count as u64, to as u64])[0] & 0xFF != 0;
    // SAFETY: a buffer of this function, just above; written by the game.
    let now = unsafe { count.read_volatile() }[0] as u32;
    if TEST {
        asked(api, player, weapon, new, is, now);
    }
    if is && now <= 1000 && counts {
        clip.step(weapon, now, new);
    } else {
        clip.now = None;
    }
}

/// Diagnostic builds: logs what the title reports about the gun in hand: rounds left, silencer, scope, zoom and breath.
/// One line per round and per change, at most 400.
fn asked(api: &Api, player: [u64; 2], weapon: u32, new: bool, is: bool, many: u32) {
    static LAST: Mutex<(u32, u32, bool, u32, [i32; 4])> = Mutex::new((0, 0, false, 0, [0; 4]));
    let say = |id: u64, args: &[u64]| api.has(id).then(|| api.ask(id, args)[0]);
    let flag = |id: u64, args: &[u64]| say(id, args).map_or(-1, |v| i32::from(v & 0xFF != 0));
    let part = |id: u64, args: &[u64]| say(id, args).map(|v| f32::from_bits(v as u32));
    let breath = part(0x76C5_574A_88A5_E358, &player).zip(part(0x49EC_11AA_34BD_501D, &player)).map_or(-1, |(b, most)| (10.0 * b / most.max(0.01)) as i32 * 10);
    let more = [flag(0x272E_FAD1_4226_3DCA, &player), flag(0xB491_3DED_09CE_CB3A, &[]), part(0x026A_E368_7124_01DA, &[]).map_or(-1, |z| (4.0 * z) as i32 * 25), breath];
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 < 400 && (new || (last.1, last.2, last.3, last.4) != (weapon, is, many, more)) {
        *last = (last.0 + 1, weapon, is, many, more);
        let [silenced, scope, zoom, breath] = more;
        tracing::info!("TEST the title says of {weapon:#010x}: {} rounds in it{}; silenced {silenced}, through a scope {scope}, zoom {zoom}%, breath {breath}%", if is { many as i32 } else { -1 }, if new { " as one goes" } else { "" });
    }
}

// ---- The effect sequence ---------------------------------------------------

/// Input of one step: the options, the triggers and the state of the gun.
#[derive(Clone, Copy, Debug)]
struct Sees {
    hash: u32,
    kind: Kind,
    /// Level of the gun's effect sequence; 0: none, only the options that apply to every gun.
    level: u8,
    /// Levels of the magazine effect and of the heartbeat; and whether a silencer attenuates the shots.
    magazine: u8,
    pulse: u8,
    quiet: bool,
    /// Level of the hit feedback; and the last hit, with its number.
    strikes: u8,
    strike: Option<(u32, Strike)>,
    /// Positions of L2 and R2 (0 to 255), and the state of the simulated trigger.
    pulls: [u8; 2],
    did: Did,
    /// Whether the title receives R2 from the simulated trigger. Otherwise `place` is the R2 position at which the
    /// title fires, and `shot` the zones in which walls may end and pushes may begin.
    tells: bool,
    place: u8,
    shot: Shot,
    /// The title requests an effect on R2 for the gun, or the player aims.
    drawn: bool,
    /// Number of rounds fired so far, and the time since the last one.
    rounds: u32,
    ago: Option<Duration>,
    /// Whether the gun can fire, by its own timer (None: not available).
    ready: Option<bool>,
    loads: bool,
    /// Rounds left and magazine size, if known.
    clip: Option<(u32, u32)>,
    /// The gun has stopped although R2 is held: another mod limits it to bursts. And its rate of fire (rounds per
    /// second), if it is automatic.
    still: bool,
    rate: Option<u8>,
    /// The player aims through a scope; and in Focus, where the heart beats in the grips (haptics/heart.rs).
    scope: bool,
    focus: bool,
    /// With recoil in the grips, a round is counted when the grips play it, later than the title fires it. `ahead`: the
    /// title may have fired one more round already; `due`: the last round may still have to be played.
    ahead: bool,
    due: bool,
    /// The same for a gun that fires one round per pull; and the time since the title fired the last round.
    whole: bool,
    fired: Option<Duration>,
    /// Number of strokes of the pump or bolt detected from the title's haptic sounds; None: not available.
    strokes: Option<u32>,
    /// Current stroke of the pump by the gun's own timer: 1 back, 2 forward, 0 none.
    pumps: u8,
    /// Time from the detection of such a sound until the grips move with it, less the time that a trigger needs (ms).
    behind: u16,
    pace: u8,
}

/// The kick of a shotgun: it throws R2 all the way out with the round, and once more as the finger lets go of R2, unless R2
/// has been at rest since the round ([`LETS_GO`]). A push ends early as soon as R2 is at rest, where the wall is back for
/// the next pull, or as that pull begins. While R2 is held after the first push, there is no force.
#[derive(Clone)]
struct Throw {
    /// Beginning and end of the current push, or of the last one.
    from: Instant,
    until: Instant,
    /// Time within which the pulse of the slide may move R2.
    slide: std::ops::Range<Instant>,
    /// Highest position of R2 since the round, and its lowest one since it left that.
    most: u8,
    least: u8,
    /// The second push is due as soon as R2 leaves its highest position.
    due: bool,
    /// It may be the push that moves R2 out, which is no release for the title (sear.rs). Not if the finger had released R2
    /// before the round, or has withstood the push for [`HOLDS`]: then it moves R2 by itself.
    wins: bool,
}

/// The second push of a shotgun's kick, this long at most.
const LETS_GO: Beat = beat(0, 8, 130);
/// Movement of R2 (of 255) by which it has left its highest position, and by which it is being pulled again.
const LEAVES: u8 = 12;
const AGAIN: u8 = 6;
/// Below the first position R2 is at rest. Below the second one it is not the pulse of the slide that has moved R2, as that
/// acts from the zone 7 on.
const AT_REST: u8 = 12;
const SLIDES: u8 = 186;
/// Time for which a finger has held R2 against a push after which it is not pushed out any more: the motor needs up to 40 ms
/// to build up its force. And the time after a push for which R2 still moves with it.
const HOLDS: Duration = Duration::from_millis(45);
const YIELDS: Duration = Duration::from_millis(25);

/// Effects of the gun in hand on the triggers.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Tale {
    /// Effects on L2 and R2 that replace all others that a gun has there; None: the others stay.
    pub on: [Option<Trigger>; 2],
    /// For a gun without an effect sequence: the resistance of its pull in percent (0: unchanged), and whether a
    /// silencer halves the push of its rounds.
    pub pull: u8,
    pub quiet: bool,
}

struct Story {
    hash: u32,
    /// Time of the last step.
    last: Option<Instant>,
    rounds: u32,
    did: Did,
    /// The trigger is set: its wall is active.
    set: bool,
    /// When R2 was last let go.
    freed: Option<Instant>,
    ready: bool,
    /// Number of rounds in this pull, and whether the gun has stopped although R2 is held.
    row: u32,
    still: bool,
    /// The gun was being reloaded in the last step; and no round has been fired since the reload.
    loads: bool,
    fresh: bool,
    /// Number of strokes detected so far, of strokes since the last shot, and the last stroke by the gun's own timer.
    strokes: u32,
    nth: usize,
    pumped: u8,
    on: [Option<Play>; 2],
    throw: Option<Throw>,
    /// The pulse on R2 is meant for a trigger at rest and is cancelled as soon as R2 is pulled.
    lies: bool,
    /// Heartbeat: when it began to slow down, when the next beat is due, and its sequence on L2.
    heart: Option<(Instant, Instant)>,
    beats: Option<Play>,
    /// Number of the last hit processed, and its sequence on L2.
    struck: u32,
    strike: Option<Play>,
    /// Ticks of a hot barrel while it cools.
    cools: Option<Play>,
    dice: u32,
}

/// For the level "strong": the zone of the wall, and the positions at which the title receives the pull and at which
/// the trigger resets. The resistance must end only when the gun fires, but a finger passes even a resistance of 8 of 8
/// (measured: 1.35 of 255 per ms), and the title takes about 84 ms to fire. The wall therefore comes early, everything
/// behind it has the maximum resistance, and the title receives the pull as soon as the wall is overcome (a finger
/// rests against it at 105). R2 is then in the middle of the stiff part when the gun fires and the resistance ends.
const EARLY: usize = 3;
const EARLY_TOLD: u8 = 112;
const EARLY_CATCHES: u8 = 84;
/// For a sniper rifle at the level "strong": the title receives the pull 10 before the end of the wall.
const SNIPER_TOLD: u8 = 188;
/// Time the finger needs to move in once the resistance has ended (ms).
const GIVES: u16 = 26;
/// After a pause longer than this, a round counts as the first of a burst again.
const PAUSE: Duration = Duration::from_millis(450);
/// Time after which the push of a round is over, for a gun without an effect sequence (ms).
const PUSHED: u16 = 60;
/// Number of rounds in one pull from which on a machine gun counts as hot, at the levels "normal" and "strong": once R2
/// is released, it ticks while it cools, but only with the trigger at rest.
const HOT: u32 = 25;
const COOLS: Score = [beat(700, 4, 14), beat(1150, 4, 14), beat(1900, 3, 14), beat(3000, 3, 14)];

/// Factor by which the gun's own time is slower than real time.
fn slow(sees: &Sees) -> f32 {
    slower(sees.pace)
}

/// The same for the pace of a state ([`crate::feel::Now::pace`]).
pub(crate) fn slower(pace: u8) -> f32 {
    100.0 / f32::from(if pace == 0 { 100 } else { pace.clamp(30, 100) })
}

/// Real time of `ms` of the gun's own time.
fn real(ms: u16, sees: &Sees) -> Duration {
    Duration::from_secs_f64(f64::from(ms) * f64::from(slow(sees)) / 1000.0)
}

/// Current effect of a sequence on a trigger at the position `pull`. `from`: the first zone in which a push may begin.
fn plays(on: &mut Option<Play>, at: Instant, pull: u8, from: u8) -> Option<Trigger> {
    let play = on.as_mut()?;
    if play.over(at) {
        *on = None;
        return None;
    }
    let beat = play.now(at)?;
    if play.is.is_none_or(|(after, _)| after != beat.after) {
        play.is = Some((beat.after, against(beat, pull, from)));
    }
    play.is.map(|(_, on)| on)
}

impl Story {
    const NEW: Self = Self {
        hash: 0, last: None, rounds: 0, did: Did { broken: false, out: false, breaks: 0, catches: 0 }, set: true, freed: None, ready: true, row: 0, still: false, loads: false, fresh: false, strokes: 0, nth: 0,
        pumped: 0, on: [None; 2], throw: None, lies: false, heart: None, beats: None, struck: 0, strike: None, cools: None, dice: 1,
    };

    /// Varies `n` at random by up to `percent` percent, so that no two pulses are identical.
    fn about(&mut self, n: u16, percent: u32) -> u16 {
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let by = (self.dice >> 16) % (2 * percent + 1) + 100 - percent;
        (u32::from(n) * by / 100) as u16
    }

    /// Builds a sequence that starts now, at this level and with random variation of its delays and durations.
    fn score(&mut self, at: Instant, sees: &Sees, level: u8, score: &[Beat]) -> Play {
        let mut all = [REST; 4];
        for (to, &b) in all.iter_mut().zip(score) {
            let b = push(b, level);
            // Consecutive vibrations adjoin each other: no variation.
            *to = if b.hz > 0 { b } else { Beat { after: self.about(b.after, 7), lasts: self.about(b.lasts, 12), ..b } };
        }
        Play { since: at, score: all, pace: 1.0 / slow(sees), is: None }
    }

    fn play(&mut self, trigger: usize, at: Instant, sees: &Sees, level: u8, score: &[Beat]) {
        self.on[trigger] = Some(self.score(at, sees, level, score));
        self.lies &= trigger != 1;
    }

    /// Whether the resistance lasts until the gun fires ([`EARLY`]): only at the level "strong". The trigger then also
    /// holds while a pump or a bolt is still being operated. Not if the title receives R2 unchanged, as the gun then
    /// fires only once R2 has reached a certain position.
    fn waits(sees: &Sees) -> bool {
        sees.level > 2 && sees.tells
    }

    /// Break point and reset point of the gun's trigger.
    fn sear(sees: &Sees) -> Sear {
        if !sees.tells {
            return Sear { breaks: sees.place.max(40), catches: sees.place.max(40) - 14, tells: false };
        }
        let make = sees.kind.make();
        let [breaks, catches] = if !Self::waits(sees) {
            [make.told, make.catches]
        } else if sees.kind.sniper() {
            [SNIPER_TOLD, make.catches]
        } else {
            [EARLY_TOLD, EARLY_CATCHES]
        };
        Sear { breaks, catches, tells: true }
    }

    /// Current resistance of the pull in percent: lower with each of the last rounds of a magazine, and higher for the
    /// first round of the next one.
    fn heavy(&self, sees: &Sees) -> u8 {
        let level = usize::from(sees.magazine.min(3));
        match sees.clip.map(|(left, whole)| (left, lasts(whole))) {
            Some((left, low)) if (1..=low).contains(&left) => (100 - [0, 35, 55, 70][level] * (low + 1 - left) / low) as u8,
            // Not for guns that are reloaded after every shot or every second one.
            _ if self.fresh && !matches!(sees.kind, Kind::Barrels | Kind::Grenades | Kind::Rocket | Kind::Speargun) => [100, 115, 130, 150][level],
            _ => 100,
        }
    }

    /// The resistance of R2 up to the next shot.
    fn pull(&self, sees: &Sees) -> Trigger {
        let make = sees.kind.make();
        let pull = if sees.kind == Kind::Barrels && sees.clip.is_some_and(|clip| clip.0 == 1) { SECOND } else { make.pull };
        let zones = pull.iter().rposition(|&s| s > 0).map_or(0, |last| last + 1);
        // If the title receives R2 unchanged, the wall ends where the title fires, and the first zones are omitted if
        // they do not fit in front of it.
        let sooner = if sees.tells { 0 } else { zones.saturating_sub(usize::from(sees.shot.ends[crate::shot::ZONES])) };
        let heavy = self.heavy(sees);
        let own = |s: u8| part(weight(s, sees.level), heavy);
        if Self::waits(sees) && sees.kind.sniper() {
            // The gun's own pull, and the maximum resistance behind it.
            return Trigger::MultiFeedback(std::array::from_fn(|zone| if zone < zones { own(pull[zone]) } else { 8 }));
        }
        if Self::waits(sees) {
            // The gun's own first zones, its wall in zone `EARLY`, and the maximum resistance behind it.
            let wall = pull.iter().copied().max().unwrap_or(0);
            return Trigger::MultiFeedback(std::array::from_fn(|zone| if zone < EARLY { own(pull[zone].min(wall.saturating_sub(1))) } else if zone == EARLY { own(wall) } else { 8 }));
        }
        Trigger::MultiFeedback(std::array::from_fn(|zone| pull.get(zone + sooner).map_or(0, |&s| own(s))))
    }

    /// Heartbeat on L2 while aiming through a scope: fast and strong at first, then slower and weaker until it ends.
    fn pulse(&mut self, at: Instant, sees: &Sees) -> Option<Trigger> {
        if sees.pulse == 0 || !sees.scope || sees.loads {
            (self.heart, self.beats) = (None, None);
            return None;
        }
        let soon = at + Duration::from_millis(300);
        let (since, next) = *self.heart.get_or_insert((at, soon));
        if sees.focus {
            // One heartbeat at a time: in Focus it is in the grips. Afterwards this one continues with the rate and the
            // strength that it would have by then.
            (self.heart, self.beats) = (Some((since, soon)), None);
            return None;
        }
        if at >= next {
            let calm = at.saturating_duration_since(since).as_secs_f32();
            let hard = (5.0 * [0.0, 0.65, 1.0, 1.4][usize::from(sees.pulse.min(3))] * (-calm / 8.0).exp()).min(8.0);
            // From 100 beats per minute down to 58.
            let turn = 60_000.0 / (58.0 + 42.0 * (-calm / 6.0).exp());
            let beats = [beat(0, hard.round() as u8, 62), beat((0.3 * turn) as u16, (hard - 1.0).round() as u8, 46)];
            self.beats = if hard >= 1.5 { Some(self.score(at, sees, 2, &beats)) } else { None };
            self.heart = Some((since, at + Duration::from_secs_f32(turn * slow(sees) / 1000.0)));
        }
        plays(&mut self.beats, at, 255, 8)
    }

    /// Rounds that follow each other too fast to be perceived separately ([`trigger::KICKS_TO`]): the controller's
    /// vibration at the rate of fire, alternating between two amplitudes.
    fn hammers(&self, sees: &Sees, from: u8) -> Option<Trigger> {
        let rate = sees.rate.filter(|&rate| rate > trigger::KICKS_TO && sees.kind.fires_on())?;
        let on = self.row >= 2 && !sees.still && sees.ago.is_some_and(|ago| ago.as_secs_f32() < 2.4 / f32::from(rate) * slow(sees));
        let amplitude = trigger::as_strong(if self.row / 3 % 2 == 0 { 6 } else { 4 }, sees.level);
        // Limited to the last zones, so that the vibration does not gradually push R2 out.
        on.then(|| Trigger::Vibration { position: from.clamp(7, 8), amplitude, frequency: (f32::from(rate) / slow(sees)).round().max(1.0) as u8 })
    }

    /// A round is fired: starts its kick and the pulses of the mechanism.
    fn fires(&mut self, at: Instant, sees: &Sees) {
        (self.nth, self.pumped, self.ready, self.fresh, self.still) = (0, 0, false, false, false);
        self.row += 1;
        self.strokes = sees.strokes.unwrap_or(0);
        // Each shot raises the heart rate again.
        if let Some((calm, _)) = &mut self.heart {
            *calm = (*calm).max(at.checked_sub(Duration::from_secs(2)).unwrap_or(at));
        }
        let (left, low) = sees.clip.filter(|_| sees.magazine > 0).map_or((u32::MAX, 0), |(left, whole)| (left + u32::from(sees.ahead), lasts(whole)));
        let last = left == 0 && sees.kind.locks();
        // The mechanism stays open after the last round. A vibration instead of a single push, because with R2 fully
        // pressed only the beginning of a push is perceptible; for a sniper rifle a single push.
        let back = if sees.kind.sniper() { hit(22, 8, 28, 7) } else { shake(22, 8, 100, 30) };
        if sees.level == 0 {
            if last {
                self.play(1, at, sees, sees.magazine, &[Beat { after: PUSHED, ..back }]);
            }
            return;
        }
        let make = sees.kind.make();
        let (mut round, mut hand) = if sees.kind.fires_on() { sees.kind.burst(self.row) } else { (make.round, make.left) };
        if sees.quiet {
            for score in [&mut round, &mut hand] {
                score[0] = quiet(score[0]);
            }
        }
        let mut round = round.map(|b| push(b, sees.level));
        if sees.kind.fires_on() {
            // A pause between two rounds at any rate of fire; otherwise the kicks merge into one long push.
            let gap = 1000 / u16::from(sees.rate.unwrap_or(10).max(1));
            round[0].lasts = round[0].lasts.min((gap / 2).max(14));
            // The last rounds of a magazine rattle: each has a shortened kick and a second, weaker pulse.
            if (1..=low).contains(&left) && gap >= 55 {
                round[0].lasts = round[0].lasts.min(gap * 3 / 8);
                round[1] = push(hit(round[0].after + round[0].lasts + 12, 4 + (4 * (low - left) / low) as u8, 16, 8), sees.magazine);
            }
            if sees.rate.is_some_and(|rate| rate > trigger::KICKS_TO) && self.row > 1 {
                round = [REST; 4];
            }
        }
        let end = round[0].after + round[0].lasts;
        if last {
            round = [round[0], push(Beat { after: end + back.after, ..back }, sees.magazine), REST, REST];
        }
        // If R2 is still inside the wall, the kick waits until the finger has moved in: the resistance ends with the
        // shot. For a sniper rifle that is the case only at the level "strong", and at any position of R2.
        let inside = if sees.kind.sniper() { Self::waits(sees) } else { sees.did.broken && sees.pulls[1] < 240 };
        if self.set && inside && round[0].after == 0 {
            for b in round.iter_mut().chain(&mut hand).filter(|b| b.lasts > 0) {
                b.after += GIVES;
            }
        }
        // If R2 has been released already, the trigger stays set.
        self.set &= !sees.did.broken;
        self.play(0, at, sees, sees.level, &hand);
        // If the finger has let go since the title fired, R2 is left to the next pull.
        if sees.whole && self.freed.is_some_and(|freed| sees.fired.is_some_and(|ago| at.saturating_duration_since(freed) < ago)) {
            self.throw = None;
            return;
        }
        // The level has been applied above; 2 leaves the pulses unchanged.
        self.play(1, at, sees, 2, &round);
        if sees.kind.special() == SHOTGUN {
            let r2 = sees.pulls[1];
            let span = |beat: Beat| [beat.after, beat.after + beat.lasts].map(|ms| at + real(ms, sees));
            let [[from, until], [slides, stops]] = self.on[1].map_or([[at; 2]; 2], |play| [span(play.score[0]), span(play.score[1])]);
            self.throw = (r2 >= AT_REST).then_some(Throw { from, until, slide: slides..stops + YIELDS, most: r2, least: r2, due: true, wins: sees.did.broken });
            // With R2 at rest already, the kick is a knock, and the next pull has its wall at once.
            self.lies = r2 < AT_REST && left > 0;
        }
    }

    /// One step of a shotgun's kick ([`Throw`]): ends a push, or begins the second one. `free`: R2 has no wall, as the
    /// magazine is empty. Returns, while there is a push, whether it may be moving R2 out.
    fn throws(&mut self, at: Instant, sees: &Sees, free: bool) -> Option<bool> {
        let mut throw = self.throw.take().filter(|_| sees.level > 0 && !sees.loads)?;
        let (r2, on) = (sees.pulls[1], at < throw.until);
        if r2 < AT_REST {
            match &mut self.on[1] {
                // The push has not begun yet: it is a knock then.
                Some(play) if play.is.is_none() => self.lies = !free,
                // The pulse for the end of the magazine still follows.
                Some(play) if free => play.score[0].lasts = 0,
                play => *play = None,
            }
            return None;
        }
        // A pull that has begun before the push ends it only after the push has been felt.
        if self.set && r2 >= throw.least.saturating_add(AGAIN) && at >= throw.from + HOLDS {
            self.on[1] = None;
            return on.then_some(false);
        }
        // A finger that has yielded to the push may be coming back, or may be letting go meanwhile.
        let back = !on && throw.wins && at < throw.until + YIELDS;
        (throw.most, throw.least) = (if back { r2 } else { throw.most.max(r2) }, throw.least.min(r2));
        // If the title receives R2 unchanged, it has to register the release before R2 is pushed out.
        let top = if !sees.tells { Self::sear(sees).catches + 1 } else if throw.slide.contains(&at) { SLIDES } else { throw.most.saturating_sub(LEAVES) };
        if r2 >= top && !back {
            if !throw.due {
                (self.on[1], throw.until) = (None, at);
            }
            throw.due = true;
            if !self.set {
                throw.least = r2;
            }
            throw.wins &= at < throw.from + HOLDS;
        } else if r2 < top && !on && throw.due && !(free && self.on[1].is_some_and(|play| !play.over(at))) {
            let beat = push(if sees.quiet { quiet(LETS_GO) } else { LETS_GO }, sees.level);
            self.on[1] = Some(Play { since: at, score: [beat, REST, REST, REST], pace: 1.0 / slow(sees), is: None });
            self.lies = false;
            throw = Throw { from: at, until: at + real(beat.lasts, sees), slide: at..at, due: false, wins: false, ..throw };
        }
        let wins = (at < throw.until).then_some(throw.wins);
        self.throw = Some(throw);
        wins
    }

    /// One step, every few ms. Returns the effects on the triggers, the simulated trigger if the gun has an effect sequence,
    /// and during the kick of a shotgun whether it may be pushing the finger out ([`crate::sear::kicks`]).
    fn step(&mut self, at: Instant, sees: &Sees) -> (Tale, Option<Sear>, Option<bool>) {
        if sees.hash != self.hash {
            *self = Self { hash: sees.hash, rounds: sees.rounds, did: sees.did, set: !sees.did.broken, loads: sees.loads, strokes: sees.strokes.unwrap_or(0), struck: sees.strike.map_or(0, |s| s.0), dice: self.dice, ..Self::NEW };
        }
        // After an interruption of more than 250 ms, the heartbeat starts from the beginning, and a kick is over.
        if self.last.replace(at).is_none_or(|last| at.saturating_duration_since(last) > Duration::from_millis(250)) {
            (self.heart, self.throw) = (None, None);
        }
        let told = sees.level > 0;
        let make = sees.kind.make();
        if sees.did.breaks != self.did.breaks {
            self.row = 0;
            // Below the level "strong", the wall of a sniper rifle ends at the break. All other walls end with the shot
            // (`fires`).
            if sees.kind.sniper() {
                self.set = Self::waits(sees);
            }
        }
        if sees.did.catches != self.did.catches && self.row >= HOT && sees.kind == Kind::Machine && sees.level > 1 {
            self.cools = Some(self.score(at, sees, sees.level, &COOLS));
        }
        let caught = sees.did.catches != self.did.catches;
        if caught {
            self.freed = Some(at);
        }
        self.did = sees.did;
        if std::mem::replace(&mut self.loads, sees.loads) && !sees.loads {
            (self.fresh, self.row) = (true, 0);
        }
        // Rounds that were fired while there were no steps, for example from a vehicle, are skipped.
        if std::mem::replace(&mut self.rounds, sees.rounds) != sees.rounds && sees.ago.is_some_and(|ago| ago < Duration::from_millis(100)) {
            self.fires(at, sees);
        } else if sees.ago.is_none_or(|ago| ago.as_secs_f32() > PAUSE.as_secs_f32() * slow(sees)) {
            self.row = 0;
        }
        // The timer is used only from 60 ms after the last round on: by then the title has updated it.
        let long = sees.ago.is_none_or(|ago| ago.as_secs_f32() * 1000.0 >= sees.kind.takes() as f32 * slow(sees));
        let empty = sees.clip.is_some_and(|clip| clip.0 == 0);
        let ready = !sees.loads && !empty && match sees.ready {
            Some(ready) => ready && sees.ago.is_none_or(|ago| ago >= Duration::from_millis(60)),
            None => long,
        };
        if told {
            self.stroke(at, sees);
        }
        let was = std::mem::replace(&mut self.ready, ready);
        let lately = sees.ago.is_some_and(|ago| ago < Duration::from_secs(3));
        // The click also signals that a reload is complete, for guns without an effect sequence as well: there, the
        // level of the magazine option applies.
        let click = if told { sees.level } else { sees.magazine };
        let loose = sees.loads || empty;
        let released = !sees.did.broken || sees.did.out;
        if told && released && !loose && (!self.set || caught && !Self::waits(sees)) {
            // On release the trigger is set again at once, with its click, even while the pump or the bolt is still
            // being operated. So every pull has its resistance, however quickly the pulls follow each other. No click
            // where the resistance lasts until the shot (`waits`), as it has not ended, nor where a push of a shotgun is on
            // or due, which takes R2 beyond the reset point.
            self.set = true;
            if self.throw.as_ref().is_none_or(|throw| !throw.due && at >= throw.until) {
                self.throw = None;
                self.play(1, at, sees, sees.level, &[make.tick]);
            }
        } else if ready && !was && (self.set || !told) && click > 0 && (self.fresh || told && sees.kind.by_hand() && lately) && sees.pulls[1] < 12 && self.on[1].is_none() {
            // The gun is ready: a click, but only for a trigger at rest. Inside the wall it would push R2 out.
            self.play(1, at, sees, click, &[make.tick]);
            self.lies = true;
        }
        // The end of a burst while R2 is held: one click. Not with an empty magazine, which has its own effect.
        let still = sees.still && self.row > 0 && !empty && !sees.due;
        if std::mem::replace(&mut self.still, still) != still && still && told {
            self.play(1, at, sees, sees.level, &[hit(0, 6, 20, 8)]);
        }
        let thrown = self.throws(at, sees, loose);
        let sear = Self::sear(sees);
        // If the title receives R2 unchanged, a push must not move R2 back to the position at which the title fires.
        let from = if told && sees.tells || sees.pulls[1] <= sear.catches { 0 } else { sees.shot.push };
        if self.lies && sees.pulls[1] >= 12 {
            self.on[1] = None;
        }
        let played = plays(&mut self.on[1], at, sees.pulls[1], from);
        let r2 = if played.is_some() {
            played
        } else if !told {
            // R2 is free after the last round, once its push is over.
            (sees.magazine > 0 && empty && self.on[1].is_none() && sees.ago.is_none_or(|ago| ago > Duration::from_millis(110))).then_some(Trigger::Off)
        } else if !sees.drawn {
            None
        } else if let Some(on) = self.hammers(sees, from) {
            Some(on)
        } else if self.set && !loose {
            let cools = if sees.pulls[1] < 12 { plays(&mut self.cools, at, 0, 0) } else { None };
            cools.or_else(|| Some(self.pull(sees)))
        } else if sees.kind == Kind::Smg && self.row > 0 && !loose && sees.pulls[1] >= AT_REST {
            Some(Trigger::Feedback { position: SPRING.0, strength: trigger::as_strong(SPRING.1, sees.level) })
        } else {
            Some(Trigger::Off)
        };
        if let Some((n, strike)) = sees.strike.filter(|s| s.0 != self.struck) {
            self.struck = n;
            if sees.strikes > 0 {
                self.strike = Some(self.score(at, sees, sees.strikes, &struck(strike, sees.ago.map_or(0, |ago| ago.as_millis() as u64))));
            }
        }
        // While aiming, L2 is held at the end of its travel. Pulses act only in the last zones, so that they cannot
        // push it out and end the aim; there are none while L2 is moving. Priority: the hit feedback, then the pulses
        // of the gun, then the heartbeat.
        let l2 = match sees.pulls[0] {
            0..12 => plays(&mut self.strike, at, 0, 0).or_else(|| if told { plays(&mut self.on[0], at, 0, 0) } else { None }),
            205.. => {
                let gun = plays(&mut self.strike, at, 255, 8).or_else(|| if told { plays(&mut self.on[0], at, 255, 8) } else { None });
                gun.or_else(|| self.pulse(at, sees))
            }
            _ => None,
        };
        if sees.pulls[0] < 205 {
            self.heart = None;
        }
        let pull = if told { 0 } else { self.heavy(sees) };
        (Tale { on: [l2, r2], pull, quiet: !told && sees.quiet }, told.then_some(sear), thrown.filter(|_| told && sees.tells))
    }
}

impl Story {
    /// The strokes of a pump or a bolt, on L2: timed by the title's haptic sounds, otherwise by the gun's own timer.
    fn stroke(&mut self, at: Instant, sees: &Sees) {
        if !sees.kind.by_hand() || sees.loads {
            return;
        }
        let new = match sees.strokes {
            Some(strokes) => std::mem::replace(&mut self.strokes, strokes) != strokes,
            None => sees.pumps > self.pumped,
        };
        self.pumped = self.pumped.max(sees.pumps);
        if new {
            // The gun's own timer shows the beginning of a stroke, and the pulse belongs to its end. A sound is felt in the
            // grips later than a trigger could follow it.
            let after = if sees.strokes.is_none() { STROKE } else { sees.behind };
            if let Some(&beat) = if sees.kind == Kind::Pump { PUMP } else { BOLT }.get(self.nth) {
                self.play(0, at, sees, sees.level, &[Beat { after, ..beat }]);
            }
            self.nth += 1;
        }
    }
}

/// Hit feedback on L2: one tick for a hit, stronger with more damage; for a ped that falls, a pulse for the impact and
/// one for the fall to the ground; with a headshot the impact consists of two short pulses. `ago`: time since the round
/// (ms). The feedback begins 48 ms after the round at the earliest, so that it follows the recoil kick on R2.
fn struck(strike: Strike, ago: u64) -> Score {
    let after = 48u64.saturating_sub(ago) as u16;
    match strike {
        Strike::Hurts(part) => [hit(after, 3 + (part / 10).min(4), 18, 8), REST, REST, REST],
        Strike::Falls(false) => [hit(after, 8, 34, 8), hit(after + 160, 5, 46, 8), REST, REST],
        Strike::Falls(true) => [hit(after, 8, 16, 8), hit(after + 44, 8, 16, 8), hit(after + 210, 5, 46, 8), REST],
    }
}

/// `percent` percent of a zone's resistance, at least 1 where there is any.
fn part(s: u8, percent: u8) -> u8 {
    if s == 0 { 0 } else { ((u32::from(s) * u32::from(percent) + 50) / 100).clamp(1, 8) as u8 }
}

/// Trigger effect of a pulse at the position `pull`, from the zone `from` on. A trigger at rest cannot be pushed out
/// further: there the motor vibrates against it instead.
fn against(b: Beat, pull: u8, from: u8) -> Trigger {
    // If the trigger is not pulled that far, the push begins at its current zone.
    let to = b.to.min((u32::from(pull) * 9 / 255) as u8);
    if b.hz > 0 {
        return Trigger::Vibration { position: from.max(to), amplitude: b.hard, frequency: b.hz };
    }
    if pull < 12 {
        return Trigger::Vibration { position: 0, amplitude: (b.hard + 1).min(8), frequency: (500 / b.lasts.max(1)).clamp(9, 40) as u8 };
    }
    Trigger::Feedback { position: from.max(to), strength: b.hard }
}

static STORY: Mutex<Story> = Mutex::new(Story::NEW);
/// The simulated trigger for the gun in hand. It is used only while R2 has its effect ([`told`]).
static SEAR: Mutex<Option<Sear>> = Mutex::new(None);

/// With recoil in the grips, the kick of a gun on R2 is synchronized with it. Returns whether that applies to a gun that fires one round per
/// pull, and whether it applies to this one.
fn with_the_grips(now: &crate::feel::Now) -> (bool, bool) {
    let on = crate::haptics::recoil::on();
    (on && now.rate.is_none(), on)
}

/// Number of rounds so far and the time since the last one, as the triggers follow them.
pub(crate) fn rounds(now: &crate::feel::Now) -> (u32, Option<Duration>) {
    if with_the_grips(now).1 {
        crate::haptics::recoil::kicked().map_or((0, None), |(n, ago)| (n, Some(ago)))
    } else {
        (crate::shot::rounds(), crate::shot::last_round().map(|r| r.0))
    }
}

/// Current input for the gun in hand; None: no weapon-specific effect applies now.
fn sees(now: &crate::feel::Now) -> Option<Sees> {
    let o = crate::settings::options();
    if !o.guns || now.in_vehicle || now.paused || now.wheel || now.empty || o.specials.iter().all(|&level| level == 0) {
        return None;
    }
    let says = SAYS.lock().unwrap_or_else(|e| e.into_inner()).filter(|s| s.hash == now.hash && s.at.elapsed() < Duration::from_millis(400));
    let kind = Kind::of(trigger::r2_group(now.group, now.hash), now.hash, says.and_then(|s| s.pumps))?;
    let [level, magazine, pulse, strikes] = [kind.special(), MAGAZINE, PULSE, STRIKES].map(|n| o.specials[n]);
    let quiet = o.specials[SILENCER] > 0 && SILENCED.load(Relaxed);
    let aims = matches!(now.titles[0], Some(Trigger::MultiFeedback(_)));
    let scope = aims && (matches!(kind, Kind::Bolt | Kind::Anti) || SCOPED.load(Relaxed));
    if level == 0 && magazine == 0 && strikes == 0 && !quiet && !(pulse > 0 && scope) {
        return None;
    }
    let fired = crate::shot::last_round().map(|r| r.0);
    // A reading of the timer from before the last round is outdated.
    let fresh = |s: &Says| fired.is_none_or(|ago| s.at.elapsed() < ago);
    let (whole, hands) = with_the_grips(now);
    let (rounds, ago) = rounds(now);
    let since = |ms| hands && fired.is_some_and(|ago| ago < Duration::from_millis(ms));
    Some(Sees {
        hash: now.hash,
        kind,
        level,
        magazine,
        pulse,
        quiet,
        strikes,
        strike: crate::hits::strike(),
        pulls: now.pulls,
        did: crate::sear::did(),
        tells: crate::pad::layer_reads(500) && crate::sear::can_tell(),
        place: crate::shot::fires_at(),
        shot: now.shot,
        // The title requests no effect on R2 for the speargun.
        drawn: matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. })) || aims || now.hash == trigger::BULLHEAD,
        rounds,
        ago,
        ready: says.map(|s| s.ready && fresh(&s)),
        loads: now.loading,
        clip: clip(now.hash),
        still: now.still,
        rate: now.rate,
        scope,
        focus: crate::haptics::heart::focus_beats(),
        ahead: !whole && since(55),
        due: since(90),
        whole,
        fired,
        strokes: crate::jolts::strokes(),
        pumps: says.filter(fresh).map_or(0, |s| s.waits.saturating_sub(1)),
        behind: crate::jolts::behind(),
        pace: now.pace,
    })
}

/// Tremble of both triggers after a flashbang: for each, the end of the current vibration (ms), its amplitude and its
/// frequency (Hz).
struct Tremble {
    on: [(u64, u8, u8); 2],
    dice: u32,
}

static TREMBLE: Mutex<Tremble> = Mutex::new(Tremble::NEW);

impl Tremble {
    const NEW: Self = Self { on: [(0, 0, 0); 2], dice: 1 };

    /// One step at `ms`. `weak`: intensity, from 1 down to 0. The vibrations are irregular, independent for each
    /// trigger, and fade out.
    fn step(&mut self, ms: u64, weak: f32, level: u8) -> Option<[Trigger; 2]> {
        let most = weak * [0.0, 3.0, 4.5, 7.0][usize::from(level.min(3))];
        // Below this the vibration is not perceptible.
        if most < 1.5 {
            return None;
        }
        for (until, amplitude, hz) in &mut self.on {
            if ms >= *until {
                self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let roll = |bits: u32| (self.dice >> bits & 31) as f32 / 31.0;
                (*until, *amplitude, *hz) = (ms + 60 + (110.0 * roll(16)) as u64, (most * (0.55 + 0.45 * roll(21))).round().max(2.0) as u8, 6 + (6.0 * roll(26)) as u8);
            }
        }
        Some(self.on.map(|(_, amplitude, frequency)| Trigger::Vibration { position: 0, amplitude, frequency }))
    }
}

/// Whether the tremble after a flashbang is enabled.
pub(crate) fn dazes() -> bool {
    let o = crate::settings::options();
    o.guns && o.specials[DAZED] > 0
}

/// Adds the tremble after a flashbang. It replaces walls and free triggers, but not the pulses of the gun itself, so
/// that shots stay perceptible.
fn over(tale: Tale, shakes: Option<[Trigger; 2]>, kick: bool) -> Tale {
    let Some(shakes) = shakes else { return tale };
    let does = |i: usize| i == 1 && kick || matches!(tale.on[i], Some(Trigger::Feedback { .. } | Trigger::Vibration { .. }));
    Tale { on: std::array::from_fn(|i| if does(i) { tale.on[i] } else { Some(shakes[i]) }), ..tale }
}

/// Called every few ms by the thread that sends to the controller: the effects of the gun in hand, and the tremble
/// after a flashbang.
pub(crate) fn tell(at: Instant, now: &crate::feel::Now) -> Tale {
    let tale = story(at, now);
    if !dazes() || now.in_vehicle || now.paused || now.wheel || matches!(now.group, group::REVOLVER | group::THROWN) {
        return tale;
    }
    // SAFETY: only reads the clock.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let shakes = TREMBLE.lock().unwrap_or_else(|e| e.into_inner()).step(ms, crate::dazed::weak(ms), crate::settings::options().specials[DAZED]);
    over(tale, shakes, now.kick)
}

fn story(at: Instant, now: &crate::feel::Now) -> Tale {
    let Some(sees) = sees(now) else {
        *SEAR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return Tale::default();
    };
    let (tale, sear, thrown) = STORY.lock().unwrap_or_else(|e| e.into_inner()).step(at, &sees);
    if let Some(thrown) = thrown {
        crate::sear::kicks(thrown);
    }
    if let Some(sear) = sear {
        // Logs the gun, its level and whether the title receives R2 from it, once per change.
        static SAID: Mutex<(u32, u32, u8, bool)> = Mutex::new((0, 0, 0, false));
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if (said.1, said.2, said.3) != (sees.hash, sees.level, sees.tells) && said.0 < 60 {
            *said = (said.0 + 1, sees.hash, sees.level, sees.tells);
            tracing::info!(
                "weapon: {:#010x} has its own trigger ({:?}, {}): it breaks at R2 {} of 255 and catches at {}; the title gets R2 {}",
                sees.hash, sees.kind, ["off", "light", "normal", "strong"][usize::from(sees.level.min(3))], sear.breaks, sear.catches, if sear.tells { "from it" } else { "as it is" },
            );
        }
    }
    if TEST {
        looked(at, &sees, &tale);
    }
    *SEAR.lock().unwrap_or_else(|e| e.into_inner()) = sear.filter(|_| sees.drawn);
    tale
}

/// Whether this is a diagnostic build, which logs R2 and the effects on both triggers after each break.
const TEST: bool = option_env!("ET_TEST").is_some();

/// Diagnostic builds: logs R2 in every step for 700 ms after a break, and the effects on both triggers during that
/// time.
fn looked(at: Instant, sees: &Sees, tale: &Tale) {
    type Look = (Instant, u32, Vec<u8>, Vec<(u128, [Option<Trigger>; 2], u32)>);
    static LOOKS: Mutex<(u32, u32, Option<Look>)> = Mutex::new((0, 0, None));
    let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
    let (lines, breaks, look) = &mut *looks;
    if sees.did.breaks != *breaks && look.is_none() && *lines < if sees.kind.sniper() { 200 } else { 120 } {
        *look = Some((at, sees.hash, Vec::new(), Vec::new()));
    }
    *breaks = sees.did.breaks;
    let Some((since, hash, way, ons)) = look else { return };
    way.push(sees.pulls[1]);
    let ms = at.saturating_duration_since(*since).as_millis();
    if ons.last().is_none_or(|l| (l.1, l.2) != (tale.on, sees.rounds)) {
        ons.push((ms, tale.on, sees.rounds));
    }
    if ms >= 700 || sees.hash != *hash {
        *lines += 1;
        let short = |on: Option<Trigger>| match on {
            None => "-".to_owned(),
            Some(Trigger::Off) => "0".to_owned(),
            Some(Trigger::Feedback { position, strength }) => format!("push {strength} from {position}"),
            Some(Trigger::Vibration { amplitude, frequency, .. }) => format!("knock {amplitude} at {frequency}"),
            Some(Trigger::MultiFeedback(zones)) => format!("wall {}", zones.map(|s| char::from(b'0' + s)).iter().collect::<String>()),
            Some(_) => "wall".to_owned(),
        };
        let first = ons.first().map_or(0, |o| o.2);
        let ons: Vec<String> = ons.iter().map(|(ms, [l2, r2], rounds)| format!("{ms}: {}/{}{}", short(*l2), short(*r2), if *rounds != first { format!(" #{}", rounds - first) } else { String::new() })).collect();
        tracing::info!("TEST sequence of {hash:#010x} ({:?}): R2 each look in {ms} ms {way:?}; L2/R2 by the ms, # the rounds: {}", sees.kind, ons.join(", "));
        *look = None;
    }
}

/// `is`: R2 has the effect of the simulated trigger. Only then does the title receive R2 from it.
pub(crate) fn told(is: bool) {
    let sear = *SEAR.lock().unwrap_or_else(|e| e.into_inner());
    crate::sear::set(sear.filter(|_| is));
}

/// What the player works by hand after a round that the gun in hand has just fired. None: nothing, as after the last round of
/// a magazine.
pub(crate) fn by_hand(weapon: u32) -> Option<By> {
    let pumps = SAYS.lock().unwrap_or_else(|e| e.into_inner()).filter(|s| s.hash == weapon).and_then(|s| s.pumps);
    let kind = Kind::of(crate::title::r2_group(), weapon, pumps)?;
    let by = if kind == Kind::Pump { By::Pump } else { By::Bolt };
    (kind.by_hand() && clip(weapon).is_none_or(|clip| clip.0 > 0)).then_some(by)
}

/// Whether the rounds of the gun in hand have to be counted for these effects.
pub(crate) fn counts() -> bool {
    chosen()
}

/// Whether the effect of the player's rounds has to be determined (hits.rs).
pub(crate) fn strikes() -> bool {
    let o = crate::settings::options();
    o.guns && o.specials[STRIKES] > 0 && !crate::title::driving()
}

/// Whether the strokes of a pump or a bolt have to be detected (jolts.rs).
pub(crate) fn hears() -> bool {
    let o = crate::settings::options();
    o.guns && (o.specials[SHOTGUN] > 0 || o.specials[SNIPER] > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sear::Works;

    /// The force of a finger: from each time (ms) on, it pulls with this force (N; 0: released).
    type Finger<'a> = &'a [(u64, f32)];

    /// Simulation of a finger, a controller, a launcher and the title with a gun, in steps of 1 ms.
    #[derive(Clone, Copy)]
    struct Range {
        hash: u32,
        kind: Kind,
        level: u8,
        /// R2 position at which the title fires with this launcher, and whether it receives R2 from the simulated
        /// trigger.
        takes: u8,
        tells: bool,
        fps: u64,
        /// The gun: time after a round until it can fire again (ms), and the strokes of its pump, back and forward
        /// (ms). For an automatic weapon, the maximum number of rounds per pull (limited by another mod). The rounds
        /// left and the magazine size, if known, and the duration of a reload once it is empty (ms).
        gap: u64,
        strokes: [u64; 2],
        on: Option<u32>,
        clip: Option<(u32, u32)>,
        loads: u64,
        /// Times of the strokes after the round (ms), if the title's haptic sounds are available.
        heard: Option<&'static [u64]>,
        pace: u8,
        /// The other options: the level of the magazine effect, a silencer, and the level of the heartbeat (above 0
        /// also: aiming through a scope).
        magazine: u8,
        quiet: bool,
        pulse: u8,
        /// Position of L2; and the delay after a round until the grips play it (ms).
        l2: u8,
        palm: u64,
        /// Number of frames that the title takes from R2 to the round.
        lag: usize,
    }

    /// An event of the simulation.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Ev {
        /// The effect on L2 (0) or R2 (1) has changed.
        On(usize, Option<Trigger>),
        Broke(u8),
        Caught(u8),
        Fired(u8),
        Ready,
        Loads(bool),
    }

    const PISTOL: Range = Range { hash: 0x362C_337E, kind: Kind::Pistol, level: 2, takes: 191, tells: true, fps: 30, gap: 160, strokes: [0; 2], on: None, clip: None, loads: 1500, heard: None, pace: 100, magazine: 0, quiet: false, pulse: 0, l2: 255, palm: 0, lag: 0 };
    const PUMP_GUN: Range = Range { hash: 0xF238_661C, kind: Kind::Pump, gap: 330, strokes: [200, 100], heard: Some(&[470, 640]), ..PISTOL };
    const SNIPER_RIFLE: Range = Range { hash: 0x2F82_4957, kind: Kind::Bolt, gap: 1240, heard: Some(&[490, 910, 1140]), ..PISTOL };
    const RIFLE: Range = Range { hash: 0x298D_4E30, kind: Kind::Assault, gap: 100, on: Some(u32::MAX), ..PISTOL };

    impl Range {
        /// Runs the simulation for `ms`. Returns all events with their times, and the position of R2 at each
        /// millisecond.
        fn run(&self, ms: u64, finger: Finger) -> (Vec<(u64, Ev)>, Vec<u8>) {
            // The finger against the trigger's spring and motor: without a resistance, the full travel takes about
            // 60 ms.
            self.with(ms, |ms, x, motor, _| {
                let force = finger.iter().rev().find(|f| f.0 <= ms).map_or(0.0, |f| f.1);
                x + (force - 1.3 - 1.2 * x / 255.0 - 0.75 * f32::from(motor)) / 0.94
            })
        }

        /// The same with a finger that is a function: from the time (ms), the position of R2, the strength of its motor
        /// there and the times of all rounds so far it returns the next position.
        fn with(&self, ms: u64, mut finger: impl FnMut(u64, f32, u8, &[u64]) -> f32) -> (Vec<(u64, Ev)>, Vec<u8>) {
            let start = Instant::now();
            let at = |ms: u64| start + Duration::from_millis(ms);
            let (mut story, mut works, mut all, mut way) = (Story::NEW, Works::NEW, Vec::new(), Vec::new());
            // R2 has been fully pressed before (while driving), so its full travel is known.
            [0, 255, 0].into_iter().for_each(|r2| _ = works.step(0, r2));
            let (mut x, mut on, mut to, mut tells) = (0.0f32, [None; 2], [None; 2], 0u8);
            let (mut rounds, mut row, mut shot, mut was, mut clip, mut next, mut dice) = (0u32, 0u32, None::<u64>, false, self.clip, 7u64, 9u64);
            let (mut loaded, mut went, mut had) = (None::<u64>, Vec::new(), vec![false; self.lag]);
            let mut says = Says::new(start, self.hash, [3.0, 3.0, 0.0], None);
            for ms in 0..ms {
                let zone = (x / 255.0 * 9.0).min(8.99) as usize;
                let motor = match on[1] {
                    Some(Trigger::MultiFeedback(z)) => z[zone],
                    Some(Trigger::Feedback { position, strength }) if zone >= usize::from(position) => strength,
                    // A vibration is alternately on and off.
                    Some(Trigger::Vibration { position, amplitude, frequency }) if zone >= usize::from(position) && ms * u64::from(frequency) / 500 % 2 == 0 => amplitude,
                    _ => 0,
                };
                x = finger(ms, x, motor, &went).clamp(0.0, 255.0);
                let r2 = x as u8;
                way.push(r2);
                let before = works.did;
                let seen = works.step(ms, r2);
                if works.did.breaks != before.breaks { all.push((ms, Ev::Broke(r2))) }
                if works.did.catches != before.catches { all.push((ms, Ev::Caught(r2))) }
                // The effect determined in an earlier step reaches the controller.
                for i in 0..2 {
                    if to[i] != on[i] && ms % 5 == 3 {
                        on[i] = to[i];
                        all.push((ms, Ev::On(i, on[i])));
                    }
                }
                tells = if ms % 4 == 0 { seen } else { tells };
                if ms >= next {
                    // One frame of the title; the duration varies slightly.
                    dice = dice * 1_103_515_245 % 4_294_967_291;
                    next += 1000 / self.fps + dice % 5;
                    let since = shot.map_or(u64::MAX, |s| (ms - s) * u64::from(self.pace) / 100);
                    let [back, home] = [self.gap + self.strokes[0], self.gap + self.strokes[0] + self.strokes[1]];
                    let empty = clip.is_some_and(|c| c.0 == 0);
                    if empty && loaded.is_none() && since > 400 {
                        loaded = Some(ms + self.loads);
                        all.push((ms, Ev::Loads(true)));
                    }
                    if loaded.is_some_and(|l| ms >= l) {
                        (loaded, clip) = (None, clip.map(|c| (c.1, c.1)));
                        all.push((ms, Ev::Loads(false)));
                    }
                    let ready = since >= home && clip.is_none_or(|c| c.0 > 0) && loaded.is_none();
                    if ready && !says.ready && self.on.is_none() { all.push((ms, Ev::Ready)) }
                    let now = tells >= self.takes;
                    works.heard(ms, now);
                    had.push(now);
                    let has = had.remove(0);
                    row = if has { row } else { 0 };
                    let fires = ready && has && self.on.map_or(!was, |most| row < most);
                    was = has;
                    let s = |ms: u64| ms as f32 / 1000.0;
                    // As in the title's timer: the times restart with each wait; once the gun is ready, those of its
                    // last state continue.
                    let wait = |from: u64| [s(since - from), 0.0, s(since - from)];
                    let times = match since {
                        _ if fires => [0.01, 0.01, 0.0],
                        t if t < self.gap => wait(0),
                        t if t < back => wait(self.gap),
                        t if t < home => wait(back),
                        u64::MAX => [says.times[0] + 0.03, says.times[1] + 0.03, 0.0],
                        t => [s(t - back.min(t)) + 0.1, s(t - home) + 0.001, 0.0],
                    };
                    says.step(at(ms), times, false);
                    if fires {
                        (rounds, row, shot, clip) = (rounds + 1, row + 1, Some(ms), clip.map(|c| (c.0 - 1, c.1)));
                        all.push((ms, Ev::Fired(r2)));
                        went.push(ms);
                    }
                }
                if ms % 5 == 0 {
                    let ago = shot.map(|s| Duration::from_millis(ms - s));
                    let strokes = self.heard.map(|h| rounds * 10 + shot.map_or(0, |s| h.iter().filter(|&&h| h <= (ms - s) * u64::from(self.pace) / 100).count() as u32));
                    let still = self.on.is_some_and(|most| row >= most) && ago.is_some_and(|a| a > Duration::from_millis(2 * self.gap));
                    let felt = went.iter().filter(|w| **w + self.palm <= ms).count();
                    let since = |most: u64| self.palm > 0 && shot.is_some_and(|s| ms - s < most);
                    let (rounds, ago) = if self.palm == 0 { (rounds, ago) } else { (felt as u32, felt.checked_sub(1).map(|n| Duration::from_millis(ms - went[n] - self.palm))) };
                    let sees = Sees {
                        hash: self.hash, kind: self.kind, level: self.level, magazine: self.magazine, pulse: self.pulse, quiet: self.quiet, strikes: 0, strike: None, scope: self.pulse > 0, focus: false, ahead: self.on.is_some() && since(55), due: since(90), pulls: [self.l2, r2], did: works.did,
                        tells: self.tells && works.can_tell(), place: self.takes, shot: Shot::USUAL, drawn: true, rounds, ago, ready: Some(says.ready && ago.is_none_or(|a| a > Duration::from_millis(1))),
                        loads: loaded.is_some(), clip, still, rate: self.on.map(|_| (1000 / self.gap) as u8), strokes, pumps: says.waits.saturating_sub(1), behind: 0, pace: self.pace,
                        whole: self.palm > 0 && self.on.is_none(), fired: shot.map(|s| Duration::from_millis(ms - s)),
                    };
                    let (tale, sear, thrown) = story.step(at(ms), &sees);
                    works.next = sear;
                    thrown.into_iter().for_each(|thrown| works.kicks(ms, thrown));
                    to = tale.on;
                }
            }
            (all, way)
        }

        fn at(self, level: u8, takes: u8, fps: u64) -> Self {
            Self { level, takes, fps, ..self }
        }
    }

    /// The events as text, one line each. An ignored test at the end of the module prints them for one gun of each
    /// type.
    fn told(name: &str, (all, way): &(Vec<(u64, Ev)>, Vec<u8>)) -> String {
        let mut out = format!("== {name}\n");
        for (ms, ev) in all {
            let what = match ev {
                Ev::On(i, on) => format!("{}  {}", ["L2", "R2"][*i], match on {
                    None => "the effect without the sequence".to_owned(),
                    Some(Trigger::Off) => "nothing".to_owned(),
                    Some(Trigger::MultiFeedback(z)) => format!("a wall {z:?}"),
                    Some(Trigger::Feedback { position, strength }) => format!("PUSH {strength} from zone {position}"),
                    Some(Trigger::Vibration { amplitude, frequency, .. }) => format!("{} {amplitude} at {frequency} Hz", if way[*ms as usize] < 12 { "KNOCK" } else { "SHAKE" }),
                    other => format!("{other:?}"),
                }),
                Ev::Broke(r2) => format!("            it breaks, R2 at {r2}"),
                Ev::Caught(r2) => format!("            it catches, R2 at {r2}"),
                Ev::Fired(r2) => format!("                       *** the gun fires, R2 at {r2}"),
                Ev::Ready => "                       the gun is ready".to_owned(),
                Ev::Loads(on) => format!("                       {}", if *on { "it is being loaded" } else { "it is loaded" }),
            };
            out.push_str(&format!("{ms:6} ms  R2 {:3}  {what}\n", way[*ms as usize]));
        }
        out
    }

    /// Guns that fire once per pull; and automatic weapons, with the interval between two rounds (ms).
    const ALL: [Kind; 14] = [Kind::Pistol, Kind::Pocket, Kind::Single, Kind::Heavy, Kind::Marksman, Kind::Small, Kind::Pump, Kind::Loader, Kind::Barrels, Kind::Bolt, Kind::Anti, Kind::Grenades, Kind::Rocket, Kind::Speargun];
    const ON: [(Kind, u64); 7] = [(Kind::Smg, 63), (Kind::Smg, 90), (Kind::Assault, 100), (Kind::Machine, 100), (Kind::Repeats, 250), (Kind::Smg, 40), (Kind::Assault, 25)];

    fn range(kind: Kind) -> Range {
        match kind {
            Kind::Pump => PUMP_GUN,
            Kind::Bolt => SNIPER_RIFLE,
            Kind::Anti | Kind::Grenades | Kind::Rocket | Kind::Speargun => Range { kind, gap: 600, ..PISTOL },
            Kind::Loader | Kind::Barrels => Range { kind, gap: 260, ..PISTOL },
            _ => Range { kind, ..PISTOL },
        }
    }

    const SHOTGUNS: [Kind; 3] = [Kind::Pump, Kind::Loader, Kind::Barrels];

    /// The effects on R2 with their times; and the effect at one time.
    fn on_r2(all: &[(u64, Ev)]) -> Vec<(u64, Option<Trigger>)> {
        all.iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some((e.0, on)) } else { None }).collect()
    }

    /// The effects on R2 one after the other. W: a wall, P: a push over the whole travel at the maximum strength, c: a
    /// weaker one (a click), s: a push in the last zones, k: a vibration (with R2 at rest a knock), o: none.
    fn word(all: &[(u64, Ev)]) -> String {
        let letter = |on: Option<Trigger>| match on {
            Some(Trigger::MultiFeedback(_)) => 'W',
            Some(Trigger::Feedback { position: 0, strength: 8 }) => 'P',
            Some(Trigger::Feedback { position: 0, .. }) => 'c',
            Some(Trigger::Feedback { .. }) => 's',
            Some(Trigger::Vibration { .. }) => 'k',
            _ => 'o',
        };
        on_r2(all).into_iter().map(|on| letter(on.1)).collect()
    }

    fn r2_has(all: &[(u64, Ev)], ms: u64) -> Option<Trigger> {
        on_r2(all).into_iter().rev().find(|on| on.0 <= ms).and_then(|on| on.1)
    }

    fn when(all: &[(u64, Ev)], is: impl Fn(&Ev) -> bool) -> Vec<u64> {
        all.iter().filter(|e| is(&e.1)).map(|e| e.0).collect()
    }

    /// The wall of this gun as sent to the controller, and the R2 position at which the title receives the pull.
    fn wall(kind: Kind, level: u8) -> ([u8; 10], u8) {
        let sees = Sees { level, ..seen(kind) };
        let Trigger::MultiFeedback(zones) = Story::NEW.pull(&sees) else { unreachable!() };
        (zones, Story::sear(&sees).breaks)
    }

    /// `rests`: the force (N) required to pass the position at which the title receives the pull; `holds`: to pass the
    /// whole wall.
    fn rests(kind: Kind, level: u8) -> f32 {
        let (zones, told) = wall(kind, level);
        let to = usize::from(told) * 9 / 255;
        1.3 + 1.2 * to as f32 / 9.0 + 0.75 * f32::from(*zones[..=to].iter().max().unwrap())
    }

    fn holds(kind: Kind, level: u8) -> f32 {
        1.3 + 1.2 * 0.78 + 0.75 * f32::from(*wall(kind, level).0[..if level == 3 && !kind.sniper() { 4 } else { 10 }].iter().max().unwrap())
    }

    /// Every gun, with every launcher, at low and high frame rates: the trigger breaks, then the gun fires, once per
    /// pull, regardless of the kick and of the force of the finger. The resistance ends when the gun fires; the kick
    /// follows at once, or after the finger has moved in; and the trigger is set again as soon as R2 is released, with a
    /// click, or during the second push of a shotgun. With a sniper rifle the resistance ends at the break, except at the
    /// level "strong".
    #[test]
    fn it_breaks_it_fires_it_kicks_and_it_is_set_again() {
        for kind in ALL {
            for level in 1..=3 {
                for takes in [101, 191] {
                    for fps in [24, 60, 144] {
                        for more in [0.5f32, 2.0, 4.5] {
                            let gun = range(kind).at(level, takes, fps);
                            let hard = holds(kind, level) + more;
                            let (all, _) = gun.run(3600, &[(100, hard), (700, 0.3), (1900, hard), (2400, 0.0)]);
                            let what = || format!("{kind:?} {level}, taken at {takes}, {fps} fps, {hard} N\n{}", told("", &(all.clone(), vec![0; 3600])));
                            let (broke, fired) = (when(&all, |e| matches!(e, Ev::Broke(_))), when(&all, |e| matches!(e, Ev::Fired(_))));
                            assert!(broke.len() == 2 && fired.len() == 2, "one round for each pull: {}", what());
                            let frame = 1000 / fps + 10;
                            for (b, f) in broke.iter().zip(&fired) {
                                assert!((0..=frame).contains(&(f - b)), "the break is the shot: {}", what());
                            }
                            let pushes = when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::Feedback { .. } | Trigger::Vibration { .. }))));
                            let walls = when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::MultiFeedback(_)))));
                            // The kick of a rocket launcher is delayed.
                            let first = u64::from(kind.make().round[0].after);
                            assert!(fired.iter().all(|f| pushes.iter().any(|p| (f + 1 + first * 9 / 10..f + 13 + first.max(GIVES.into()) * 11 / 10).contains(p))), "the kick at once: {}", what());
                            let caught = when(&all, |e| matches!(e, Ev::Caught(_)));
                            let ready = when(&all, |e| *e == Ev::Ready);
                            assert!(caught.len() == 2 && ready.len() == 2, "{}", what());
                            for n in 0..2 {
                                let set = caught[n];
                                assert!(walls.iter().any(|w| (set..set + 50).contains(w)) && !walls.iter().any(|w| (broke[n]..set).contains(w)), "set again: {}", what());
                                // The first change on R2 after the break comes with the shot, or at the break.
                                let gives = when(&all, |e| matches!(e, Ev::On(1, _))).into_iter().find(|g| *g >= broke[n]).unwrap();
                                let from = if kind.sniper() && level < 3 { broke[n] } else { fired[n] };
                                assert!((from..from + 12).contains(&gives), "it gives way: {}", what());
                                let pushed = kind.special() == SHOTGUN && matches!(r2_has(&all, set), Some(Trigger::Feedback { position: 0, .. }));
                                assert!(pushed || pushes.iter().any(|p| (set..set + 30).contains(p)), "with its click: {}", what());
                            }
                            // At no time does R2 fall back to the other effects of the gun.
                            assert!(when(&all, |e| *e == Ev::On(1, None)).is_empty(), "{}", what());
                        }
                    }
                }
            }
        }
    }

    /// A finger can rest against the wall without firing, with every gun and at every level.
    #[test]
    fn a_finger_may_rest_on_the_wall() {
        for kind in ALL {
            for level in 1..=3 {
                // Slightly less force than required.
                let (all, way) = range(kind).at(level, 101, 30).run(3000, &[(100, rests(kind, level) - 0.4)]);
                assert!(all.len() == 1 && way[2999] > 25, "{kind:?} {level}: {}", told("", &(all, way)));
            }
        }
    }

    /// The title takes two or three frames to fire a round (measured: usually 84 ms), and a short pull may be over by
    /// then. There is still one round per pull, with its kick, and the resistance ends with the round if R2 is still
    /// pulled (with a sniper rifle at the break). After the release the wall is back, whether the round has been fired
    /// or not.
    #[test]
    fn a_tap_may_be_over_before_its_round() {
        for kind in ALL {
            for level in 1..=3 {
                for holds_it in [60u64, 85, 110, 160, 300] {
                    for lag in [2, 3] {
                        let hard = holds(kind, level) + 3.0;
                        // A fast pull, released `holds_it` ms after the title has received it.
                        let told_at = Range { lag, ..range(kind) }.at(level, 101, 30).run(700, &[(100, hard)]).0.iter().find_map(|e| if let Ev::Broke(_) = e.1 { Some(e.0) } else { None }).unwrap();
                        let gun = Range { lag, ..range(kind) }.at(level, 101, 30);
                        let (all, way) = gun.run(3300, &[(100, hard), (told_at + holds_it, 0.0), (1600, hard), (1600 + told_at - 100 + holds_it, 0.0)]);
                        let what = || told(&format!("{kind:?} {level}, held for {holds_it} ms, {lag} frames"), &(all.clone(), way.clone()));
                        let (fired, caught) = (when(&all, |e| matches!(e, Ev::Fired(_))), when(&all, |e| matches!(e, Ev::Caught(_))));
                        assert_eq!((fired.len(), caught.len()), (2, 2), "{}", what());
                        let on: Vec<(u64, Option<Trigger>)> = all.iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some((e.0, on)) } else { None }).collect();
                        let has = |ms: u64| on.iter().rev().find(|o| o.0 <= ms).and_then(|o| o.1);
                        let first = u64::from(kind.make().round[0].after).max(GIVES.into()) * 11 / 10;
                        for (n, f) in fired.iter().enumerate() {
                            assert!(on.iter().any(|(ms, on)| (f + 1..f + 14 + first).contains(ms) && matches!(on, Some(Trigger::Feedback { .. } | Trigger::Vibration { .. }))), "its kick: {}", what());
                            // The wall is unchanged until the round, and it is back before the next pull.
                            assert!(kind.sniper() && level < 3 || matches!(has(f - 1), Some(Trigger::MultiFeedback(_) | Trigger::Feedback { .. })), "the wall until then: {}", what());
                            assert!(matches!(has([1600, 3299][n]), Some(Trigger::MultiFeedback(_))), "the wall after that: {}", what());
                        }
                    }
                }
            }
        }
    }

    /// Measured speed of a finger through walls of each strength: R2 units (of 255) per ms against a resistance of 0 to
    /// 8. At the level "strong" R2 is still moving when the gun fires, so the resistance ends with the shot; at the
    /// other levels it is through the wall shortly before. Not for sniper rifles, for which the title receives the pull
    /// further in ([`Kind::sniper`]).
    #[test]
    fn time_from_the_break_to_the_end_of_the_travel() {
        const GOES: [f32; 9] = [5.1, 2.2, 2.1, 2.0, 1.85, 1.65, 1.55, 1.45, 1.35];
        for kind in ALL.into_iter().chain(ON.map(|on| on.0)).filter(|kind| !kind.sniper()) {
            for level in 1..=3 {
                let (zones, told) = wall(kind, level);
                let (mut x, mut since) = (0.0f32, None);
                let mut stop = 0;
                for ms in 0..2000 {
                    x = (x + GOES[usize::from(zones[((x * 9.0 / 255.0) as usize).min(9)])]).min(255.0);
                    if x >= f32::from(told) { since.get_or_insert(ms); }
                    if x >= 255.0 { stop = ms - since.unwrap(); break; }
                }
                // The title fires after 65 to 105 ms, usually 84.
                if level == 3 {
                    assert!((95..120).contains(&stop), "{kind:?}: at the stop after {stop} ms");
                } else {
                    assert!((20..75).contains(&stop), "{kind:?} {level}: {stop}");
                }
            }
        }
    }

    /// Measured positions of R2 with a sniper rifle (one value every 7.9 ms, from a break on): rapid pulls, five per
    /// round, not always released completely. Every pull meets the gun's resistance, although the bolt is still being
    /// operated. The resistance ends only with the round; with a sniper rifle below the level "strong" at every break.
    #[test]
    fn every_pull_has_its_resistance_at_any_rate() {
        const SPAM: [&[u8]; 3] = [
            &[
                241, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 253, 235, 216, 146, 118, 90, 7, 0, 0, 0, 0, 0, 63, 100, 129, 190, 216, 243, 255, 255, 255, 255, 255, 255, 255, 255, 255, 246, 227, 201, 113, 74,
                27, 0, 0, 0, 0, 0, 0, 3, 43, 107, 202, 232, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 251, 231, 211, 158, 128, 99, 31, 1, 0, 0, 0, 0, 0, 0, 22, 109, 147, 186, 255, 255, 255, 255, 255, 255, 255, 255,
                255, 255,
            ],
            &[
                212, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 226, 210, 183, 124, 76, 66, 55, 34, 33, 34, 36, 36, 37, 40, 41, 43, 63, 74, 93, 147, 167, 202, 255, 255, 255, 255,
                255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 236, 167, 127, 60, 37, 25, 19, 22, 24, 28, 40, 46, 57, 83, 99, 116, 175, 202, 219, 255, 255, 255, 255, 255, 255,
            ],
            &[
                236, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 250, 225, 163, 139, 89, 80, 77, 74, 74, 75, 76, 77, 83, 86, 101, 119, 145, 212, 237, 255, 255, 255, 255, 255,
                255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 223, 181, 163, 136, 85, 72, 61, 56, 57, 59, 66, 71, 77, 91, 102, 120, 151, 176, 207, 248, 255, 255, 255, 255, 255, 255, 255, 255, 255,
                255, 255, 255, 255,
            ],
        ];
        for kind in [Kind::Bolt, Kind::Pump, Kind::Anti, Kind::Barrels, Kind::Pistol] {
            for level in 1..=3 {
                for looks in SPAM {
                    let start = Instant::now();
                    let (mut story, mut works, mut on) = (Story::NEW, Works::NEW, None);
                    [0, 255, 0].into_iter().for_each(|r2| _ = works.step(0, r2));
                    let r2 = |ms: u64| if ms < 200 { (ms * 241 / 200) as u8 } else { looks[(((ms - 200) as f32 / 7.9) as usize).min(looks.len() - 1)] };
                    // The gun fires 84 ms after the first break, and then not again.
                    let (mut shot, mut met, mut gave) = (None, 0, Vec::new());
                    for ms in 0..200 + (looks.len() as f32 * 7.9) as u64 {
                        let (is, was) = (r2(ms), r2(ms.saturating_sub(1)));
                        works.step(ms, is);
                        shot = shot.or((works.did.breaks == 1).then_some(ms + 84));
                        let gone = shot.is_some_and(|s| ms >= s);
                        if ms % 5 == 0 {
                            let ago = shot.filter(|_| gone).map(|s| Duration::from_millis(ms - s));
                            let sees = Sees { kind, level, pulls: [255, is], did: works.did, rounds: u32::from(gone), ago, ready: Some(!gone), ..seen(kind) };
                            let (tale, sear, thrown) = story.step(start + Duration::from_millis(ms), &sees);
                            works.next = sear;
                            thrown.into_iter().for_each(|thrown| works.kicks(ms, thrown));
                            if tale.on[1] != on && tale.on[1] == Some(Trigger::Off) { gave.push(ms) }
                            on = tale.on[1];
                        }
                        // The next pull passes the middle of the travel.
                        if ms > 400 && was < 128 && is >= 128 {
                            met += 1;
                            assert!(matches!(on, Some(Trigger::MultiFeedback(z)) if z[5].max(z[6]) >= 1), "{kind:?} {level}: pull {met} at {ms} ms: {on:?}");
                        }
                    }
                    assert!(met >= 2, "{kind:?}: {met}");
                    let shot = shot.unwrap();
                    assert!(kind.sniper() && level < 3 || gave.iter().all(|g| (shot..shot + 260).contains(g)), "{kind:?} {level}: it gives way with the shot alone, {shot}: {gave:?}");
                }
            }
        }
    }

    /// The sequence of a sniper rifle at the level "normal", for a pull that is held for 0.3 s after the shot: the wall
    /// ends at the break, before the round; the kick begins with the round; R2 is free until the reset point, where it
    /// clicks and has its wall again, with the bolt still being operated; a click signals readiness. On L2 the recoil in
    /// the supporting hand and the two strokes of the bolt.
    #[test]
    fn sniper_rifle_r2_is_free_from_the_break_to_the_reset_point() {
        let (all, way) = Range { lag: 2, ..SNIPER_RIFLE }.run(2200, &[(100, 9.6), (500, 0.0)]);
        let what = told("a sniper rifle", &(all.clone(), way));
        let on = |trigger: usize| -> Vec<(u64, Option<Trigger>)> { all.iter().filter_map(|e| match e.1 { Ev::On(t, on) if t == trigger => Some((e.0, on)), _ => None }).collect() };
        let [broke, fired, caught, ready] = [when(&all, |e| matches!(e, Ev::Broke(201..=215))), when(&all, |e| matches!(e, Ev::Fired(_))), when(&all, |e| matches!(e, Ev::Caught(80..=100))), when(&all, |e| *e == Ev::Ready)].map(|at| at[0]);
        let push = |position, strength| Some(Trigger::Feedback { position, strength });
        let (wall, free) = (Some(Trigger::MultiFeedback([0, 0, 0, 1, 1, 1, 7, 0, 0, 0])), Some(Trigger::Off));
        let (times, effects): (Vec<u64>, Vec<_>) = on(1).into_iter().unzip();
        assert_eq!(effects, [wall, free, push(4, 8), free, push(0, 5), wall, Some(Trigger::Vibration { position: 0, amplitude: 6, frequency: 20 }), wall], "{what}");
        for (at, from) in [(times[1], broke), (times[2], fired), (times[4], caught), (times[6], ready)] {
            assert!((from..from + 12).contains(&at), "at {at} ms, from {from}: {what}");
        }
        assert!(fired - broke > 40 && (68..=95).contains(&(times[3] - times[2])) && times[5] < ready - 300, "{what}");
        assert_eq!(on(0).into_iter().filter_map(|on| on.1).collect::<Vec<_>>(), [7, 4, 6].map(|strength| Trigger::Feedback { position: 8, strength }), "{what}");
    }

    /// The click that signals readiness is played with the trigger at rest; as soon as R2 is pulled, the wall replaces
    /// it.
    #[test]
    fn the_click_of_readiness_ends_as_soon_as_r2_is_pulled() {
        let (start, mut story) = (Instant::now(), Story::NEW);
        let mut look = |ms: u64, r2: u8| {
            let sees = Sees { pulls: [255, r2], rounds: 1, ago: Some(Duration::from_millis(500 + ms)), ready: Some(ms >= 20), ..seen(Kind::Pump) };
            story.step(start + Duration::from_millis(ms), &sees).0.on[1]
        };
        let wall = |on: Option<Trigger>| matches!(on, Some(Trigger::MultiFeedback(_)));
        assert!(wall(look(0, 0)) && wall(look(5, 0)) && matches!(look(20, 0), Some(Trigger::Vibration { .. })) && matches!(look(25, 8), Some(Trigger::Vibration { .. })));
        assert!(wall(look(30, 14)) && wall(look(35, 60)) && wall(look(40, 5)));
    }

    /// Released just to the reset point and pulled again, as fast as the gun can fire: one round per pull.
    #[test]
    fn from_the_click_on_the_next_pull_is_short() {
        for (kind, takes) in [(Kind::Pistol, 101), (Kind::Pistol, 191), (Kind::Heavy, 101), (Kind::Marksman, 191)] {
            for fps in [30, 60] {
                let ways: Vec<(u64, f32)> = (0..6).flat_map(|n| [(100 + 300 * n, 9.0), (100 + 300 * n + 215, 0.2)]).collect();
                let (all, way) = Range { takes, fps, ..range(kind) }.run(2200, &ways);
                let what = told(&format!("{kind:?} {takes} {fps}"), &(all.clone(), way.clone()));
                assert_eq!((when(&all, |e| matches!(e, Ev::Broke(_))).len(), when(&all, |e| matches!(e, Ev::Fired(_))).len()), (6, 6), "{what}");
            }
        }
    }

    /// A pump-action shotgun: the strokes are on L2, back and then forward, timed by the title's haptic sounds or,
    /// without them, by the gun's own timer.
    #[test]
    fn the_pump_goes_in_the_left_hand() {
        for heard in [PUMP_GUN.heard, None] {
            let (all, way) = Range { heard, ..PUMP_GUN }.run(1800, &[(100, 8.0), (450, 0.0)]);
            let what = told("a pump gun", &(all.clone(), way));
            let l2: Vec<(u64, u8)> = all.iter().filter_map(|e| if let Ev::On(0, Some(Trigger::Feedback { position: 8, strength })) = e.1 { Some((e.0, strength)) } else { None }).collect();
            let [fired, ready] = [when(&all, |e| matches!(e, Ev::Fired(_)))[0], when(&all, |e| *e == Ev::Ready)[0]];
            // The kick, back, forward.
            assert_eq!(l2.iter().map(|l| l.1).collect::<Vec<_>>(), [7, 5, 8], "{what}");
            assert!((fired + 330..fired + 560).contains(&l2[1].0) && l2[2].0.abs_diff(ready) < 40, "{what}");
            // R2 is pushed out on release and has its wall again long before the next shell is chambered. A click, with the
            // trigger at rest, signals that the gun is ready.
            let caught = when(&all, |e| matches!(e, Ev::Caught(_)))[0];
            let clicks = when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::Vibration { .. } | Trigger::Feedback { .. })))).into_iter().filter(|c| *c > fired + 150).collect::<Vec<_>>();
            let walls = when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::MultiFeedback(_)))));
            assert!(clicks.len() == 2 && (450..465).contains(&clicks[0]) && (ready..ready + 15).contains(&clicks[1]), "{what}");
            assert!(walls.iter().any(|w| (caught..caught + 50).contains(w)) && caught + 250 < ready, "{what}");
        }
    }

    /// A shotgun's kick for a finger that holds R2 for a second: a push over the whole travel with the shot, then no force
    /// (a self-loading shotgun has the pulse of its slide), and another push from the release on until R2 is at rest, where
    /// the wall is back at once.
    #[test]
    fn a_shotgun_throws_r2_out_with_the_shot_and_on_release() {
        for (kind, lasts) in SHOTGUNS.into_iter().zip([110u64, 90, 120]) {
            for (level, hard, percent) in [(1, 4, 80), (2, 8, 100), (3, 8, 133)] {
                let gun = range(kind).at(level, 191, 30);
                let force = holds(kind, level) + 4.0;
                let fired = when(&gun.run(600, &[(100, force)]).0, |e| matches!(e, Ev::Fired(_)))[0];
                let (all, way) = gun.run(fired + 2000, &[(100, force), (fired + 1000, 0.0)]);
                let what = told(&format!("{kind:?} {level}"), &(all.clone(), way));
                let push = Some(Trigger::Feedback { position: 0, strength: hard });
                let on: Vec<(u64, Option<Trigger>)> = on_r2(&all).into_iter().filter(|on| on.0 > fired).skip_while(|on| on.1 == Some(Trigger::Off)).collect();
                assert!(on[0].1 == push && on[1].1 == Some(Trigger::Off) && on[0].0 < fired + 40, "{what}");
                assert!((lasts * percent * 87 / 10_000..=lasts * percent * 113 / 10_000 + 5).contains(&(on[1].0 - on[0].0)), "{what}");
                let on = match (kind, &on[2..]) {
                    (Kind::Loader, [slide, off, on @ ..]) => {
                        assert!(matches!(slide.1, Some(Trigger::Feedback { position: 7, .. })) && off.1 == Some(Trigger::Off) && off.0 < fired + 250, "{what}");
                        on
                    }
                    (_, on) => on,
                };
                assert!(on[0].1 == push && matches!(on[1].1, Some(Trigger::MultiFeedback(_))) && (fired + 1000..fired + 1020).contains(&on[0].0) && on[1].0 < fired + 1080, "{what}");
            }
        }
    }

    /// R2 is at rest soon after the finger has let go of it, at any time after the shot. The second push is not interrupted
    /// until then.
    #[test]
    fn a_released_shotgun_trigger_is_out_within_80_ms() {
        for kind in SHOTGUNS {
            for level in 1..=3 {
                let gun = range(kind).at(level, 191, 60);
                let force = holds(kind, level) + 2.0;
                let fired = when(&gun.run(600, &[(100, force)]).0, |e| matches!(e, Ev::Fired(_)))[0];
                for after in (0..700).step_by(7) {
                    let (all, way) = gun.run(fired + after + 200, &[(100, force), (fired + after, 0.0)]);
                    let out = (fired + after..).find(|&ms| way[ms as usize] < 12).unwrap();
                    // While the pulse of the slide may move R2, the push begins only below the zone of that pulse.
                    let begins = (fired + after..).find(|&ms| way[ms as usize] < 186).unwrap() + 8;
                    let pushed = after < 80 || (begins..out).all(|ms| matches!(r2_has(&all, ms), Some(Trigger::Feedback { position: 0, .. })));
                    assert!(out <= fired + after + 80 && pushed, "{kind:?} {level}, released after {after} ms: {}", told("", &(all, way)));
                }
            }
        }
    }

    /// A finger that yields to the kick and presses on with any force: no further round. If the kick pushes R2 out to the
    /// reset point, the wall is back before the finger is, which then rests on it, and the next pull through the wall fires.
    /// Otherwise R2 is free, and it is still the same pull.
    #[test]
    fn a_finger_that_yields_to_the_kick_fires_once() {
        for kind in SHOTGUNS {
            for level in 1..=3 {
                let catches = Story::sear(&Sees { level, ..seen(kind) }).catches;
                for fps in [30, 60, 120] {
                    let gun = range(kind).at(level, 191, fps);
                    let force = holds(kind, level) + 1.0;
                    let first = when(&gun.run(600, &[(100, force)]).0, |e| matches!(e, Ev::Fired(_)))[0];
                    for (soft, after) in (0..50).flat_map(|n| [0, 20, 50].map(|after| (1.0 + 0.15 * n as f32, after))) {
                        let (all, way) = gun.run(first + 1600, &[(100, force), (first + after, soft), (first + 1000, force), (first + 1400, 0.0)]);
                        let what = || told(&format!("{kind:?} {level}, {fps} fps, {soft} N after {after} ms"), &(all.clone(), way.clone()));
                        let fired = when(&all, |e| matches!(e, Ev::Fired(_)));
                        let out = way[first as usize..first as usize + 1000].iter().any(|r2| *r2 <= catches);
                        assert!(fired.len() == if out { 2 } else { 1 } && fired.get(1).is_none_or(|f| *f > first + 1000), "{}", what());
                        assert!(out && r2_has(&all, first + 999) != Some(Trigger::Off) || way[first as usize + 999] > 200, "{}", what());
                    }
                }
            }
        }
    }

    /// Measured positions of R2 with a pump-action shotgun, one value every 8.2 ms from a break on: three fast pulls, the
    /// first one released 20 ms after the round and the second one before the gun is ready; a pull released 46 ms after the
    /// round; and one that is held for 0.3 s and then released slowly.
    #[test]
    fn measured_pulls_of_a_shotgun() {
        type Looks = &'static [(u8, usize)];
        const FAST: Looks = &[
            (212, 1), (255, 12), (224, 1), (173, 1), (62, 1), (0, 13), (12, 1), (39, 1), (110, 1), (142, 1), (184, 1), (255, 14), (229, 1), (130, 1), (95, 1), (19, 1), (0, 12), (1, 1), (11, 1), (24, 1), (48, 1), (112, 1), (138, 1),
            (174, 1), (255, 13), (218, 1), (150, 1), (80, 1), (20, 1), (0, 60),
        ];
        const SOON: Looks = &[(171, 1), (192, 1), (224, 1), (255, 14), (230, 1), (210, 1), (149, 1), (98, 1), (65, 1), (52, 1), (31, 1), (0, 100)];
        const LATE: Looks = &[
            (175, 1), (184, 1), (196, 1), (255, 43), (247, 1), (236, 1), (216, 1), (210, 1), (202, 1), (183, 1), (177, 1), (169, 1), (153, 1), (145, 1), (139, 1), (126, 1), (121, 1), (115, 1), (104, 1), (94, 1), (86, 1), (82, 1), (80, 1),
            (73, 1), (68, 1), (65, 1), (64, 1), (62, 1), (54, 1), (41, 1), (30, 1), (15, 1), (12, 1), (11, 1), (10, 1), (6, 1), (3, 1), (0, 50),
        ];
        for (looks, rounds, is) in [(FAST, 2, "WPWcWPW"), (SOON, 1, "WPWkW"), (LATE, 1, "WPoPWkW")] {
            let way: Vec<u8> = looks.iter().flat_map(|l| std::iter::repeat_n(l.0, l.1)).collect();
            let gun = Range { gap: 260, lag: 2, ..PUMP_GUN };
            let look = |ms: u64| if ms < 100 { (ms * u64::from(way[0]) / 100) as u8 } else { way[((10 * (ms - 100) / 82) as usize).min(way.len() - 1)] };
            let (all, r2) = gun.with(100 + way.len() as u64 * 82 / 10, |ms, _, _, _| look(ms).into());
            let what = told("measured", &(all.clone(), r2));
            assert_eq!((when(&all, |e| matches!(e, Ev::Fired(_))).len(), word(&all).as_str()), (rounds, is), "{what}");
            // Each push begins with the round, or as R2 leaves its stop.
            for (at, on) in on_r2(&all) {
                let begins = when(&all, |e| matches!(e, Ev::Fired(_))).iter().any(|f| (*f..f + 8).contains(&at)) || look(at.saturating_sub(16)) >= 243 && look(at) < 243;
                assert!(on != Some(Trigger::Feedback { position: 0, strength: 8 }) || begins, "{at} ms: {what}");
                assert!(on != Some(Trigger::Off) || look(at) == 255, "{at} ms: {what}");
            }
        }
    }

    /// After the last shell of a shotgun R2 has its two pushes, or only the first one if it is released during the reload, but
    /// no wall until that is complete: then the click and the wall. A self-loading one has the pulse of its open bolt as
    /// before. No push follows after a pause in which these effects are inactive, for example in a vehicle.
    #[test]
    fn the_last_shell_and_a_pause() {
        for (kind, released, is) in [(Kind::Pump, 400, "WPoPokW"), (Kind::Barrels, 400, "WPoPokW"), (Kind::Loader, 450, "WPokoPokW"), (Kind::Pump, 900, "WPokW"), (Kind::Loader, 900, "WPokokW")] {
            let gun = Range { clip: Some((1, 8)), magazine: 1, ..range(kind) };
            let (all, way) = gun.run(3000, &[(100, 9.5), (released, 0.0)]);
            let what = told("the last shell", &(all.clone(), way));
            let loaded = when(&all, |e| *e == Ev::Loads(false))[0];
            assert_eq!((word(&all).as_str(), when(&all, |e| matches!(e, Ev::Fired(_))).len()), (is, 1), "{what}");
            let on = on_r2(&all);
            assert!((loaded..loaded + 10).contains(&on[on.len() - 2].0) && on[..on.len() - 2].iter().all(|on| on.0 < 1100), "{what}");
        }
        let push = Some(Trigger::Feedback { position: 0, strength: 8 });
        for (pause, then) in [(100, push), (1000, Some(Trigger::Off))] {
            let mut look = looks();
            assert!((0..500).step_by(5).filter(|ms| look(*ms, 255, true) == push).count() > 18);
            assert_eq!(look(500 + pause, 200, true), then);
        }
    }

    /// If R2 has been released before the round and the next pull has already begun, the kick is felt nevertheless, for 45
    /// ms, and then the wall is back.
    #[test]
    fn a_pull_that_begins_before_the_round_has_the_kick() {
        let mut look = looks();
        let on: Vec<(u64, Option<Trigger>)> = (0..300).step_by(5).map(|ms| (ms, look(ms, (3 * ms.saturating_sub(80)).min(160) as u8, false))).collect();
        let push = Some(Trigger::Feedback { position: 0, strength: 8 });
        assert!(on.iter().all(|on| if (100..145).contains(&on.0) { on.1 == push } else { matches!(on.1, Some(Trigger::MultiFeedback(_))) }), "{on:?}");
    }

    /// The steps of a pump-action shotgun that fires at 100 ms: from the time, the position of R2 and whether the trigger is
    /// broken to the effect on R2.
    fn looks() -> impl FnMut(u64, u8, bool) -> Option<Trigger> {
        let (start, mut story) = (Instant::now(), Story::NEW);
        move |ms, r2, broken| {
            let sees = Sees { pulls: [255, r2], rounds: u32::from(ms >= 100), ago: ms.checked_sub(100).map(Duration::from_millis), did: Did { broken, breaks: 1, catches: u32::from(!broken), out: false }, ..seen(Kind::Pump) };
            story.step(start + Duration::from_millis(ms), &sees).0.on[1]
        }
    }

    /// Fast pulls of a shotgun: released 46 to 116 ms after the shot, completely or only to 74, and pulled again 60 to 100 ms
    /// later. From the reset point to the next break there is always a push or the wall, and the first pull after the gun is
    /// ready fires.
    #[test]
    fn fast_pulls_of_a_shotgun_have_their_resistance_and_fire() {
        for kind in SHOTGUNS {
            for level in 1..=3 {
                let (told_at, catches) = (wall(kind, level).1, Story::sear(&Sees { level, ..seen(kind) }).catches);
                for (fps, lag) in [(30, 0), (30, 2), (60, 0), (60, 4), (120, 3)] {
                    for (lets_go, again, least) in [46, 60, 80, 100, 116].into_iter().flat_map(|l| [60, 80, 100].map(|a| (l, a))).flat_map(|(l, a)| [(l, a, 0.0), (l, a, 74.0)]) {
                        let gun = Range { lag, ..range(kind) }.at(level, 191, fps);
                        // The breaks of all pulls, that of the current one, and the beginning of the current release.
                        let (mut pulls, mut pull, mut goes) = (Vec::<u64>::new(), None::<u64>, None::<u64>);
                        let (all, way) = gun.with(3000, |ms, x, _, went| {
                            if ms < 100 {
                                return 0.0;
                            }
                            if goes.is_some_and(|since| ms >= since + again) {
                                (goes, pull) = (None, None);
                            }
                            // It lets go after the round, or 140 ms after the break if there is none.
                            let due = pull.map(|broke| went.last().filter(|w| **w >= broke).map_or(broke + 140, |w| w + lets_go));
                            if goes.is_none() && due.is_some_and(|due| ms >= due) {
                                goes = Some(ms);
                            }
                            if goes.is_some() {
                                return (x - 5.0).max(least);
                            }
                            let to = (x + 5.0).min(255.0);
                            if pull.is_none() && to as u8 >= told_at {
                                pull = Some(ms);
                                pulls.push(ms);
                            }
                            to
                        });
                        let what = || told(&format!("{kind:?} {level}, {fps} fps, {lag} frames, released after {lets_go} ms to {least}, again after {again} ms, pulls {pulls:?}"), &(all.clone(), way.clone()));
                        let fired = when(&all, |e| matches!(e, Ev::Fired(_)));
                        // Once R2 has been out to the reset point, and until the next break.
                        let mut returns = false;
                        for ms in fired[0]..3000 {
                            let [was, r2] = [ms - 1, ms].map(|ms| way[ms as usize]);
                            returns = r2 <= catches || returns && r2 < told_at;
                            assert!(!returns || r2 < was || !matches!(r2_has(&all, ms), None | Some(Trigger::Off)), "nothing at {ms} ms: {}", what());
                        }
                        // One round each time the gun is ready, with the first pull after that at the latest.
                        let ready = [0].into_iter().chain(when(&all, |e| *e == Ev::Ready)).collect::<Vec<_>>();
                        let first = |r: u64| pulls.iter().copied().find(|p| *p >= r).unwrap_or(9999);
                        let frame = (1 + lag as u64) * (1000 / fps + 5) + 5;
                        for (n, r) in ready.iter().enumerate() {
                            let to = ready.get(n + 1).copied().unwrap_or(3000);
                            let rounds = fired.iter().filter(|f| (*r..to).contains(f)).count();
                            assert!(rounds == 1 && fired.iter().any(|f| (*r..=first(*r) + frame).contains(f)) || rounds == 0 && first(*r) + frame >= 3000, "{rounds} rounds from {r} ms on: {}", what());
                        }
                    }
                }
            }
        }
    }

    /// A bolt: one pulse for each of its strokes, and none for its lock.
    #[test]
    fn the_strokes_of_a_bolt_are_on_l2() {
        for (heard, strokes) in [(&[490, 910, 1140][..], 2), (&[490, 910], 2), (&[490], 1), (&[], 0)] {
            let (all, way) = Range { heard: Some(heard), ..SNIPER_RIFLE }.run(2200, &[(100, 7.6), (500, 0.0)]);
            let l2 = when(&all, |e| matches!(e, Ev::On(0, Some(_))));
            assert_eq!(l2.len(), 1 + strokes, "{}", told("a bolt", &(all, way)));
        }
    }

    /// A double-barrelled shotgun: the second barrel has a pull of its own, and with both barrels empty R2 is free.
    #[test]
    fn each_barrel_has_its_own_pull() {
        let gun = Range { clip: Some((2, 2)), loads: 5000, ..range(Kind::Barrels) };
        let (all, way) = gun.run(3000, &[(100, 8.6), (400, 0.0), (1000, 8.6), (1300, 0.0), (1900, 8.6), (2200, 0.0)]);
        let what = told("two barrels", &(all.clone(), way));
        let walls: Vec<[u8; 10]> = all.iter().filter_map(|e| if let Ev::On(1, Some(Trigger::MultiFeedback(z))) = e.1 { Some(z) } else { None }).collect();
        assert_eq!(walls, [[1, 3, 5, 7, 7, 7, 7, 0, 0, 0], [0, 0, 0, 0, 3, 8, 8, 0, 0, 0]], "{what}");
        assert_eq!((when(&all, |e| matches!(e, Ev::Fired(_))).len(), when(&all, |e| matches!(e, Ev::Caught(_))).len()), (2, 3), "{what}");
    }

    /// If the title receives R2 unchanged, the wall ends where the title fires, no push acts in front of that position,
    /// and the gun still fires once per pull.
    #[test]
    fn if_the_title_receives_r2_unchanged_the_wall_ends_where_it_fires() {
        for kind in ALL {
            for fps in [30, 60] {
                let gun = Range { tells: false, ..range(kind).at(2, 191, fps) };
                let (all, way) = gun.run(3000, &[(100, 8.6), (600, 0.0), (1900, 8.6), (2300, 0.0)]);
                let what = told(&format!("{kind:?}"), &(all.clone(), way.clone()));
                assert_eq!(when(&all, |e| matches!(e, Ev::Fired(_))).len(), 2, "{what}");
                for (ms, ev) in &all {
                    match ev {
                        Ev::On(1, Some(Trigger::MultiFeedback(z))) => assert!(z.iter().rposition(|&s| s > 0).unwrap() < 6, "{what}"),
                        Ev::On(1, Some(Trigger::Feedback { position, .. })) => assert!(*position == 8 || way[*ms as usize] < 191, "{what}"),
                        _ => {}
                    }
                }
            }
        }
    }

    /// Rounds fired while these effects are inactive, for example from a vehicle, have no effect afterwards.
    #[test]
    fn what_was_fired_out_of_a_car_is_over() {
        for kind in [Kind::Pistol, Kind::Pump] {
            let (start, mut story) = (Instant::now(), Story::NEW);
            let mut look = |ms, rounds, ago| story.step(start + Duration::from_millis(ms), &Sees { rounds, ago: Some(Duration::from_millis(ago)), ..seen(kind) }).0.on[1];
            assert!([look(0, 3, 9000), look(5, 7, 800), look(10, 7, 805)].iter().all(|on| matches!(on, Some(Trigger::MultiFeedback(_)))));
            assert!(matches!(look(15, 8, 3), Some(Trigger::Vibration { .. })));
        }
    }

    /// In slow motion the mechanism of the gun is slower as well.
    #[test]
    fn in_slow_motion_all_of_it_is_slow() {
        let slide = |pace: u8| {
            let (all, _) = Range { pace, ..PISTOL }.run(1500, &[(100, 8.0)]);
            let r2: Vec<u64> = when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::Feedback { .. }))));
            r2[1] - r2[0]
        };
        assert!((68..=94).contains(&slide(100)) && (190..=250).contains(&slide(36)), "{} {}", slide(100), slide(36));
    }

    /// Whether a gun has a stroke after its wait, and since when it can fire again. Measured timers (state, ready and
    /// wait in ms): a pump-action shotgun, one frame about every 45 ms, its third shot from a buffered pull; and a
    /// rifle that fires once per pull.
    #[test]
    fn the_timers_of_a_gun_show_whether_it_has_a_stroke() {
        const PUMP: [[f32; 3]; 28] = [
            [634.43, 254.43, 0.0], [48.07, 48.07, 0.0], [47.46, 0.0, 71.49], [95.52, 0.0, 119.56], [146.27, 0.0, 170.3], [192.32, 0.0, 216.35], [238.61, 0.0, 262.65], [285.35, 0.0, 309.39],
            [25.6, 0.0, 25.6], [73.71, 0.0, 73.71], [124.86, 0.0, 124.86], [171.3, 0.0, 171.3], [17.02, 0.0, 17.02], [64.48, 0.0, 64.48], [111.65, 11.65, 0.0],
            [48.23, 48.23, 0.0], [47.98, 0.0, 145.98], [139.12, 0.0, 237.12], [231.94, 0.0, 329.94], [46.34, 0.0, 46.34], [134.96, 0.0, 134.96], [180.25, 0.0, 180.25], [26.47, 0.0, 26.47], [72.63, 0.0, 72.63],
            [18.27, 18.27, 0.0], [45.69, 0.0, 63.96], [307.63, 0.0, 325.9], [38.5, 0.0, 38.5],
        ];
        const RIFLE: [[f32; 3]; 8] = [[650.29, 650.29, 21.35], [66.67, 66.67, 0.0], [66.67, 0.0, 100.0], [133.33, 0.0, 166.67], [264.93, 0.0, 298.26], [324.98, 58.32, 0.0], [391.65, 124.98, 0.0], [704.96, 438.3, 0.0]];
        let start = Instant::now();
        let run = |frames: &[[f32; 3]], loads: bool| {
            let mut says = Says::new(start, 1, frames[0], None);
            let seen: Vec<(bool, u8)> = frames[1..].iter().map(|times| { says.step(start, times.map(|t| t / 1000.0), loads); (says.ready, says.waits) }).collect();
            (says.pumps, seen)
        };
        let (pumps, seen) = run(&PUMP, false);
        assert_eq!(pumps, Some(true));
        assert_eq!([0, 1, 6, 7, 10, 11, 12, 13, 14, 15, 23, 24, 26].map(|n| seen[n]), [
            (false, 0), (false, 1), (false, 1), (false, 2), (false, 2), (false, 3), (false, 3), (true, 0), (false, 0), (false, 1), (false, 0), (false, 1), (false, 2),
        ], "fired, the wait, back, home, ready; again; and out of the way home by a pull that was kept");
        // One shot without a stroke is not conclusive: it may have been the last shell.
        let (pumps, seen) = run(&RIFLE, false);
        assert_eq!((pumps, seen[0], seen[1], seen[4]), (None, (false, 0), (false, 1), (true, 0)));
        assert_eq!(run(&[&RIFLE[..], &RIFLE[1..]].concat(), false).0, Some(false));
        assert_eq!(run(&[&PUMP[..15], &RIFLE[1..], &PUMP[1..15]].concat(), false).0, Some(true));
        assert_eq!(run(&PUMP, true).0, None, "no result during a reload");
    }

    /// Which guns have an effect sequence; revolvers and thrown weapons have none.
    #[test]
    fn each_gun_has_its_kind() {
        use group as g;
        let of = |group, hash| Kind::of(group, hash, None);
        assert_eq!([of(g::PISTOL, 0x362C_337E), of(g::PISTOL, 0x29EB_8AE0), of(g::PISTOL, 0x6370_1876)], [Some(Kind::Pistol), Some(Kind::Heavy), Some(Kind::Single)]);
        assert_eq!([of(g::RIFLE, 0xCF33_9C0D), of(g::RIFLE, 0x298D_4E30), of(g::SMG, 0x58A6_DAA2)], [Some(Kind::Marksman), Some(Kind::Assault), Some(Kind::Smg)]);
        assert_eq!([None, Some(true), Some(false)].map(|pumps| Kind::of(g::SHOTGUN, 0xF238_661C, pumps)), [Some(Kind::Pump), Some(Kind::Pump), Some(Kind::Loader)]);
        assert_eq!([None, Some(false)].map(|pumps| Kind::of(g::SHOTGUN, 0xDD26_FA33, pumps)), [Some(Kind::Barrels); 2]);
        assert_eq!([of(g::SNIPER, 0x2F82_4957), of(g::SNIPER, 0xF6F0_83A9)], [Some(Kind::Bolt), Some(Kind::Anti)]);
        assert_eq!([of(g::MG, 0xD188_2243), of(g::SHOTGUN, 0x6231_5124), of(g::LAUNCHER, 0x7115_D13A), of(g::LAUNCHER, 0x1FEF_3CBD), of(g::LAUNCHER, trigger::BULLHEAD)], [Kind::Machine, Kind::Repeats, Kind::Grenades, Kind::Rocket, Kind::Speargun].map(Some));
        for group in [g::REVOLVER, g::THROWN, g::MELEE, 0] {
            assert_eq!(of(group, 0x796A_1F2A), None, "{group:#x}");
        }
        // Every kind has one option, and all its values are within the controller's range.
        for kind in ALL.into_iter().chain(ON.map(|on| on.0)) {
            let make = kind.make();
            assert!(kind.special() < HOW_MANY && make.pull.iter().all(|&s| s <= 8) && make.pull.iter().any(|&s| s > 0));
            let more = (1..12).flat_map(|row| { let (round, left) = kind.burst(row); round.into_iter().chain(left) });
            let kicks = (1..12).flat_map(|row| kind.burst(row).0).filter(|b| b.lasts > 0 && b.hz == 0);
            assert!(kicks.into_iter().all(|b| kind.special() == SHOTGUN || u32::from(b.to) * 255 / 9 > u32::from(make.catches) + 6), "{kind:?}: a kick is no release");
            assert!(make.round.into_iter().chain(make.left).chain([make.tick]).chain(more).all(|b| b.lasts == 0 || (1..=8).contains(&b.hard) && b.lasts >= 12), "{kind:?}");
            for level in 1..3 {
                let more = |b: &Beat| { let [a, b] = [push(*b, level), push(*b, level + 1)]; u32::from(b.hard) * u32::from(b.lasts) > u32::from(a.hard) * u32::from(a.lasts) };
                assert!(more(&make.round[0]) && (0..9).all(|s| weight(s, level) <= weight(s, level + 1)), "{kind:?}: stronger is stronger");
            }
        }
    }

    /// An automatic weapon fires as long as R2 is held, however strong its kick is, with a single break. Each round has
    /// its push, followed by a pause; the first one is the strongest. It stops on release, with every launcher and at
    /// every rate of fire.
    #[test]
    fn automatic_weapons_kick_with_each_round_until_the_release() {
        for (kind, gap) in ON {
            for level in 1..=3 {
                for (takes, fps) in [(101, 24), (191, 30), (101, 60), (191, 144)] {
                    for more in [0.5f32, 2.0, 4.5] {
                        let gun = Range { kind, gap, ..RIFLE }.at(level, takes, fps);
                        let hard = holds(kind, level) + more;
                        // After the break, the finger holds R2 with less force.
                        let held = (0.7 * hard).max(4.5);
                        let (all, way) = gun.run(2600, &[(100, hard), (420, held), (1500, 0.0)]);
                        let what = || format!("{kind:?} {level}, a round each {gap} ms, taken at {takes}, {fps} fps, {hard} N\n{}", told("", &(all.clone(), way.clone())));
                        let fired = when(&all, |e| matches!(e, Ev::Fired(_)));
                        assert_eq!((when(&all, |e| matches!(e, Ev::Broke(_))).len(), when(&all, |e| matches!(e, Ev::Caught(_))).len()), (1, 1), "one break: {}", what());
                        // As many rounds as the time allows: no kick interrupts the fire.
                        let frame = 1000 / fps + 4;
                        assert!(fired.len() as u64 + 1 >= (1500 - fired[0]) / (gap.div_ceil(1000 / fps) * frame) - 1, "{}", what());
                        assert!(*fired.last().unwrap() < 1500 + 130 + frame, "it stops: {}", what());
                        if gap < 60 {
                            // Too fast for separate pushes: the controller's vibration from the second round on, and
                            // the wall again afterwards.
                            assert!(all.iter().any(|e| matches!(e.1, Ev::On(1, Some(Trigger::Vibration { .. })))) && all.iter().rev().find(|e| matches!(e.1, Ev::On(1, _))).is_some_and(|e| matches!(e.1, Ev::On(1, Some(Trigger::MultiFeedback(_))))), "{}", what());
                            continue;
                        }
                        let ons: Vec<(u64, Option<Trigger>)> = all.iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some((e.0, on)) } else { None }).collect();
                        let strong = |on: Option<Trigger>| match on {
                            Some(Trigger::Feedback { position, strength }) if position > SPRING.0 => strength,
                            _ => 0,
                        };
                        let mut kicks = Vec::new();
                        // Without the rounds fired during the release, whose push depends on the position of R2.
                        for f in fired.iter().filter(|f| **f < 1490) {
                            // The first kick may wait until the finger has moved in.
                            let late = if *f == fired[0] { u64::from(GIVES) } else { 0 };
                            let n = ons.iter().position(|(ms, on)| (f + 1..f + 12 + late * 11 / 10).contains(ms) && strong(*on) > 0).unwrap_or_else(|| panic!("no kick at {f}: {}", what()));
                            let lasts = ons.get(n + 1).map_or(0, |next| next.0 - ons[n].0);
                            assert!(lasts > 0 && lasts <= (gap * 7 / 10).max(20), "a pause after {f}: {lasts} ms: {}", what());
                            // Strength, duration and distance.
                            let Some(Trigger::Feedback { position, .. }) = ons[n].1 else { unreachable!() };
                            kicks.push(u32::from(strong(ons[n].1)) * lasts as u32 * u32::from(10 - position));
                        }
                        // At the level "strong", every kick has the controller's maximum strength.
                        assert!((kind == Kind::Repeats || level == 3 || kicks[1..].iter().all(|k| 10 * k <= 12 * kicks[0])) && kicks[2..].iter().any(|k| *k != kicks[2]), "the first is the hardest, and they are not alike: {kicks:?} {}", what());
                    }
                }
            }
        }
    }

    /// Bursts limited by another mod: a click marks the end of the burst, and R2 is free until it is released. The next
    /// pull starts with a first round again.
    #[test]
    fn the_end_of_a_burst_is_a_click() {
        let (all, way) = Range { on: Some(3), ..RIFLE }.run(2600, &[(100, 7.0), (1200, 0.0), (1600, 7.0), (2300, 0.0)]);
        let what = told("three at a time", &(all.clone(), way));
        let fired = when(&all, |e| matches!(e, Ev::Fired(_)));
        assert_eq!(fired.len(), 6, "{what}");
        let pushes: Vec<(u64, u8)> = all.iter().filter_map(|e| if let Ev::On(1, Some(Trigger::Feedback { strength, .. })) = e.1 { Some((e.0, strength)) } else { None }).collect();
        for burst in fired.chunks(3) {
            let after: Vec<u64> = pushes.iter().map(|p| p.0).filter(|p| (burst[2] + 100..burst[2] + 450).contains(p)).collect();
            assert_eq!(after.len(), 1, "{what}");
        }
        let way = |f: u64| all.iter().find_map(|e| if let (true, Ev::On(1, Some(Trigger::Feedback { position, .. }))) = (e.0 > f, e.1) { Some(position) } else { None }).unwrap();
        assert!(way(fired[0]) < way(fired[1]) && way(fired[1]) < way(fired[2]) && way(fired[3]) < way(fired[4]), "the first of each goes furthest: {what}");
    }

    /// The pull gets lighter with the last rounds of a magazine; after the last one the slide stays open and R2 is
    /// free. A click marks the end of the reload, and the first pull after it is heavier. A gun without an effect
    /// sequence has the same effects, except that feel.rs scales its pull.
    #[test]
    fn a_magazine_ends_and_another_one_begins() {
        let ways: Vec<(u64, f32)> = (0..6).flat_map(|n| [(100 + 500 * n, 9.0), (350 + 500 * n, 0.0)]).chain([(5200, 9.0), (5400, 0.0)]).collect();
        let gun = Range { clip: Some((6, 15)), magazine: 2, ..PISTOL };
        let (all, way) = gun.run(6000, &ways);
        let what = told("six are left", &(all.clone(), way));
        let walls: Vec<(u64, u8)> = all.iter().filter_map(|e| if let Ev::On(1, Some(Trigger::MultiFeedback(z))) = e.1 { Some((e.0, z[5])) } else { None }).collect();
        // Six, five, four rounds left; three, two, one; the first of a full magazine, and the next one.
        assert_eq!(walls.iter().map(|w| w.1).collect::<Vec<_>>(), [5, 5, 5, 4, 3, 2, 7, 5], "{what}");
        let last = when(&all, |e| matches!(e, Ev::Fired(_)))[5];
        let loaded = when(&all, |e| *e == Ev::Loads(false))[0];
        let after: Vec<(u64, Option<Trigger>)> = all.iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some((e.0, on)) } else { None }).filter(|e| e.0 > last).skip_while(|e| e.1 == Some(Trigger::Off)).collect();
        assert!(matches!(after[..5], [
            (_, Some(Trigger::Feedback { strength: 8, .. })), (_, Some(Trigger::Off)), (back, Some(Trigger::Vibration { amplitude: 8, .. })), (_, Some(Trigger::Off)), (click, Some(Trigger::Vibration { .. })),
        ] if back < last + 112 && (loaded..loaded + 60).contains(&click)), "{what}");
        // Without an effect sequence: the pulse of the last round, R2 free, the click, and nothing else.
        let (all, way) = Range { level: 0, ..gun }.run(6000, &ways);
        let what = told("without a story", &(all.clone(), way));
        let r2: Vec<Option<Trigger>> = all.iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some(on) } else { None }).collect();
        assert!(matches!(r2[..], [Some(Trigger::Vibration { amplitude: 8, .. }), None, Some(Trigger::Off), Some(Trigger::Vibration { .. }), None] | [Some(Trigger::Vibration { amplitude: 8, .. }), Some(Trigger::Off), Some(Trigger::Vibration { .. }), None]), "{what}");
        // Its pull in percent: higher after a reload, lower with the last rounds.
        let story = Story { fresh: true, ..Story::NEW };
        let sees = |clip| Sees { level: 0, magazine: 2, clip, ..seen(Kind::Pistol) };
        assert_eq!([None, Some((9, 15)), Some((3, 15)), Some((1, 15)), Some((0, 15)), Some((1, 2))].map(|clip| story.heavy(&sees(clip))), [130, 130, 82, 45, 130, 130]);
        assert_eq!(story.heavy(&Sees { kind: Kind::Rocket, ..sees(None) }), 100);
        assert_eq!(Story::NEW.heavy(&sees(Some((9, 15)))), 100);
    }

    fn seen(kind: Kind) -> Sees {
        Sees {
            hash: 1, kind, level: 2, magazine: 0, pulse: 0, quiet: false, strikes: 0, strike: None, pulls: [255, 0], did: Did::default(), tells: true, place: 191, shot: Shot::USUAL, drawn: true, rounds: 0, ago: None, ready: Some(true), loads: false,
            clip: None, still: false, rate: None, scope: false, focus: false, ahead: false, due: false, whole: false, fired: None, strokes: None, pumps: 0, behind: 0, pace: 100,
        }
    }

    /// The last rounds of an automatic weapon rattle: a second, weaker pulse after each push, stronger from round to
    /// round.
    #[test]
    fn the_last_of_a_burst_rattle() {
        let (all, way) = Range { clip: Some((12, 30)), magazine: 2, ..RIFLE }.run(2600, &[(100, 7.0)]);
        let what = told("twelve are left", &(all.clone(), way));
        let fired = when(&all, |e| matches!(e, Ev::Fired(_)));
        let pushes: Vec<(u64, u8)> = all.iter().filter_map(|e| if let Ev::On(1, Some(Trigger::Feedback { strength, .. })) = e.1 { Some((e.0, strength)) } else { None }).collect();
        let beats: Vec<Vec<u8>> = fired.iter().take(12).enumerate().map(|(n, f)| pushes.iter().filter(|p| p.0 > *f && p.0 < fired.get(n + 1).copied().unwrap_or(f + 300)).map(|p| p.1).collect()).collect();
        // A fifth of 30: the rounds that leave six to one in the magazine.
        assert!(beats[..5].iter().all(|b| b.len() == 1) && beats[5..11].iter().all(|b| b.len() == 2), "{beats:?} {what}");
        assert!(beats[5][1] < beats[10][1], "{beats:?}");
        let back = |all: &[(u64, Ev)]| when(all, |e| matches!(e, Ev::On(1, Some(Trigger::Vibration { position: 0, .. }))));
        assert!(matches!(back(&all)[..], [at] if (fired[11] + 40..fired[11] + 90).contains(&at)), "its bolt stays back: {what}");
        // With recoil in the grips, each push waits until the grips play the round, and the other effects follow it:
        // the rattle belongs to the same rounds, and the open bolt comes after the last push, not before.
        let (hands, way) = Range { clip: Some((12, 30)), magazine: 2, palm: 78, ..RIFLE }.run(2600, &[(100, 7.0)]);
        let told_so = told("twelve are left, with recoil in the grips", &(hands.clone(), way));
        let fired_so = when(&hands, |e| matches!(e, Ev::Fired(_)));
        let first = |f: u64| hands.iter().find(|e| e.0 > f + 60 && matches!(e.1, Ev::On(1, Some(Trigger::Feedback { .. })))).unwrap().0;
        assert!(fired_so[1..].iter().all(|f| (f + 78..f + 92).contains(&first(*f))), "{told_so}");
        let small = hands.iter().filter(|e| e.0 < fired_so[11] + 130 && matches!(e.1, Ev::On(1, Some(Trigger::Feedback { position: 8, strength: 4..=7 })))).count();
        assert!((6..=9).contains(&small) && matches!(back(&hands)[..], [at] if (fired_so[11] + 118..fired_so[11] + 170).contains(&at)), "{small} {told_so}");
        // After the pulse of the open bolt there is nothing until the release.
        let after = all.iter().filter(|e| e.0 > fired[11] + 60 && matches!(e.1, Ev::On(1, Some(Trigger::Feedback { .. })))).count();
        assert_eq!(after, 0, "{what}");
    }

    /// With a silencer the kick has half the strength; the pulses of the mechanism are unchanged.
    #[test]
    fn a_silencer_takes_the_shot_and_leaves_the_slide() {
        let kicks = |gun: Range| -> Vec<(u64, u8)> {
            let ons: Vec<(u64, Option<Trigger>)> = gun.run(700, &[(100, 8.0)]).0.into_iter().filter_map(|e| if let Ev::On(1, on) = e.1 { Some((e.0, on)) } else { None }).collect();
            ons.windows(2).filter_map(|w| if let Some(Trigger::Feedback { strength, .. }) = w[0].1 { Some((w[1].0 - w[0].0, strength)) } else { None }).collect()
        };
        let [loud, quiet] = [false, true].map(|quiet| kicks(Range { quiet, ..PISTOL }));
        assert!(loud.len() == 2 && quiet.len() == 2 && quiet[0].0 < loud[0].0 && 2 * quiet[0].1 <= loud[0].1 + 1 && quiet[1].1 == loud[1].1, "{loud:?} {quiet:?}");
        let [loud, quiet] = [false, true].map(|quiet| kicks(Range { quiet, ..RIFLE }));
        assert!(loud.len() > 3 && loud.iter().zip(&quiet).all(|(l, q)| q.1 < l.1), "{loud:?} {quiet:?}");
    }

    /// Heartbeat while aiming through a scope: two pulses per beat, only at the end of L2's travel, slower and weaker
    /// until it ends. A shot starts it again, and it never replaces the gun's own pulses on L2.
    #[test]
    fn the_heartbeat_slows_down_in_the_scope() {
        let l2 = |gun: Range, ms: u64, finger: Finger| -> Vec<(u64, u8)> {
            gun.run(ms, finger).0.into_iter().filter_map(|e| if let Ev::On(0, Some(Trigger::Feedback { position: 8, strength })) = e.1 { Some((e.0, strength)) } else { None }).collect()
        };
        let gun = Range { pulse: 2, ..SNIPER_RIFLE };
        let beats = l2(gun, 30_000, &[]);
        let turns: Vec<u64> = beats.chunks(2).map(|b| b[0].0).collect();
        assert!((8..24).contains(&turns.len()) && *turns.last().unwrap() < 16_000, "{beats:?}");
        assert!(turns.windows(3).all(|w| w[2] - w[1] + 12 >= w[1] - w[0]) && turns[1] - turns[0] < 680 && turns[turns.len() - 1] - turns[turns.len() - 2] > 850, "{turns:?}");
        assert!(beats.windows(3).all(|w| w[2].1 <= w[0].1) && beats[0].1 == 5 && beats.last().unwrap().1 <= 2, "{beats:?}");
        // The kick and the strokes of the bolt, then the heartbeat again.
        let shot = l2(gun, 26_000, &[(20_000, 8.0), (20_400, 0.0)]);
        assert!(shot.iter().filter(|b| b.0 > 20_000).count() > 8, "{shot:?}");
        assert!(l2(Range { l2: 180, ..gun }, 5000, &[]).is_empty() && l2(Range { pulse: 0, ..gun }, 5000, &[]).is_empty());
        assert!(!l2(Range { level: 0, ..gun }, 5000, &[]).is_empty(), "also with a gun without a sequence");
        // Leaving the scope and aiming through it again starts the heartbeat from the beginning.
        let (start, mut story) = (Instant::now(), Story::NEW);
        let mut look = |ms: u64| story.step(start + Duration::from_millis(ms), &Sees { pulse: 2, scope: true, ..seen(Kind::Bolt) }).0.on[0].is_some();
        let mut many = |from: u64| (from..from + 3000).step_by(5).filter(|ms| look(*ms)).count();
        assert_eq!([many(0) > 40, many(20_000) > 40], [true; 2]);
        // In Focus the heart beats in the grips instead. Afterwards this one goes on where it would be by then.
        let mut story = Story::NEW;
        let mut pulses = |from: u64, focus: bool| -> Vec<u8> {
            let on = (from..from + 4000).step_by(5).map(|ms| story.step(start + Duration::from_millis(ms), &Sees { pulse: 2, scope: true, focus, ..seen(Kind::Bolt) }).0.on[0]);
            on.filter_map(|on| if let Some(Trigger::Feedback { strength, .. }) = on { Some(strength) } else { None }).collect()
        };
        let [before, during, after] = [(0, false), (4000, true), (8000, false)].map(|(from, focus)| pulses(from, focus));
        assert!(before.iter().max() > after.iter().max() && !after.is_empty() && during.is_empty(), "{before:?} {during:?} {after:?}");
        assert!(l2(Range { pulse: 1, ..gun }, 3000, &[])[0].1 < beats[0].1 && l2(Range { pulse: 3, ..gun }, 3000, &[])[0].1 > beats[0].1);
    }

    /// Hit feedback on L2, shortly after the kick on R2: a tick, stronger with more damage; two pulses for a ped that
    /// falls; one more for a headshot. With any gun, with priority over the gun's own pulses there, and once per hit.
    #[test]
    fn the_effect_of_a_round_is_felt_on_l2() {
        let l2 = |gun: Sees, strikes: &[(u64, Strike)]| -> Vec<(u64, u8)> {
            let (start, mut story, mut was, mut all) = (Instant::now(), Story::NEW, None, Vec::new());
            for ms in (0..1200u64).step_by(5) {
                let strike = strikes.iter().rposition(|s| s.0 <= ms).map(|n| (n as u32 + 1, strikes[n].1));
                let on = story.step(start + Duration::from_millis(ms), &Sees { strike, rounds: 1 + u32::from(ms >= 100), ago: Some(Duration::from_millis(if ms >= 100 { ms - 100 } else { 5000 })), ..gun }).0.on[0];
                if on != was && let Some(Trigger::Feedback { position: 8, strength }) = on { all.push((ms, strength)) }
                was = on;
            }
            all
        };
        let gun = Sees { strikes: 2, ..seen(Kind::Pistol) };
        let [small, large, falls, head] = [Strike::Hurts(5), Strike::Hurts(60), Strike::Falls(false), Strike::Falls(true)].map(|is| l2(gun, &[(110, is)]));
        assert!(small.len() == 1 && (142..=155).contains(&small[0].0) && large.len() == 1 && large[0].1 > small[0].1 + 2, "{small:?} {large:?}");
        assert!(falls.len() == 2 && head.len() == 3 && head[1].0 - head[0].0 < 60 && head[2].0 - head[0].0 > 150, "{falls:?} {head:?}");
        // A distant hit: at the time of the hit.
        assert_eq!(l2(gun, &[(400, Strike::Hurts(50))])[0].0, 400);
        for other in [Sees { level: 0, ..gun }, Sees { strikes: 1, ..gun }] {
            assert_eq!(l2(other, &[(110, Strike::Hurts(60))]).len(), 1);
        }
        assert!(l2(Sees { strikes: 0, ..gun }, &[(110, Strike::Hurts(60))]).is_empty() && l2(gun, &[(0, Strike::Falls(true))]).is_empty(), "events before the gun was drawn do not count");
        // Together with the kicks of a machine gun on L2.
        let machine = Sees { rate: Some(10), ..Sees { strikes: 2, ..seen(Kind::Machine) } };
        assert_eq!((l2(machine, &[]).len(), l2(machine, &[(110, Strike::Falls(false))]).iter().filter(|b| b.1 == 8).count()), (1, 1));
    }

    /// After a flashbang both triggers tremble, irregularly and independently of each other, fading out. Walls are
    /// replaced during that time; the pulses of the gun are not.
    #[test]
    fn after_a_flashbang_both_triggers_tremble_without_walls() {
        let mut tremble = Tremble::NEW;
        let of = |t: Trigger| if let Trigger::Vibration { position: 0, amplitude, frequency } = t { (amplitude, frequency) } else { panic!("{t:?}") };
        let all: Vec<Option<[(u8, u8); 2]>> = (0..1500u64).step_by(5).map(|ms| tremble.step(1000 + ms, 1.0 - ms as f32 / 1500.0, 2).map(|both| both.map(of))).collect();
        let lasts = all.iter().position(Option::is_none).unwrap();
        assert!((150..260).contains(&lasts) && all[lasts..].iter().all(Option::is_none), "{lasts}");
        let of = |i: usize| -> Vec<(u8, u8)> { let mut v: Vec<(u8, u8)> = all[..lasts].iter().map(|a| a.unwrap()[i]).collect(); v.dedup(); v };
        for i in 0..2 {
            assert!(of(i).len() >= 5 && of(i).iter().all(|(a, hz)| (2..=5).contains(a) && (6..=12).contains(hz)), "{:?}", of(i));
        }
        assert_ne!(of(0), of(1));
        let most = |all: &[Option<[(u8, u8); 2]>]| all.iter().map(|a| a.unwrap()[0].0).max();
        assert!(most(&all[..60]) > most(&all[lasts - 40..lasts]), "fainter");
        assert!(tremble.step(9000, 1.0, 0).is_none() && tremble.step(9000, 0.0, 3).is_none());
        let shakes = tremble.step(9000, 1.0, 2);
        let [wall, push] = [Trigger::MultiFeedback([5; 10]), Trigger::Feedback { position: 7, strength: 8 }].map(Some);
        let on = |on, kick| over(Tale { on, ..Tale::default() }, shakes, kick).on;
        let both = shakes.map(|s| s.map(Some)).unwrap();
        assert_eq!([on([None, wall], false), on([push, Some(Trigger::Off)], false), on([None, push], false), on([None, None], true)], [both, [push, both[1]], [both[0], push], [both[0], None]]);
        assert_eq!(over(Tale { on: [None, wall], ..Tale::default() }, None, false).on, [None, wall]);
    }

    /// A machine gun that has fired for long ticks while it cools, with the trigger at rest; not after a few rounds.
    #[test]
    fn a_hot_barrel_ticks_as_it_cools() {
        let gun = Range { kind: Kind::Machine, ..RIFLE };
        let ticks = |fires: u64| {
            let (all, _) = gun.run(fires + 5000, &[(100, 9.0), (100 + fires, 0.0)]);
            when(&all, |e| matches!(e, Ev::On(1, Some(Trigger::Vibration { .. })))).into_iter().filter(|t| *t > 100 + fires + 400).count()
        };
        assert_eq!([ticks(1000), ticks(3600)], [0, 4]);
    }

    /// The title's count of the rounds left is ignored until it was one lower after a round. It may be up to three
    /// frames late. The magazine size is the highest count seen.
    #[test]
    fn the_round_count_is_used_once_it_has_decreased() {
        let mut clip = Clip::NEW;
        let mut run = |frames: &[(u32, bool)]| -> Vec<Option<(u32, u32)>> { frames.iter().map(|&(says, new)| { clip.step(7, says, new); clip.now.map(|n| (n.1, n.2)) }).collect() };
        assert_eq!(run(&[(15, false), (15, true), (14, false), (14, false)]), [None, None, Some((14, 15)), Some((14, 15))], "a frame late");
        assert_eq!(run(&[(13, true), (13, false)]), [Some((13, 15)); 2], "in the same frame");
        assert_eq!(run(&[(13, true), (13, false), (12, true), (11, false)]), [Some((12, 15)), Some((12, 15)), Some((11, 15)), Some((11, 15))], "one after the other");
        assert_eq!(run(&[(16, false), (16, true)]), [Some((16, 16)), Some((15, 16))]);
        // Another gun whose count never decreases: it is soon ignored.
        clip.step(8, 3, false);
        assert_eq!((clip.now, clip.whole.len()), (Some((8, 3, 3)), 2));
        for _ in 0..4 {
            clip.step(8, 3, true);
            (0..4).for_each(|_| clip.step(8, 3, false));
        }
        assert_eq!(clip.now, None);
        assert_eq!([2, 5, 8, 15, 17, 30, 100].map(lasts), [0, 1, 1, 3, 3, 6, 8]);
    }

    #[test]
    #[ignore = "only prints values"]
    fn print_the_effect_sequences() {
        let slow = [(100, 4.4), (400, 5.2), (700, 6.2), (1100, 0.0)];
        for kind in ALL.into_iter().chain([Kind::Smg, Kind::Assault, Kind::Machine, Kind::Repeats]) {
            eprintln!("{kind:?}: {}", [1, 2, 3].map(|level| format!("{:?} told at {}", wall(kind, level).0, wall(kind, level).1)).join("   "));
        }
        eprintln!("{}", told("a pistol, slowly", &PISTOL.run(1600, &slow)));
        let taps = [(100, 7.0), (330, 0.4), (420, 7.0), (640, 0.4), (730, 7.0), (900, 0.0)];
        eprintln!("{}", told("a pistol, three times in a row", &PISTOL.run(1500, &taps)));
        eprintln!("{}", told("a pump gun", &PUMP_GUN.run(1800, &[(100, 8.0), (500, 0.0)])));
        eprintln!("{}", told("a sniper rifle", &SNIPER_RIFLE.run(2200, &[(100, 3.0), (900, 8.0), (1300, 0.0)])));
        eprintln!("{}", told("a rifle that fires on, the last twelve", &Range { clip: Some((12, 30)), magazine: 2, ..RIFLE }.run(3600, &[(100, 7.0), (1700, 0.0)])));
        eprintln!("{}", told("a sniper rifle at the strongest, pulled again before the bolt is home", &SNIPER_RIFLE.at(3, 191, 30).run(2600, &[(100, 9.4), (420, 0.0), (700, 9.4), (900, 0.0), (1100, 9.4), (1700, 0.0)])));
        eprintln!("{}", told("an SMG", &Range { kind: Kind::Smg, gap: 67, ..RIFLE }.run(900, &[(100, 6.0), (500, 0.0)])));
        eprintln!("{}", told("a machine gun", &Range { kind: Kind::Machine, ..RIFLE }.run(900, &[(100, 9.0), (650, 0.0)])));
        eprintln!("{}", told("a rocket", &range(Kind::Rocket).run(1500, &[(100, 9.5), (900, 0.0)])));
        eprintln!("{}", told("a speargun", &range(Kind::Speargun).run(1500, &[(100, 7.5), (700, 0.0)])));
    }
}
