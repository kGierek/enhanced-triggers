//! Peds incapacitated or killed by the player: a flash of the light bar for each, matching the game's own mark at the
//! crosshair: yellow for a ped that can no longer fight but is alive, red for a dead one.
//!
//! The flashes of the Criminal Profile and the relationship (watch.rs) take turns with them.
//!
//! The game does not report who is hit. Every ped the player aims at is tracked for a while and checked until its state
//! is worse than before; this counts if the player caused the damage.
//!
//! The effect of each round on the ped being aimed at is determined in the same way, in the frame in which it occurs,
//! for the hit feedback on L2 (magic.rs).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::light::Flash;
use crate::settings;
use crate::vh::Api;

/// (player 0, output location) -> whether there is one: the target of free aiming, and the target held by the
/// aim assist. Kerosene queries both, as one is empty while the other is not.
const AIMED_AT: [u64; 2] = [0xF47C_F152_597E_83EE, 0x6637_598F_5199_C222];
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
const IS_PED: u64 = 0xD225_B15A_307E_896E;
const IS_VEHICLE: u64 = 0xA033_13B3_3C26_950B;
/// (vehicle, seat; -1: the driver's) -> the ped in that seat.
const IN_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
/// Not IS_PED_DEAD_OR_DYING or similar natives: frequent calls to them make the game hang (Kerosene's notes).
const IS_DEAD: u64 = 0x18AF_B445_82A4_E077;
const INCAPACITATED: u64 = 0x2BFD_D4D2_0167_4F42;
/// (ped, attacker, 1: vehicles included, 0: no reset) -> whether the attacker has damaged the ped.
const HURT_BY: u64 = 0xEEBC_5379_8491_8413;
/// Health (ped); maximum health (ped, 0); and whether the ped was killed by a headshot (ped).
const HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const MOST_HEALTH: u64 = 0x92E8_F3C3_EA28_A89F;
const BY_HEADSHOT: u64 = 0xCA87_839B_F905_6B37;

type Ped = [u64; 2];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum State {
    Up,
    /// Can no longer fight, but is alive.
    Down,
    Dead,
}

struct Watched {
    who: Ped,
    /// When the ped was last aimed at (ms).
    at: u64,
    was: State,
}

/// How long a ped is checked after it was last aimed at (ms): a shot takes some time, and a ped that
/// bleeds to death long afterwards does not count as a hit.
const LATELY: u64 = 3000;
/// Interval between two checks (ms).
const EVERY: u64 = 50;

struct Hits {
    all: [Option<Watched>; 8],
    looked: u64,
}

impl Hits {
    const NONE: Hits = Hits { all: [const { None }; 8], looked: 0 };

    /// At time `at` the player aims at `aimed`. Returns the worst outcome among the peds recently aimed at;
    /// `state`: the current state of a ped, None if it is gone.
    fn step(&mut self, at: u64, aimed: &[Ped], state: impl Fn(Ped) -> Option<State>) -> Option<(Ped, State)> {
        for &who in aimed {
            if let Some(w) = self.all.iter_mut().flatten().find(|w| w.who == who) {
                w.at = at;
            } else if let Some(was) = state(who).filter(|&s| s != State::Dead) {
                // The ped that was not aimed at for the longest time is replaced.
                let slot = self.all.iter_mut().min_by_key(|w| w.as_ref().map_or(0, |w| w.at));
                if let Some(slot) = slot {
                    *slot = Some(Watched { who, at, was });
                }
            }
        }
        if at.saturating_sub(self.looked) < EVERY {
            return None;
        }
        self.looked = at;
        let mut worst: Option<(Ped, State)> = None;
        for slot in &mut self.all {
            let Some(w) = slot else { continue };
            let Some(now) = state(w.who).filter(|_| at.saturating_sub(w.at) < LATELY) else {
                *slot = None;
                continue;
            };
            if now > w.was && worst.is_none_or(|(_, s)| now > s) {
                worst = Some((w.who, now));
            }
            w.was = now;
            if now == State::Dead {
                *slot = None;
            }
        }
        worst
    }
}

/// Effect of one of the player's rounds on a ped being aimed at.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Strike {
    /// Damage, in percent of the ped's maximum health.
    Hurts(u8),
    /// The ped can no longer fight, or is dead. True: by a headshot.
    Falls(bool),
}

/// The peds that the player is aiming at or was aiming at shortly before. For each: the ped, when it was last aimed at
/// (ms), its health and its state.
struct Struck {
    all: [Option<(Ped, u64, i32, State)>; 4],
}

/// Maximum flight time of a round (ms).
const FLIES: u64 = 800;

impl Struck {
    const NONE: Self = Self { all: [None; 4] };

    /// Processes one frame. `round`: time since the player's last round (ms); `look`: health, maximum health and state
    /// of a ped, None if it is gone. Returns the strongest effect of the round on one of the peds.
    fn step(&mut self, at: u64, round: Option<u64>, aimed: &[Ped], look: impl Fn(Ped) -> Option<(i32, i32, State)>) -> Option<(Ped, Strike)> {
        let mut worst: Option<(Ped, Strike)> = None;
        for slot in &mut self.all {
            let Some((who, seen, left, was)) = slot else { continue };
            if aimed.contains(who) {
                *seen = at;
            }
            let Some((now, most, is)) = look(*who).filter(|_| at.saturating_sub(*seen) < FLIES) else {
                *slot = None;
                continue;
            };
            let took = i64::from(*left) - i64::from(now);
            let strike = if is > *was {
                Some(Strike::Falls(false))
            } else {
                (took > 0 && is == State::Up).then(|| Strike::Hurts((100 * took / i64::from(most.max(1))).clamp(1, 100) as u8))
            };
            if let Some(strike) = strike.filter(|s| round.is_some_and(|ago| ago < FLIES) && worst.is_none_or(|(_, w)| *s > w)) {
                worst = Some((*who, strike));
            }
            (*left, *was) = (now, is);
            if is == State::Dead {
                *slot = None;
            }
        }
        for &who in aimed {
            if self.all.iter().flatten().any(|s| s.0 == who) {
                continue;
            }
            if let Some((left, _, is)) = look(who).filter(|l| l.2 != State::Dead)
                && let Some(slot) = self.all.iter_mut().min_by_key(|s| s.map_or(0, |s| s.1))
            {
                *slot = Some((who, at, left, is));
            }
        }
        worst
    }
}

/// The last effect, with its number.
static STRIKE: Mutex<Option<(u32, Strike)>> = Mutex::new(None);

/// Effect of the last round that hit a ped, with its number.
pub(crate) fn strike() -> Option<(u32, Strike)> {
    *STRIKE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The flashes, shown one after the other: a kill can also change the Criminal Profile, and both flashes have to be
/// visible.
pub(crate) struct Flashes {
    /// Number of the current flash; and the flash: its type, whether it is a long one, and when it began (ms).
    n: u8,
    is: Option<(Flash, bool, u64)>,
    /// By [`Flash`]: the flash that is waiting, if any: whether it is a long one, and the time of its event (ms).
    waits: [Option<(bool, u64)>; Flash::ALL.len()],
}

impl Flashes {
    pub(crate) const NONE: Flashes = Flashes { n: 0, is: None, waits: [None; Flash::ALL.len()] };
    /// Duration of a flash while another one is waiting (ms): its colour and the fade into the dark. That of a growing
    /// relationship lights up slowly, and needs longer to be seen.
    const SHORT: u64 = 450;
    const SLOW: u64 = 900;
    /// Maximum delay with which a hit is shown (ms), if flashes of the profile are shown before it: after that, the
    /// mark at the crosshair has long disappeared.
    const LATE: u64 = 1000;
    /// Priority if several flashes are waiting.
    const ORDER: [Flash; Flash::ALL.len()] = [
        Flash::Killed,
        Flash::Down,
        Flash::Irredeemable,
        Flash::Psycho,
        Flash::Violent,
        Flash::Hardened,
        Flash::Professional,
        Flash::ProfileDown,
        Flash::ProfileUp,
        Flash::LoveDown,
        Flash::LoveUp,
    ];

    fn begin(&mut self, at: u64, flash: Flash, long: bool) {
        self.n = self.n.wrapping_add(1);
        self.is = Some((flash, long, at));
        self.waits[flash as usize] = None;
    }

    pub(crate) fn add(&mut self, at: u64, flash: Flash, long: bool) {
        self.at(at);
        match self.is {
            // A different flash, or the same type while another one is waiting: it is queued.
            Some((is, ..)) if is != flash || self.waits.iter().any(Option::is_some) => {
                let waits = &mut self.waits[flash as usize];
                *waits = Some((long || waits.is_some_and(|w| w.0), at));
            }
            // A long flash is not interrupted by a short one of the same type.
            Some((_, true, _)) if !long => {}
            _ => self.begin(at, flash, long),
        }
    }

    /// The flash shown at time `at`: its number, its type, and whether it is a long one.
    pub(crate) fn at(&mut self, at: u64) -> Option<(u8, Flash, bool)> {
        for hit in [Flash::Killed, Flash::Down] {
            let waits = &mut self.waits[hit as usize];
            *waits = waits.filter(|w| at.saturating_sub(w.1) <= Self::LATE);
        }
        if let Some((is, long, from)) = self.is {
            let mut next = Self::ORDER.into_iter().filter(|&f| self.waits[f as usize].is_some());
            // Alternates if the same type keeps occurring.
            let next = next.clone().find(|&f| f != is).or(next.next());
            let short = if is == Flash::LoveUp { Self::SLOW } else { Self::SHORT };
            let lasts = if next.is_some() && !long { short } else { is.pace(long).lasts() };
            if at.saturating_sub(from) >= lasts {
                self.is = None;
                if let Some(next) = next {
                    self.begin(at, next, self.waits[next as usize].is_some_and(|w| w.0));
                }
            }
        }
        self.is.map(|(flash, long, _)| (self.n, flash, long))
    }
}

static FLASHES: Mutex<Flashes> = Mutex::new(Flashes::NONE);

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

/// The flash shown now: its number, its type, and whether it is a long one. The flashes are timed by the game's time, so that
/// they last longer in slow motion ([`crate::pace::event_ms`]).
pub(crate) fn now() -> Option<(u8, Flash, bool)> {
    FLASHES.lock().unwrap_or_else(|e| e.into_inner()).at(crate::pace::event_ms()).filter(|f| settings::flash_light(f.1))
}

/// Called by the script when an event has just occurred. `long`: a change by a whole level.
pub(crate) fn add(flash: Flash, long: bool) {
    if settings::flash_light(flash) {
        FLASHES.lock().unwrap_or_else(|e| e.into_inner()).add(crate::pace::event_ms(), flash, long);
    }
}

/// Where the game writes the player's current aim target.
#[repr(align(16))]
struct Put([u64; 4]);

/// Whether the player aims at a ped or at any other entity.
pub(crate) fn aims(api: &Api) -> bool {
    AIMED_AT.iter().any(|&id| {
        let mut put = Put([0; 4]);
        api.has(id) && api.ask(id, &[0, &raw mut put.0 as u64])[0] & 0xFF != 0
    })
}

/// The peds that the player aims at; if that is a vehicle, those in its front seats. `me`: the player's own ped.
pub(crate) fn targets(api: &Api, me: Ped) -> Vec<Ped> {
    let yes = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, cells)[0] & 0xFF != 0;
    let mut aimed: Vec<Ped> = Vec::new();
    for id in AIMED_AT {
        let mut put = Put([0; 4]);
        let to = &raw mut put.0;
        if !yes(id, &[0, to as u64]) {
            continue;
        }
        // SAFETY: a buffer of this function, just above; written by the game.
        let [a, b, ..] = unsafe { to.read_volatile() };
        let who = [a, b];
        if who == [0; 2] || who == me || !yes(EXISTS, &who) {
        } else if yes(IS_PED, &who) {
            aimed.push(who);
        } else if yes(IS_VEHICLE, &who) && api.has(IN_SEAT) {
            for seat in [-1i32, 0] {
                let who = api.ask(IN_SEAT, &[a, b, seat as u32 as u64]);
                if who != [0; 2] && who != me && yes(IS_PED, &who) {
                    aimed.push(who);
                }
            }
        }
    }
    aimed
}

/// Called by the script, every frame.
pub(crate) fn poll(api: &Api) {
    static HITS: Mutex<Hits> = Mutex::new(Hits::NONE);
    static STRUCK: Mutex<Struck> = Mutex::new(Struck::NONE);
    let (light, hand) = (settings::flash_light(Flash::Down) || settings::flash_light(Flash::Killed), crate::magic::strikes());
    if !(light || hand) || crate::watch::loading(api) || !api.has(crate::ammo::PLAYER_PED_ID) {
        return;
    }
    let me = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
    if me == [0; 2] {
        return;
    }
    let yes = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, cells)[0] & 0xFF != 0;
    let aimed = targets(api, me);
    let state = |who: Ped| {
        yes(EXISTS, &who).then(|| {
            if yes(IS_DEAD, &who) {
                State::Dead
            } else if yes(INCAPACITATED, &who) {
                State::Down
            } else {
                State::Up
            }
        })
    };
    let at = ticks();
    if hand {
        let some = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells)[0] as i32 } else { 0 };
        let look = |who: Ped| state(who).map(|is| (some(HEALTH, &who), some(MOST_HEALTH, &[who[0], who[1], 0]), is));
        let round = crate::shot::last_round().map(|r| r.0.as_millis() as u64);
        let struck = STRUCK.lock().unwrap_or_else(|e| e.into_inner()).step(at, round, &aimed, look);
        if let Some((who, strike)) = struck.filter(|(who, _)| yes(HURT_BY, &[who[0], who[1], me[0], me[1], 1, 0])) {
            let strike = if strike == Strike::Falls(false) { Strike::Falls(yes(BY_HEADSHOT, &who)) } else { strike };
            let mut last = STRIKE.lock().unwrap_or_else(|e| e.into_inner());
            let n = last.map_or(0, |l| l.0).wrapping_add(1);
            *last = Some((n, strike));
            if n <= 60 {
                tracing::info!("hits: a round of {} ms ago: {strike:?}", round.unwrap_or(0));
            }
        }
    }
    if !light {
        return;
    }
    let hit = HITS.lock().unwrap_or_else(|e| e.into_inner()).step(at, &aimed, state);
    let Some((who, how)) = hit else { return };
    let by_player = yes(HURT_BY, &[who[0], who[1], me[0], me[1], 1, 0]);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 100 {
        tracing::info!("light bar: a ped that was aimed at is {}{}", if how == State::Dead { "dead" } else { "down, and lives" }, if by_player { "" } else { ", not by the player" });
    }
    if by_player {
        add(if how == State::Dead { Flash::Killed } else { Flash::Down }, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_ped_hurt_after_being_aimed_at_counts_once() {
        use State::*;
        let (a, b) = ([1, 7], [2, 7]);
        let mut are: HashMap<Ped, State> = [(a, Up), (b, Up)].into();
        let mut hits = Hits::NONE;
        let mut step = |are: &HashMap<Ped, State>, at: u64, aimed: &[Ped]| hits.step(10_000 + at, aimed, |p| are.get(&p).copied());
        assert_eq!(step(&are, 0, &[a]), None);
        are.insert(a, Down);
        assert_eq!(step(&are, 20, &[a]), None, "not looked at yet");
        assert_eq!(step(&are, 60, &[a]), Some((a, Down)));
        assert_eq!(step(&are, 120, &[a]), None, "once");
        are.insert(a, Dead);
        assert_eq!(step(&are, 200, &[]), Some((a, Dead)));
        assert_eq!(step(&are, 260, &[a]), None, "a ped that was already dead is not reported");
        // Two at once: the worst one is returned. One never aimed at: nothing.
        let c = [3, 7];
        are.extend([(b, Up), (c, Up)]);
        assert_eq!(step(&are, 1000, &[b]), None);
        are.insert(c, Dead);
        assert_eq!(step(&are, 1060, &[]), None);
        let d = [4, 7];
        are.insert(d, Up);
        assert_eq!(step(&are, 1120, &[d]), None);
        are.extend([(b, Down), (d, Dead)]);
        assert_eq!(step(&are, 1180, &[]), Some((d, Dead)));
        // Recovered and incapacitated again: counts twice.
        are.insert(b, Up);
        assert_eq!(step(&are, 1240, &[b]), None);
        are.insert(b, Down);
        assert_eq!(step(&are, 1300, &[]), Some((b, Down)));
        // Death from blood loss long afterwards, and a ped that no longer exists: not counted.
        are.insert(b, Dead);
        assert_eq!(step(&are, 1240 + LATELY, &[]), None);
        let e = [5, 7];
        are.insert(e, Up);
        assert_eq!(step(&are, 9000, &[e]), None);
        are.remove(&e);
        assert_eq!(step(&are, 9060, &[]), None);
        are.insert(e, Dead);
        assert_eq!(step(&are, 9120, &[]), None);
    }

    /// The effect of each round is reported once, in the frame in which it occurs: the damage, or that the ped falls.
    /// Only the effect of a round counts, not later damage, and only on peds being aimed at.
    #[test]
    fn the_effect_of_each_round_is_reported_once() {
        use State::*;
        let (a, b) = ([1, 7], [2, 7]);
        let mut are: HashMap<Ped, (i32, i32, State)> = [(a, (200, 200, Up)), (b, (100, 200, Up))].into();
        let mut struck = Struck::NONE;
        let mut step = |are: &HashMap<Ped, (i32, i32, State)>, at: u64, round: Option<u64>, aimed: &[Ped]| struck.step(10_000 + at, round, aimed, |p| are.get(&p).copied()).map(|s| s.1);
        assert_eq!([step(&are, 0, None, &[a]), step(&are, 30, Some(3), &[a])], [None; 2]);
        are.insert(a, (130, 200, Up));
        assert_eq!([step(&are, 60, Some(33), &[a]), step(&are, 90, Some(63), &[a])], [Some(Strike::Hurts(35)), None], "once");
        // The next round, while the player is no longer aiming at the ped.
        are.insert(a, (4, 200, Down));
        assert_eq!([step(&are, 160, Some(20), &[]), step(&are, 190, Some(50), &[])], [Some(Strike::Falls(false)), None]);
        are.insert(a, (0, 200, Dead));
        assert_eq!([step(&are, 220, Some(80), &[]), step(&are, 250, Some(110), &[a])], [Some(Strike::Falls(false)), None], "finished off");
        // Two peds hit by one shell: the strongest effect is returned. The effect on a ped that is not aimed at is not
        // known.
        let c = [3, 7];
        are.extend([(a, (200, 200, Up)), (c, (200, 200, Up))]);
        assert_eq!(step(&are, 300, Some(2000), &[a, b]), None);
        are.extend([(a, (150, 200, Up)), (b, (0, 200, Dead)), (c, (10, 200, Up))]);
        assert_eq!(step(&are, 330, Some(5), &[a]), Some(Strike::Falls(false)));
        // Blood loss, or a shot by another ped: no round of the player's.
        are.insert(a, (90, 200, Up));
        assert_eq!(step(&are, 2000, Some(1700), &[a]), None);
        are.insert(a, (80, 200, Up));
        assert_eq!(step(&are, 2030, None, &[a]), None);
        // Regained health is not a hit; a ped that no longer exists is removed.
        are.insert(a, (200, 200, Up));
        assert_eq!(step(&are, 2060, Some(10), &[a]), None);
        are.remove(&a);
        assert_eq!(step(&are, 2090, Some(40), &[a]), None);
        assert!(Strike::Falls(false) > Strike::Hurts(100) && Strike::Hurts(40) > Strike::Hurts(20));
    }

    #[test]
    fn the_flashes_take_turns() {
        use {Flash::*, crate::light::FLASH};
        let long = ProfileDown.pace(true).lasts();
        let is = |f: &mut Flashes, at| f.at(at).map(|f| (f.1, f.2));
        let mut f = Flashes::NONE;
        assert_eq!(f.at(0), None);
        f.add(1000, Killed, false);
        assert_eq!([1000, 999 + FLASH, 1000 + FLASH].map(|at| is(&mut f, at)), [Some((Killed, false)), Some((Killed, false)), None]);
        // A violent action together with a kill: its flash follows, and the first one is shorter.
        f.add(5000, Killed, false);
        f.add(5100, ProfileDown, false);
        assert_eq!([5449, 5450, 5450 + ProfileDown.pace(false).lasts()].map(|at| is(&mut f, at)), [Some((Killed, false)), Some((ProfileDown, false)), None]);
        // The same type again: a new flash with a new number.
        let mut f = Flashes::NONE;
        f.add(7000, Killed, false);
        let n = f.at(7000).unwrap().0;
        f.add(7200, Killed, false);
        assert_eq!((f.at(7899), f.at(7900)), (Some((n + 1, Killed, false)), None));
        // A change by a whole level: a long flash, shown completely, although another one is waiting and the same type
        // occurs again.
        f.add(8000, ProfileDown, true);
        f.add(8100, Killed, false);
        f.add(8200, ProfileDown, false);
        assert_eq!([7999 + long, 8000 + long].map(|at| is(&mut f, at)), [Some((ProfileDown, true)), Some((ProfileDown, false))], "the killing was long ago");
        // A kill close to the end of a long flash is still shown after it.
        let mut f = Flashes::NONE;
        f.add(1000, Hardened, true);
        f.add(1000 + long - 1100, Down, false);
        f.add(1000 + long - 900, Killed, false);
        assert_eq!([999 + long, 1000 + long, 1000 + long + FLASH].map(|at| is(&mut f, at)), [Some((Hardened, true)), Some((Killed, false)), None]);
        // A short flash that is waiting becomes a long one.
        let mut f = Flashes::NONE;
        f.add(1000, Down, false);
        f.add(1000, LoveUp, false);
        f.add(1100, LoveUp, true);
        f.add(1200, LoveUp, false);
        assert_eq!(is(&mut f, 1450), Some((LoveUp, true)));
        // The flash of the relationship is longer, but ends at once when another one follows.
        assert_eq!([5049, 5050].map(|at| is(&mut f, at)), [Some((LoveUp, true)), None]);
        f.add(6000, LoveUp, false);
        assert_eq!([8599, 8600].map(|at| is(&mut f, at)), [Some((LoveUp, false)), None]);
        f.add(9000, LoveUp, false);
        f.add(10_000, Killed, false);
        assert_eq!([10_000, 10_000 + FLASH].map(|at| is(&mut f, at)), [Some((Killed, false)), None]);
        // One that is waiting already leaves the slow one some time.
        f.add(11_000, LoveUp, false);
        f.add(11_100, Killed, false);
        assert_eq!([11_899, 11_900].map(|at| is(&mut f, at)), [Some((LoveUp, false)), Some((Killed, false))]);
        // Continuous kills: the violent action is shown as well.
        let mut f = Flashes::NONE;
        let mut seen = Vec::new();
        for ms in (9000..11_000).step_by(50) {
            if ms % 200 == 0 {
                f.add(ms, Killed, false);
                f.add(ms, ProfileDown, false);
            }
            if let Some((flash, _)) = is(&mut f, ms) && seen.last() != Some(&flash) {
                seen.push(flash);
            }
        }
        assert_eq!(seen[..4], [Killed, ProfileDown, Killed, ProfileDown]);
    }

    #[test]
    fn a_crowd_does_not_displace_the_aimed_at_ped() {
        let mut hits = Hits::NONE;
        for n in 1..=30u64 {
            assert_eq!(hits.step(1000 + n * 60, &[[n, 1], [99, 1]], |_| Some(State::Up)), None);
        }
        let r = hits.step(1000 + 31 * 60, &[], |p| Some(if p == [99, 1] { State::Dead } else { State::Up }));
        assert_eq!(r, Some(([99, 1], State::Dead)));
    }
}
