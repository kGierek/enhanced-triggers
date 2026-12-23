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
    /// The player is dead, until the respawn.
    pub dead: bool,
    /// An adrenaline shot works.
    pub adrenaline: bool,
    /// A lightning, just now: which, and whether it is a strong one.
    pub bolt: Option<(u8, bool)>,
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

/// Stamina lasts twice as long while an adrenaline shot is active (in-game log: 0.5 for the
/// 56 seconds of its effect, 1.0 before and after).
const DEPLETION: u64 = 0xA65F_76A4_7DA0_922A;
static ADRENALINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const IS_DEAD: u64 = 0x18AF_B445_82A4_E077;
static DEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Current brightness of the lightning in the sky, next to the value that `FORCE_LIGHTNING_FLASH`
/// sets, in build 1.0.2.1 (in-game log): 0 without lightning; 2500 to 7400 immediately with a bolt,
/// back to 0 after one second; 0.3 to 1.3 for some frames with a faint flash in the clouds.
const BRIGHTNESS: usize = 0x9AA_CAF4;
/// The last lightning: when (ms), and its number, twice, and 1 more where it is strong.
static BOLT_AT: AtomicU64 = AtomicU64::new(0);
static BOLT: AtomicU8 = AtomicU8::new(0);

/// Whether a lightning is shown, `since` the title told of it (ms). The picture of it comes
/// to the screen some frames later, the report to the pad at once.
fn shows(since: u64, delay: u64) -> bool {
    since >= delay && since - delay < crate::light::BOLT.as_millis() as u64
}

/// Whether a lightning begins, and a strong one: from `was` to `now`, `since` the last (ms).
/// Two a second at most.
fn begins_bolt(was: f32, now: f32, since: u64) -> Option<bool> {
    if !now.is_finite() || !was.is_finite() || since < 500 {
        None
    } else if (1000.0..1e6).contains(&now) && was < 1000.0 {
        Some(true)
    } else {
        ((0.2..20.0).contains(&now) && (0.0..0.05).contains(&was)).then_some(false)
    }
}

/// From the script, each frame: a faint one is over after three of them.
fn storm(api: &Api, at: u64) {
    static WAS: Mutex<f32> = Mutex::new(0.0);
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*KNOWN.get_or_init(|| api.game_version() == crate::BUILD) {
        return;
    }
    let Some(now) = crate::loader::peek::<f32>(api.game_base() + BRIGHTNESS) else { return };
    let mut was = WAS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(strong) = begins_bolt(*was, now, at.saturating_sub(BOLT_AT.load(Relaxed))) {
        BOLT.store((BOLT.load(Relaxed) & !1).wrapping_add(2) | u8::from(strong), Relaxed);
        BOLT_AT.store(at, Relaxed);
        static SAID: AtomicU8 = AtomicU8::new(0);
        if SAID.load(Relaxed) < 100 {
            SAID.fetch_add(1, Relaxed);
            tracing::info!("light bar: a {} lightning ({now:.1})", if strong { "strong" } else { "faint" });
        }
    }
    *was = now;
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
    Seen { police, torch: bits & 4 != 0, weak: bits & 8 != 0, healed: false, dead: DEAD.load(Relaxed), adrenaline: ADRENALINE.load(Relaxed), bolt: None, stars: bits >> 4, lost: police == Police::Search }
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
        dead: seen.dead && settings::death_light(),
        adrenaline: seen.adrenaline && settings::adrenaline_light(),
        bolt: (settings::bolt_light() && shows(ticks().saturating_sub(BOLT_AT.load(Relaxed)), settings::bolt_delay())).then(|| {
            let bolt = BOLT.load(Relaxed);
            (bolt >> 1, bolt & 1 != 0)
        }),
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
    let (heals, shot, death) = (settings::healed_light(), settings::adrenaline_light(), settings::death_light());
    if settings::bolt_light() {
        storm(api, at);
        if at.saturating_sub(READ_AT.load(Relaxed)) >= 100 && !(chase || torch || heals || shot || death || limit.is_some()) {
            READ_AT.store(at, Relaxed);
        }
    }
    if !(chase || torch || heals || shot || death || limit.is_some()) || at.saturating_sub(READ_AT.load(Relaxed)) < 100 || !api.has(PLAYER_PED_ID) {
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
    let works = shot && ask(DEPLETION, &[a, b]).is_some_and(|v| (0.0..0.75).contains(&f32::from_bits(v as u32)));
    if works != ADRENALINE.swap(works, Relaxed) {
        tracing::info!("light bar: the adrenaline shot {}", if works { "works" } else { "is over" });
    }
    let dead = death && ask(IS_DEAD, &[a, b]).is_some_and(|v| v & 0xFF == 1);
    if dead != DEAD.swap(dead, Relaxed) {
        tracing::info!("light bar: the player is {}", if dead { "dead" } else { "back" });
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

    /// Brightness values from an in-game log: bolts, faint flashes, and the values that follow them.
    #[test]
    fn a_lightning_is_told_once() {
        let run = |values: &[f32]| {
            let (mut was, mut at, mut last, mut all) = (0.0, 10_000u64, 0u64, Vec::new());
            for &now in values {
                if let Some(strong) = begins_bolt(was, now, at - last) {
                    last = at;
                    all.push(strong);
                }
                (was, at) = (now, at + 19);
            }
            all
        };
        assert_eq!(run(&[0.0, 0.0, 3710.8, 5701.3, 7399.2, 2898.3, 1196.8, 2363.3, 458.7, 1006.8, 33.6, 0.0]), [true], "one bolt, however it flickers");
        assert_eq!(run(&[0.0, 0.742, 0.751, 0.0, 0.0, 1.261, 0.825, 0.0]), [false], "no more than two a second");
        assert_eq!(run(&[0.0, 0.002, 0.002, 0.0, f32::NAN, 0.0, -5.0]), [], "nothing");
        assert_eq!(run(&[0.0, 400.0, 2453.0]), [true]);
        assert_eq!([0, 99, 100, 819, 820].map(|since| shows(since, 100)), [false, false, true, true, false]);
        assert!(shows(0, 0) && !shows(720, 0));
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
