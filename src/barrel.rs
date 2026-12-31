//! The supporting hand while the player aims: L2 holds the barrel.
//!
//! - Each round pushes the barrel up. In a burst the resistance of L2 rises from round to round, up to a limit for each kind of gun, and
//!   sinks within a third of a second after the last one. A rifle adds a kick for each round to that. At the rate of a submachine gun the
//!   kicks would merge into a hum: it has the pressure alone. A gun that fires one round per pull gives one short push for each of them.
//! - A hit that the player takes while aiming pulls the barrel aside: one short hard push.
//! - A heavier gun that is brought into the sights ([`trigger::sights`]) comes to rest at the shoulder: one click after L2 has given way.
//!
//! A push must not end the aim. The title aims from a certain position of L2 on, which differs between launchers: with some of them it is
//! at three quarters of the travel. It is determined at run time ([`poll`]), and all pushes act behind it only ([`from`]).
//!
//! With the second stage of L2 (second.rs), L2 has the effects of that stage only: a push would move the finger off its wall.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::trigger::{self, Trigger, group};
use crate::vh::Api;

/// The effect on L2 for the present state.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Hand {
    pub on: Option<Trigger>,
}

impl Hand {
    /// The effect on L2 together with that of the gun's own sequence (`own`, magic.rs): a push of it is felt on top of the pressure.
    /// Vibrations stay alone, as does the wall of the second stage. None: `own` stays.
    pub(crate) fn over(self, own: Option<Trigger>) -> Option<Trigger> {
        match (self.on?, own) {
            (on, None | Some(Trigger::Off)) => Some(on),
            (Trigger::Feedback { position, strength }, Some(Trigger::Feedback { strength: hard, .. })) => {
                Some(Trigger::Feedback { position, strength: hard.max(strength + KICK.0).min(8) })
            }
            _ => None,
        }
    }
}

/// For each kind of gun that fires on while R2 is held: how much of its climb one round adds, and the strongest resistance (1 to 8).
fn climbs(group: u32) -> (f32, u8) {
    match group {
        group::RIFLE | group::REPEATER => (0.10, 5),
        group::MG | group::HEAVY => (0.07, 6),
        _ => (0.08, 4),
    }
}

/// The kick of each round of an automatic rifle on top of that: what it adds, and its duration (ms). A machine gun has kicks of its own on
/// L2 (magic.rs), to which the same is added ([`Hand::over`]).
const KICK: (u8, u64) = (2, 32);

fn kicks(group: u32) -> bool {
    matches!(group, group::RIFLE | group::REPEATER)
}

/// The push of a single round: its strength (1 to 8) and its duration (ms). None: the gun has a push of its own on L2 (magic.rs), followed
/// by the strokes of its pump or its bolt.
fn pushes(group: u32) -> Option<(u8, u64)> {
    match group {
        group::PISTOL | group::SMG => Some((4, 46)),
        group::RIFLE | group::REPEATER => Some((5, 60)),
        _ => None,
    }
}

/// How long the climb remains after a round (ms), and in which time all of it sinks (s). Both are longer in slow motion.
const HOLDS: u64 = 130;
const SINKS: f32 = 0.35;
/// The parts of a hit: strength and duration (ms); and the shortest time between two hits (ms).
const JERK: [(u8, u64); 2] = [(8, 60), (4, 70)];
const APART: u64 = 260;
/// L2 counts as held from this position on, and as released below this one (0 to 255).
const HELD: u8 = 110;
const LET_GO: u8 = 40;
/// Time from the moment in which L2 has given way until the stock rests, for a rifle and for a heavy gun (ms); and that click.
const RISES: [u64; 2] = [110, 200];
const RESTS: (u8, u64) = (6, 24);

/// Number of hits that the player has taken from a weapon (hurt.rs).
static STRUCK: AtomicU32 = AtomicU32::new(0);

/// Called by the script as the player takes a hit from a weapon.
pub(crate) fn struck() {
    STRUCK.fetch_add(1, Relaxed);
}

/// Whether the hits that the player takes are needed for an effect here.
pub(crate) fn wants_hits() -> bool {
    let o = crate::settings::options();
    o.guns && o.jerk > 0
}

/// The lowest position of L2 at which the title was seen to begin to aim in this run of the game (0 to 255; 255 until then). The position
/// from which on it aims is not above that one.
static AIMS_BY: AtomicU16 = AtomicU16::new(255);
/// Distance kept from it: L2 is less exact while it is being pushed.
const MARGIN: u16 = 15;

/// The zone from which on L2 is pushed.
fn from(aims_by: u16) -> u8 {
    (10 * (aims_by + MARGIN)).div_ceil(255).clamp(5, 8) as u8
}

/// Determines from the frames of the script where the title begins to aim.
struct Learns {
    aimed: bool,
    /// The position in the frame in which it has begun. It counts only if L2 was still being pressed: the title has seen an earlier one.
    now: Option<u8>,
}

impl Learns {
    /// One frame with L2 at `l2`; `aims`: the title's aim input is active. Returns a position at which it is.
    fn step(&mut self, l2: u8, aims: bool) -> Option<u8> {
        let aimed = std::mem::replace(&mut self.aimed, aims);
        let was = std::mem::replace(&mut self.now, (aims && !aimed).then_some(l2));
        was.filter(|&was| was > 0 && aims && l2 >= was)
    }
}

/// Called by the script, every frame with a gun in hand. `aims`: the title's aim input, if known.
pub(crate) fn poll(l2: u8, aims: Option<bool>) {
    static LEARNS: Mutex<Learns> = Mutex::new(Learns { aimed: true, now: None });
    // While the title receives another position than that of L2, it cannot be determined.
    let Some(aims) = aims.filter(|_| !crate::settings::aim_focus()) else { return };
    if let Some(by) = LEARNS.lock().unwrap_or_else(|e| e.into_inner()).step(l2, aims) {
        AIMS_BY.fetch_min(by.into(), Relaxed);
    }
}

/// Whether any of these effects needs the frames of the script.
pub(crate) fn wanted() -> bool {
    let o = crate::settings::options();
    o.guns && (o.climb > 0 || o.jerk > 0 || o.aim == trigger::INTO_THE_SIGHTS)
}

/// GET_CONTROL_NORMAL (pad 0, control) -> float, and INPUT_AIM: see shot.rs.
pub(crate) fn aims(api: &Api, normal: u64, control: u64) -> Option<bool> {
    api.has(normal).then(|| f32::from_bits(api.ask(normal, &[0, control])[0] as u32) > 0.0)
}

/// A strength at the level of its option (1 light, 2 normal, 3 strong).
fn at_level(hard: f32, level: u8) -> u8 {
    (hard * [0.0, 0.6, 1.0, 1.35][usize::from(level.min(3))]).round().clamp(1.0, 8.0) as u8
}

/// What is needed of the present state.
#[derive(Clone, Copy, Debug)]
struct Sees {
    /// The gun in hand, its group, and whether it fires on while R2 is held.
    hash: u32,
    group: u32,
    fires_on: bool,
    /// The gun can be aimed now; position of L2 (0 to 255).
    drawn: bool,
    l2: u8,
    rounds: u32,
    struck: u32,
    from: u8,
    /// How much slower the title's time passes (1: not slower).
    slow: f32,
    /// Levels of the options for the rounds and for the hits (0: off); and whether L2 has the break of [`trigger::sights`].
    climb: u8,
    jerk: u8,
    sights: bool,
}

struct Barrel {
    last: Option<Instant>,
    hash: u32,
    rounds: u32,
    struck: u32,
    /// How far the barrel has climbed (0 to 1); the time of the last round and of the last hit.
    climb: f32,
    fired: Option<Instant>,
    hit: Option<Instant>,
    /// Since when L2 is held; and whether that is over for the click of the stock.
    held: Option<Instant>,
    rested: bool,
}

impl Barrel {
    const NEW: Self = Self { last: None, hash: 0, rounds: 0, struck: 0, climb: 0.0, fired: None, hit: None, held: None, rested: true };

    fn step(&mut self, at: Instant, sees: &Sees) -> Option<Trigger> {
        let took = self.last.replace(at).map_or(0.0, |last| at.saturating_duration_since(last).as_secs_f32().min(0.1));
        let [rounds, hits] = [(sees.rounds, &mut self.rounds), (sees.struck, &mut self.struck)].map(|(is, was)| is.wrapping_sub(std::mem::replace(was, is)));
        if sees.hash != self.hash || !sees.drawn {
            *self = Self { last: self.last, hash: sees.hash, rounds: sees.rounds, struck: sees.struck, ..Self::NEW };
            if !sees.drawn {
                return None;
            }
        }
        if sees.l2 >= HELD {
            if self.held.is_none() {
                (self.held, self.rested) = (Some(at), false);
            }
        } else if sees.l2 < LET_GO {
            (self.held, self.climb, self.fired, self.hit) = (None, 0.0, None, None);
        }
        let held = self.held?;
        let ago = |since: Option<Instant>| since.map_or(u64::MAX, |since| at.saturating_duration_since(since).as_millis() as u64);
        let push = |hard: u8| Some(Trigger::Feedback { position: sees.from, strength: hard });
        // The first look at a gun does not count its earlier rounds.
        if (1..20).contains(&rounds) {
            self.fired = Some(at);
            self.climb = (self.climb + rounds as f32 * climbs(sees.group).0).min(1.0);
        } else if ago(self.fired) as f32 > HOLDS as f32 * sees.slow {
            self.climb = (self.climb - took / (SINKS * sees.slow)).max(0.0);
        }
        if (1..20).contains(&hits) && ago(self.hit) > APART {
            self.hit = Some(at);
        }
        if sees.jerk > 0 {
            let mut left = ago(self.hit);
            for (hard, lasts) in JERK {
                if left < lasts {
                    return push(at_level(hard.into(), sees.jerk));
                }
                left = left.saturating_sub(lasts);
            }
        }
        if sees.climb > 0 {
            if sees.fires_on {
                let hard = f32::from(climbs(sees.group).1 - 1) * self.climb;
                let kick = if kicks(sees.group) && ago(self.fired) < KICK.1 { KICK.0 } else { 0 };
                if hard >= 0.5 || kick > 0 {
                    return push(at_level((1.0 + hard).round() + f32::from(kick), sees.climb));
                }
            } else if let Some((hard, _)) = pushes(sees.group).filter(|(_, lasts)| ago(self.fired) < *lasts) {
                return push(at_level(hard.into(), sees.climb));
            }
        }
        if sees.sights && !self.rested {
            let rises = RISES[usize::from(matches!(sees.group, group::MG | group::HEAVY | group::LAUNCHER))];
            let since = ago(Some(held));
            if since >= rises + RESTS.1 {
                self.rested = true;
            } else if since >= rises {
                return push(RESTS.0);
            }
        }
        None
    }
}

static BARREL: Mutex<Barrel> = Mutex::new(Barrel::NEW);

/// Called every few ms by the thread that sends to the controller.
pub(crate) fn tell(at: Instant, now: &crate::feel::Now) -> Hand {
    let o = crate::settings::options();
    let aimed = trigger::weapon_profile(now.group).is_some() && matches!(now.titles[0], Some(Trigger::MultiFeedback(_)));
    let held = o.guns && crate::settings::style() == trigger::Style::Enhanced && !now.in_vehicle && !now.paused && !now.wheel && !now.looks;
    if held && aimed && crate::settings::aim_focus() && crate::second::can_tell() {
        return Hand { on: Some(crate::second::effect()) };
    }
    crate::second::rests();
    if !held {
        return Hand::default();
    }
    if o.climb == 0 && o.jerk == 0 && o.aim != trigger::INTO_THE_SIGHTS || matches!(now.group, group::REVOLVER | group::THROWN) {
        return Hand::default();
    }
    let sees = Sees {
        hash: now.hash,
        group: trigger::r2_group(now.group, now.hash),
        fires_on: now.rate.is_some(),
        drawn: aimed,
        l2: now.pulls[0],
        rounds: crate::magic::rounds(now).0,
        struck: STRUCK.load(Relaxed),
        from: from(AIMS_BY.load(Relaxed)),
        slow: crate::magic::slower(now.pace),
        climb: o.climb,
        jerk: o.jerk,
        sights: o.aim == trigger::INTO_THE_SIGHTS && trigger::sights(now.group, now.shot).is_some(),
    };
    let on = BARREL.lock().unwrap_or_else(|e| e.into_inner()).step(at, &sees);
    if TEST {
        looked(at, &sees, on);
    }
    Hand { on }
}

/// Whether this is a diagnostic build, which logs what L2 has done.
const TEST: bool = option_env!("ET_TEST").is_some();

/// Diagnostic builds: one line for all pushes that follow each other within half a second.
fn looked(at: Instant, sees: &Sees, on: Option<Trigger>) {
    struct Look { last: Instant, rounds: u32, struck: u32, pushes: u32, top: u8, was: bool }
    static LOOK: Mutex<(u32, Option<Look>)> = Mutex::new((0, None));
    let mut look = LOOK.lock().unwrap_or_else(|e| e.into_inner());
    let (lines, look) = &mut *look;
    let hard = if let Some(Trigger::Feedback { strength, .. }) = on { strength } else { 0 };
    if let Some(l) = look {
        if hard > 0 {
            (l.last, l.top) = (at, l.top.max(hard));
            l.pushes += u32::from(!l.was);
        } else if at.saturating_duration_since(l.last) > Duration::from_millis(500) {
            *lines += 1;
            tracing::info!(
                "TEST L2 of a {}: {} rounds, {} hits taken, {} pushes up to {} from zone {}, L2 at {}",
                crate::title::group_name(sees.group), sees.rounds.wrapping_sub(l.rounds), sees.struck.wrapping_sub(l.struck), l.pushes, l.top, sees.from, sees.l2
            );
            *look = None;
            return;
        }
        l.was = hard > 0;
    } else if hard > 0 && *lines < 200 {
        // The round or the hit that began it has been counted already.
        *look = Some(Look { last: at, rounds: sees.rounds.wrapping_sub(1), struck: sees.struck, pushes: 1, top: hard, was: true });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUN: Sees = Sees { hash: 7, group: group::RIFLE, fires_on: true, drawn: true, l2: 255, rounds: 0, struck: 0, from: 5, slow: 1.0, climb: 2, jerk: 2, sights: false };

    /// The strength on L2 every 5 ms (0: nothing of this module). `does`: the state at a time (ms).
    fn runs(ms: u64, does: impl Fn(u64) -> Sees) -> Vec<u8> {
        let (mut barrel, from) = (Barrel::NEW, Instant::now());
        (0..ms / 5).map(|i| match barrel.step(from + Duration::from_millis(5 * i), &does(5 * i)) {
            Some(Trigger::Feedback { position, strength }) => { assert_eq!(position, 5); strength }
            None => 0,
            other => panic!("{other:?}"),
        }).collect()
    }

    fn rounds(ms: u64, every: u64, until: u64) -> u32 {
        (ms.min(until).saturating_sub(100) / every) as u32
    }

    /// The pressure of a burst never falls while it lasts, reaches its limit within a second or two, and is gone soon after it.
    #[test]
    fn a_burst_pushes_harder_and_harder_and_the_barrel_sinks_after_it() {
        for (group, every, most) in [(group::RIFLE, 90, 5), (group::MG, 80, 6), (group::SMG, 66, 4)] {
            let mut all = runs(4000, |ms| Sees { group, rounds: rounds(ms, every, 2500), ..GUN });
            assert!(all[..36].iter().all(|hard| *hard == 0), "{all:?}");
            if group == group::RIFLE {
                // Each round kicks, over a pressure that rises.
                let kicks = (37..500).filter(|&i| all[i] >= all[i - 1] + 2 || i == 38 && all[i] > 0).count();
                assert!((24..=27).contains(&kicks) && all.iter().max() == Some(&7), "{kicks}: {all:?}");
                all = all.chunks(18).flat_map(|c| vec![*c.iter().min().unwrap(); c.len()]).collect();
            }
            let burst = &all[36..486];
            assert!(burst.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] <= 1 || w[0] == 0 && w[1] == 2) && *burst.iter().max().unwrap() == most, "{group:X}: {burst:?}");
            let there = burst.iter().position(|hard| *hard == most).unwrap() as u64 * 5;
            assert!((400..1500).contains(&there), "{group:X}: {there} ms");
            assert!(all[500 + 100..].iter().all(|hard| *hard == 0), "{group:X}: {:?}", &all[500..]);
        }
        // In slow motion the climb is the same.
        let slowed = runs(15_000, |ms| Sees { group: group::SMG, slow: 3.0, rounds: rounds(ms, 200, 10_000), ..GUN });
        assert!(slowed[200..1900].windows(2).all(|w| w[1] >= w[0]) && slowed.iter().max() == Some(&4) && slowed[2400..].iter().all(|hard| *hard == 0), "{slowed:?}");
        // A few rounds add little, and the levels differ.
        assert!(runs(600, |ms| Sees { rounds: rounds(ms, 90, 300), ..GUN }).iter().all(|hard| *hard <= 4));
        let most = [1, 2, 3].map(|climb| runs(2500, |ms| Sees { climb, group: group::SMG, rounds: rounds(ms, 66, 2500), ..GUN }).into_iter().max().unwrap());
        assert_eq!((most, runs(2500, |ms| Sees { climb: 0, rounds: rounds(ms, 90, 2500), ..GUN }).into_iter().max()), ([2, 4, 5], Some(0)));
    }

    #[test]
    fn a_single_round_is_one_short_push() {
        let all = runs(600, |ms| Sees { group: group::PISTOL, fires_on: false, rounds: u32::from(ms >= 200), ..GUN });
        assert_eq!((all[..40].iter().max(), all[40], all.iter().filter(|hard| **hard > 0).count(), all[60..].iter().max()), (Some(&0), 4, 10, Some(&0)));
        // The rounds before the first look at a gun do not count, and neither does a gun that is not held up.
        assert!(runs(300, |_| Sees { fires_on: false, rounds: 900, ..GUN }).iter().all(|hard| *hard == 0));
        assert!(runs(600, |ms| Sees { fires_on: false, l2: 0, rounds: u32::from(ms >= 200), ..GUN }).iter().all(|hard| *hard == 0));
    }

    #[test]
    fn a_hit_pulls_the_barrel_aside() {
        let hits = |ms: u64| u32::from(ms >= 200) + u32::from(ms >= 260) + u32::from(ms >= 700);
        let all = runs(1200, |ms| Sees { struck: hits(ms), ..GUN });
        let begins: Vec<usize> = (1..all.len()).filter(|&i| all[i] > 0 && all[i - 1] == 0).collect();
        assert_eq!((begins, all[40], all[54], all[70]), (vec![40, 140], 8, 4, 0), "the second one comes too soon");
        assert!(runs(1200, |ms| Sees { struck: hits(ms), jerk: 0, ..GUN }).iter().all(|hard| *hard == 0));
    }

    /// One click for each time that L2 is pressed, a moment after it has given way.
    #[test]
    fn a_heavy_gun_comes_to_rest_at_the_shoulder() {
        let raised = |ms: u64| if (200..900).contains(&ms) || ms >= 1300 { 255 } else { 0 };
        for (group, after) in [(group::RIFLE, 110), (group::MG, 200)] {
            let all = runs(2000, |ms| Sees { group, l2: raised(ms), sights: true, ..GUN });
            let begins: Vec<u64> = (1..all.len()).filter(|&i| all[i] > 0 && all[i - 1] == 0).map(|i| 5 * i as u64).collect();
            assert_eq!(begins, [200 + after, 1300 + after]);
            assert_eq!(all.iter().filter(|hard| **hard > 0).count(), 2 * 5);
        }
    }

    /// The zones begin behind the position at which the title aims. That is taken from pulls that go on, not from a release.
    #[test]
    fn it_never_pushes_l2_out_of_the_aim() {
        assert_eq!([255, 191, 130, 113, 112, 34].map(from), [8, 8, 6, 6, 5, 5]);
        assert!((40..=189).all(|by| 255 * u32::from(from(by)) / 10 >= u32::from(by)));
        let learns = |frames: &[(u8, bool)]| { let mut of = Learns { aimed: true, now: None }; frames.iter().filter_map(|&(l2, aims)| of.step(l2, aims)).collect::<Vec<_>>() };
        assert_eq!(learns(&[(0, false), (30, false), (120, true), (255, true), (255, true), (90, true), (0, false)]), [120]);
        assert_eq!(learns(&[(0, false), (120, false), (40, true), (0, true), (0, false)]), []);
        // A gun that is drawn while L2 is held shows nothing.
        assert_eq!(learns(&[(200, true), (200, true)]), []);
    }

    /// The pulses of the gun's own sequence are felt on top of the pressure; its vibrations and the wall of the second stage stay alone.
    #[test]
    fn it_is_felt_together_with_the_effects_of_the_gun() {
        let push = |position, strength| Trigger::Feedback { position, strength };
        let hand = |on| Hand { on: Some(on) };
        let wall = Trigger::Weapon { start: 3, end: 5, strength: 4 };
        assert_eq!([None, Some(Trigger::Off), Some(push(8, 3)), Some(push(8, 8))].map(|own| hand(push(5, 4)).over(own)), [Some(push(5, 4)), Some(push(5, 4)), Some(push(5, 6)), Some(push(5, 8))]);
        assert_eq!((hand(push(5, 4)).over(Some(Trigger::Vibration { position: 8, amplitude: 3, frequency: 20 })), hand(wall).over(Some(push(8, 5))), Hand::default().over(Some(push(8, 5)))), (None, None, None));
    }
}
