//! What the light bar shows beside the driving: the police after the player, the
//! flashlight, low health. Asked of the title from the script, ten times a second and
//! only what is chosen in the menu.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::settings;
use crate::vh::Api;

const WANTED: u64 = 0xF674_0262_543A_CD06;
/// Evasion state of the player: (ped, slot, inactive too). Values observed in game:
/// 0 stars dim (crime reported, no police present yet), 1 player visible to the police,
/// 3 police searching (stars blink), 2 transition between 1 and 3 in either direction.
const EVASION: u64 = 0x336F_F3B1_61B9_577A;
const FLASHLIGHT: u64 = 0x338B_A50A_44ED_0EE7;
const HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const MAX_HEALTH: u64 = 0x92E8_F3C3_EA28_A89F;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Police {
    #[default]
    None,
    /// Wanted, the police not there yet.
    Reported,
    /// It has just begun (for [`BEGINS`]): only said by [`now`].
    Begins,
    /// They see the player.
    See,
    /// Wanted, but out of their sight.
    Search,
}

/// What there is to show now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub police: Police,
    pub torch: bool,
    pub weak: bool,
    /// Just back at half the health.
    pub healed: bool,
    /// The wanted stars (0 to 6), and whether the police search for the player.
    pub stars: u8,
    pub lost: bool,
}

/// `was`: as it was last read; `evasion` None: the layer cannot tell.
fn police(wanted: i32, evasion: Option<i32>, was: Police) -> Police {
    match evasion {
        _ if !(1..=6).contains(&wanted) => Police::None,
        None | Some(1) => Police::See,
        Some(0) => Police::Reported,
        Some(3) => Police::Search,
        Some(_) if matches!(was, Police::See | Police::Search) => was,
        Some(_) => Police::Search,
    }
}

/// Wanted from now on, or the police there now; not seen again after they lost the player.
fn begins(was: Police, now: Police) -> bool {
    was == Police::None && now != Police::None || was == Police::Reported && now == Police::See
}

/// How long the healing is shown (ms), and when it was done.
const HEALED: u64 = 1500;
static HEALED_AT: AtomicU64 = AtomicU64::new(0);
/// The health was under 40% since it was last at half: small knocks are no news.
static HURT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// (`hurt` from now on, healed just now). By itself the health comes back to half only.
fn healed(health: i32, max: i32, hurt: bool) -> (bool, bool) {
    let (health, max) = (i64::from(health), i64::from(max));
    if health <= 0 || max <= 0 {
        // Dead: whatever comes after is no healing.
        (false, false)
    } else if health * 2 >= max {
        (false, hurt)
    } else {
        (hurt || health * 100 < max * 40, false)
    }
}

/// Under `limit` percent of the health; once so, until 5 more. Dead is not weak.
fn weak(health: i32, max: i32, limit: i32, was: bool) -> bool {
    health > 0 && max > 0 && i64::from(health) * 100 < i64::from(max) * i64::from(limit + if was { 5 } else { 0 })
}

/// How long a beginning is shown (ms): eight quick changes. After the first news of
/// being wanted then nothing, until the police are there: that is a beginning too.
const BEGINS: u64 = 8 * crate::light::QUICK;
/// When it last began.
static BEGAN_AT: AtomicU64 = AtomicU64::new(0);

/// Bits: 1 and 2 the police (1 see, 2 search, 3 only reported), 4 the flashlight, 8 weak, from 16 on
/// the stars; when it was read (ms).
static SEEN: AtomicU8 = AtomicU8::new(0);
static READ_AT: AtomicU64 = AtomicU64::new(0);

fn unpack(bits: u8) -> Seen {
    let police = match bits & 3 { 1 => Police::See, 2 => Police::Search, 3 => Police::Reported, _ => Police::None };
    Seen { police, torch: bits & 4 != 0, weak: bits & 8 != 0, healed: false, stars: bits >> 4, lost: police == Police::Search }
}

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

/// As last read; nothing where that is over a second ago (the script stands still:
/// the pause menu, a loading screen), nor what is off in the menu.
pub(crate) fn now() -> Seen {
    if ticks().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        return Seen::default();
    }
    let seen = unpack(SEEN.load(Relaxed));
    Seen {
        police: match seen.police {
            _ if !settings::police_light() => Police::None,
            Police::None => Police::None,
            _ if ticks().saturating_sub(BEGAN_AT.load(Relaxed)) < BEGINS => Police::Begins,
            Police::Reported => Police::None,
            police => police,
        },
        torch: seen.torch && settings::torch_light(),
        weak: seen.weak && settings::weak_light().is_some(),
        healed: settings::healed_light() && ticks().saturating_sub(HEALED_AT.load(Relaxed)) < HEALED,
        stars: if settings::stars() { seen.stars } else { 0 },
        lost: seen.lost,
    }
}

/// The engine's speed off the road, for the log: nobody knows yet what the title tells of
/// it in the air. Every 5 seconds, while the light bar goes by it.
fn tell_engine(at: u64) {
    static TOLD: Mutex<(u64, u32)> = Mutex::new((0, 0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if settings::rpm_light() == 0 || told.1 >= 100 || at.saturating_sub(told.0) < 5000 {
        return;
    }
    told.0 = at;
    let now = crate::now();
    use crate::ride::Kind::{Boat, Helicopter, Plane};
    if now.in_vehicle && !now.paused && matches!(now.kind, Boat | Plane | Helicopter) {
        told.1 += 1;
        match crate::telemetry::engine() {
            Some(e) => tracing::info!("engine: {:.0} rpm of {:.0}, idle {:.0}, gear {} of {}, R2 {} ({:?})", e.rpm, e.redline, e.idle, e.gear, e.top, now.pulls[1], now.kind),
            None => tracing::info!("engine: not told ({:?})", now.kind),
        }
    }
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api) {
    /// Lines said.
    static SAID: Mutex<u32> = Mutex::new(0);
    let (chase, torch, limit) = (settings::police_light() || settings::stars(), settings::torch_light(), settings::weak_light());
    let at = ticks();
    tell_engine(at);
    let heals = settings::healed_light();
    if !(chase || torch || heals || limit.is_some()) || at.saturating_sub(READ_AT.load(Relaxed)) < 100 || !api.has(PLAYER_PED_ID) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let ask = |id: u64, cells: &[u64]| api.has(id).then(|| api.ask(id, cells)[0] as i32);
    let was = SEEN.load(Relaxed);
    let old = unpack(was);
    let mut bits = 0;
    if chase {
        let wanted = ask(WANTED, &[a, b]).unwrap_or(0);
        let evasion = if wanted > 0 { ask(EVASION, &[a, b, 0, 0]) } else { None };
        let now = police(wanted, evasion, old.police);
        if begins(old.police, now) {
            BEGAN_AT.store(at, Relaxed);
        }
        bits |= match now { Police::None | Police::Begins => 0, Police::See => 1, Police::Search => 2, Police::Reported => 3 };
        bits |= if (1..=6).contains(&wanted) { (wanted as u8) << 4 } else { 0 };
    }
    if torch && ask(FLASHLIGHT, &[a, b]).is_some_and(|v| v & 0xFF == 1) {
        bits |= 4;
    }
    if (heals || limit.is_some())
        && let (Some(health), Some(max)) = (ask(HEALTH, &[a, b]), ask(MAX_HEALTH, &[a, b, 0]))
    {
        if limit.is_some_and(|limit| weak(health, max, limit, old.weak)) {
            bits |= 8;
        }
        let (hurt, done) = healed(health, max, HURT.load(Relaxed));
        HURT.store(hurt, Relaxed);
        if done {
            HEALED_AT.store(at, Relaxed);
            if heals {
                tracing::info!("light bar: healed, {health} of {max}");
            }
        }
    }
    SEEN.store(bits, Relaxed);
    READ_AT.store(at, Relaxed);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if bits != was && *said < 200 {
        *said += 1;
        let now = unpack(bits);
        tracing::info!("light bar: police {:?}, {} stars, flashlight {}, low health {}", now.police, now.stars, now.torch, now.weak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_police_as_in_his_log() {
        let mut was = Police::None;
        let mut all = Vec::new();
        let mut begun = Vec::new();
        // Reported, spotted, lost, searched for, spotted by way of 2, away.
        for (wanted, evasion) in [(0, 0), (1, 0), (1, 3), (1, 2), (2, 1), (2, 2), (2, 3), (2, 2), (2, 1), (2, 3), (0, 0)] {
            let is = police(wanted, Some(evasion), was);
            begun.push(begins(was, is));
            was = is;
            all.push(was);
        }
        use Police::{None as N, Reported as R, Search as L, See as S};
        assert_eq!(all, [N, R, L, L, S, S, L, L, S, L, N]);
        assert_eq!(begun.iter().filter(|b| **b).count(), 1);
        assert!(begun[1] && begins(R, S) && begins(N, S) && !begins(L, S) && !begins(S, L) && !begins(S, N));
        assert_eq!((police(2, None, N), police(-1, None, N), police(2, Some(2), N), police(2, Some(2), R)), (S, N, L, L));
    }

    #[test]
    fn healed_from_low_to_half_is_told_once() {
        let mut hurt = false;
        let mut run = |steps: &[i32]| steps.iter().filter(|&&health| { let (h, done) = healed(health, 150, hurt); hurt = h; done }).count();
        assert_eq!(run(&[75, 72, 75, 61, 75]), 0, "a small knock");
        assert_eq!(run(&[59, 65, 74, 75, 75, 90]), 1);
        assert_eq!(run(&[20, 150]), 1, "at once");
        assert_eq!(run(&[20, 0, 150]), 0, "he died");
    }

    #[test]
    fn weak_under_the_limit_and_a_little_over_it() {
        assert!(!weak(75, 150, 30, false) && !weak(45, 150, 30, false) && weak(44, 150, 30, false));
        assert!(weak(50, 150, 30, true) && !weak(53, 150, 30, true), "until 35%");
        assert!(!weak(0, 150, 30, true) && !weak(10, 0, 30, false));
    }
}
