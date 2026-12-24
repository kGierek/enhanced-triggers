//! Peds incapacitated or killed by the player: a flash of the light bar for each, matching the game's own mark
//! at the crosshair: yellow for a ped that can no longer fight but is alive, red for a dead one.
//!
//! The flashes of the Criminal Profile and the relationship (watch.rs) take turns with them.
//!
//! The game does not report who is hit. Every ped the player aims at is tracked for a while and checked until
//! its state is worse than before; this counts if the player caused the damage.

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
/// (vehicle, seat; -1 the driver's) -> who sits there.
const IN_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
/// Not the game's IS_PED_DEAD_OR_DYING and its like: asked often, they hung it (Kerosene's notes).
const IS_DEAD: u64 = 0x18AF_B445_82A4_E077;
const INCAPACITATED: u64 = 0x2BFD_D4D2_0167_4F42;
/// (whom, by whom, vehicles too, no reset).
const HURT_BY: u64 = 0xEEBC_5379_8491_8413;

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
/// How often they are looked at (ms).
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
                // The one not aimed at for the longest makes room.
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

/// The flashes, one after the other: a killing may be a bad deed too, and both are to be seen.
pub(crate) struct Flashes {
    /// Which it is, by number; what it is, and from when on (ms).
    n: u8,
    is: Option<(Flash, bool, u64)>,
    /// By [`Flash`]: whether one waits, and a long one; and since when it is news (ms).
    waits: [Option<(bool, u64)>; Flash::ALL.len()],
}

impl Flashes {
    pub(crate) const NONE: Flashes = Flashes { n: 0, is: None, waits: [None; Flash::ALL.len()] };
    /// How long one is shown while another waits (ms): its colour, and (but for one of the
    /// relationship's, which is longer) into the dark.
    const SHORT: u64 = 450;
    /// A hit is shown no later than this after it (ms), as long as another profile's flashes go on:
    /// the mark at the crosshair is long gone then.
    const LATE: u64 = 1000;
    /// What comes first where several wait.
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
            // Another one, or the same with another waiting: in its turn.
            Some((is, ..)) if is != flash || self.waits.iter().any(Option::is_some) => {
                let waits = &mut self.waits[flash as usize];
                *waits = Some((long || waits.is_some_and(|w| w.0), at));
            }
            // A long one is not cut by a short one of its kind.
            Some((_, true, _)) if !long => {}
            _ => self.begin(at, flash, long),
        }
    }

    /// The one shown at `at`: its number, what it is, and whether it is a long one.
    pub(crate) fn at(&mut self, at: u64) -> Option<(u8, Flash, bool)> {
        for hit in [Flash::Killed, Flash::Down] {
            let waits = &mut self.waits[hit as usize];
            *waits = waits.filter(|w| at.saturating_sub(w.1) <= Self::LATE);
        }
        if let Some((is, long, from)) = self.is {
            let mut next = Self::ORDER.into_iter().filter(|&f| self.waits[f as usize].is_some());
            // In turn, where one keeps coming.
            let next = next.clone().find(|&f| f != is).or(next.next());
            let lasts = if next.is_some() && !long { Self::SHORT } else { is.pace(long).lasts() };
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

/// The one shown now, by its number.
pub(crate) fn now() -> Option<(u8, Flash, bool)> {
    FLASHES.lock().unwrap_or_else(|e| e.into_inner()).at(ticks()).filter(|f| settings::flash_light(f.1))
}

/// From the script: it has just happened; `long`: by a whole level.
pub(crate) fn add(flash: Flash, long: bool) {
    if settings::flash_light(flash) {
        FLASHES.lock().unwrap_or_else(|e| e.into_inner()).add(ticks(), flash, long);
    }
}

/// Where the game writes the player's current aim target.
#[repr(align(16))]
struct Put([u64; 4]);

/// From the script, each frame.
pub(crate) fn poll(api: &Api) {
    static HITS: Mutex<Hits> = Mutex::new(Hits::NONE);
    if !(settings::flash_light(Flash::Down) || settings::flash_light(Flash::Killed)) || crate::watch::loading(api) || !api.has(crate::ammo::PLAYER_PED_ID) {
        return;
    }
    let me = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
    if me == [0; 2] {
        return;
    }
    let yes = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, cells)[0] & 0xFF != 0;
    let mut aimed: Vec<Ped> = Vec::new();
    for id in AIMED_AT {
        let mut put = Put([0; 4]);
        let to = &raw mut put.0;
        if !yes(id, &[0, to as u64]) {
            continue;
        }
        // SAFETY: our own, just above; written by the game.
        let [a, b, ..] = unsafe { to.read_volatile() };
        let who = [a, b];
        if who == [0; 2] || who == me || !yes(EXISTS, &who) {
        } else if yes(IS_PED, &who) {
            aimed.push(who);
        } else if yes(IS_VEHICLE, &who) && api.has(IN_SEAT) {
            // At a vehicle: who sits in front in it.
            for seat in [-1i32, 0] {
                let who = api.ask(IN_SEAT, &[a, b, seat as u32 as u64]);
                if who != [0; 2] && who != me && yes(IS_PED, &who) {
                    aimed.push(who);
                }
            }
        }
    }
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
    let hit = HITS.lock().unwrap_or_else(|e| e.into_inner()).step(at, &aimed, state);
    let Some((who, how)) = hit else { return };
    let his = yes(HURT_BY, &[who[0], who[1], me[0], me[1], 1, 0]);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 100 {
        tracing::info!("light bar: one he aimed at is {}{}", if how == State::Dead { "dead" } else { "down, and lives" }, if his { "" } else { ", not by him" });
    }
    if his {
        add(if how == State::Dead { Flash::Killed } else { Flash::Down }, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn who_is_worse_off_after_he_was_aimed_at_counts_once() {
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
        assert_eq!(step(&are, 260, &[a]), None, "a dead one is no news");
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
        // Up again, and down again: twice.
        are.insert(b, Up);
        assert_eq!(step(&are, 1240, &[b]), None);
        are.insert(b, Down);
        assert_eq!(step(&are, 1300, &[]), Some((b, Down)));
        // Bled to death long after; one who is gone.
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

    #[test]
    fn the_flashes_take_turns() {
        use {Flash::*, crate::light::FLASH};
        let long = ProfileDown.pace(true).lasts();
        let is = |f: &mut Flashes, at| f.at(at).map(|f| (f.1, f.2));
        let mut f = Flashes::NONE;
        assert_eq!(f.at(0), None);
        f.add(1000, Killed, false);
        assert_eq!([1000, 999 + FLASH, 1000 + FLASH].map(|at| is(&mut f, at)), [Some((Killed, false)), Some((Killed, false)), None]);
        // A violent action with it: after it, a little sooner.
        f.add(5000, Killed, false);
        f.add(5100, ProfileDown, false);
        assert_eq!([5449, 5450, 5450 + FLASH].map(|at| is(&mut f, at)), [Some((Killed, false)), Some((ProfileDown, false)), None]);
        // The same again: anew, with another number.
        f.add(7000, Killed, false);
        let n = f.at(7000).unwrap().0;
        f.add(7200, Killed, false);
        assert_eq!((f.at(7899), f.at(7900)), (Some((n + 1, Killed, false)), None));
        // A whole level: a long one, whole, though another waits and the same comes again.
        f.add(8000, ProfileDown, true);
        f.add(8100, Killed, false);
        f.add(8200, ProfileDown, false);
        assert_eq!([7999 + long, 8000 + long].map(|at| is(&mut f, at)), [Some((ProfileDown, true)), Some((ProfileDown, false))], "the killing was long ago");
        // One killed near its end is still news then.
        let mut f = Flashes::NONE;
        f.add(1000, Hardened, true);
        f.add(1000 + long - 1100, Down, false);
        f.add(1000 + long - 900, Killed, false);
        assert_eq!([999 + long, 1000 + long, 1000 + long + FLASH].map(|at| is(&mut f, at)), [Some((Hardened, true)), Some((Killed, false)), None]);
        // A short one waits, and becomes a long one.
        let mut f = Flashes::NONE;
        f.add(1000, Down, false);
        f.add(1000, LoveUp, false);
        f.add(1100, LoveUp, true);
        f.add(1200, LoveUp, false);
        assert_eq!(is(&mut f, 1450), Some((LoveUp, true)));
        // That of the relationship is longer, but gives way at once to what comes after it.
        assert_eq!([4449, 4450].map(|at| is(&mut f, at)), [Some((LoveUp, true)), None]);
        f.add(5000, LoveUp, false);
        assert_eq!([6479, 6480].map(|at| is(&mut f, at)), [Some((LoveUp, false)), None]);
        f.add(7000, LoveUp, false);
        f.add(8000, Killed, false);
        assert_eq!([8000, 7999 + FLASH + 1].map(|at| is(&mut f, at)), [Some((Killed, false)), None]);
        // One after the other all the time: the violent action is seen too.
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
    fn a_crowd_does_not_push_out_the_one_he_aims_at() {
        let mut hits = Hits::NONE;
        for n in 1..=30u64 {
            assert_eq!(hits.step(1000 + n * 60, &[[n, 1], [99, 1]], |_| Some(State::Up)), None);
        }
        let r = hits.step(1000 + 31 * 60, &[], |p| Some(if p == [99, 1] { State::Dead } else { State::Up }));
        assert_eq!(r, Some(([99, 1], State::Dead)));
    }
}
