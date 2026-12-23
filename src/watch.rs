//! What the light bar shows beside the driving: the police after the player, the
//! flashlight, low health. Asked of the title from the script, ten times a second and
//! only what is chosen in the menu.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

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

/// Lightning in the clouds, in build 1.0.2.1 (from a storm recorded in game, with a key press at
/// each visible flash: the rule of [`flash`] detects 76 of 80). Up to eight contiguous groups of
/// up to ten flashes. A group: its position, the seconds until it begins at +0x10 (below 0 from
/// then on), the number of flashes still to come at +0x14. Then its flashes, 0x20 bytes each,
/// shown one after another starting with the last: the position, the brightness at +0x1C, and
/// at +0x18 the progress of the flash, 0 to 1 within about 0.1 s.
const CLOUDS: usize = 0x9AA_BD00;
const GROUPS: usize = 8;
const GROUP: usize = 0x160 / 4;
type Clouds = [u32; GROUPS * GROUP];
/// Visibility thresholds of a flash, observed in game: brightness (divided by the square of the distance in
/// kilometres), and angular offset from the camera direction (radians). From 60, all but a few of the
/// observed flashes are reported, but a third of the reported ones were not observed; from 100, a quarter.
const SEEN_FROM: f32 = 100.0;
const BRIGHT_FROM: f32 = 200.0;
const BESIDE: f32 = 0.9;
/// Two a second at most.
const BETWEEN: u64 = 500;
const CAMERA: u64 = 0x13D4_BE90_ACAD_1FDA;
/// In radians: the heading 0 to the north.
const CAMERA_TURNED: u64 = 0x7A22_D935_9FD9_7A42;
/// From the picture's top to its bottom.
const CAMERA_FOV: u64 = 0xE1AF_7095_FB50_8868;
/// The last lightnings, the newest last: when (ms), its number, and whether it is strong.
/// Several, as each is shown only after the delay.
static BOLTS: Mutex<[(u64, u8, bool); 12]> = Mutex::new([(0, 0, false); 12]);

/// Whether a lightning is shown, `since` the title told of it (ms). The picture of it comes
/// to the screen some frames later, the report to the pad at once.
fn shows(since: u64, delay: u64) -> bool {
    since >= delay && since - delay < crate::light::BOLT.as_millis() as u64
}

/// The lightning to be shown at `at`: the newest whose time has come.
fn due(bolts: &[(u64, u8, bool)], at: u64, delay: u64) -> Option<(u8, bool)> {
    bolts.iter().rev().find(|b| b.0 != 0 && shows(at.saturating_sub(b.0), delay)).map(|b| (b.1, b.2))
}

/// The flash each group shows now: its number from 1 on, 0 for none.
fn lit(clouds: &Clouds) -> [u8; GROUPS] {
    std::array::from_fn(|g| {
        let group = &clouds[g * GROUP..][..GROUP];
        let n = group[5] as usize;
        let done = if (1..=10).contains(&n) { f32::from_bits(group[n * 8 + 6]) } else { 0.0 };
        if done > 0.0 && done < 1.0 { n as u8 } else { 0 }
    })
}

/// How bright that flash is from the camera, 0 where it does not look.
fn flash(clouds: &Clouds, group: usize, n: u8, camera: [f32; 2], heading: f32) -> f32 {
    let one = &clouds[group * GROUP + usize::from(n) * 8..][..8];
    let [x, y] = [f32::from_bits(one[0]) - camera[0], f32::from_bits(one[1]) - camera[1]];
    let far = x.hypot(y).max(100.0);
    let ahead = (y * heading.cos() - x * heading.sin()) / far;
    let bright = f32::from_bits(one[7]) / (far / 1000.0).powi(2);
    if ahead >= BESIDE.cos() && bright.is_finite() { bright } else { 0.0 }
}

/// Whether there is sky in the picture: `up`, how far the camera looks over the horizon
/// (radians); `fov` in radians or degrees, as the title has it.
fn sky(up: f32, fov: f32) -> bool {
    let fov = if fov > 4.0 { fov.to_radians() } else { fov };
    let half = if (0.1..2.5).contains(&fov) { fov / 2.0 } else { 0.4 };
    up + half > 0.05
}

/// From the script, each frame: a flash lasts some of them.
fn storm(api: &Api, at: u64) {
    static WAS: Mutex<[u8; GROUPS]> = Mutex::new([0; GROUPS]);
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*KNOWN.get_or_init(|| api.game_version() == crate::BUILD) {
        return;
    }
    let Some(clouds) = crate::loader::peek::<Clouds>(api.game_base() + CLOUDS) else { return };
    let now = lit(&clouds);
    let was = std::mem::replace(&mut *WAS.lock().unwrap_or_else(|e| e.into_inner()), now);
    let mut bolts = BOLTS.lock().unwrap_or_else(|e| e.into_inner());
    let (last, number, _) = bolts[11];
    if now == was || at.saturating_sub(last) < BETWEEN {
        return;
    }
    let [low, _] = api.ask(CAMERA, &[]);
    let camera = [low as u32, (low >> 32) as u32].map(f32::from_bits);
    let [turned, heading] = api.ask(CAMERA_TURNED, &[2]);
    let (up, heading) = (f32::from_bits(turned as u32), f32::from_bits(heading as u32));
    let fov = if api.has(CAMERA_FOV) { f32::from_bits(api.ask(CAMERA_FOV, &[])[0] as u32) } else { 0.0 };
    if !sky(up, fov) {
        return;
    }
    let new = (0..GROUPS).filter(|&g| now[g] != 0 && now[g] != was[g]);
    let bright = new.map(|g| flash(&clouds, g, now[g], camera, heading)).fold(0.0, f32::max);
    if bright >= SEEN_FROM {
        bolts.rotate_left(1);
        bolts[11] = (at, number.wrapping_add(1), bright >= BRIGHT_FROM);
        static SAID: AtomicU8 = AtomicU8::new(0);
        if SAID.load(Relaxed) < 100 {
            SAID.fetch_add(1, Relaxed);
            tracing::info!("light bar: a lightning ({bright:.0}), the camera turned {:.0} and {:.0} up, fov {fov:.1}", heading.to_degrees(), up.to_degrees());
        }
    }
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

/// In ms, to the ms: GetTickCount64 goes on by 16 at once, too much for the lightning's
/// delay. Far from 0, which is "never" here.
fn ticks() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    1_000_000_000 + START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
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
        bolt: if settings::bolt_light() { due(&BOLTS.lock().unwrap_or_else(|e| e.into_inner())[..], ticks(), settings::bolt_delay()) } else { None },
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
    fn a_lightning_is_shown_after_the_delay() {
        assert_eq!([0, 99, 100, 819, 820].map(|since| shows(since, 100)), [false, false, true, true, false]);
        assert!(shows(0, 0) && !shows(720, 0));
        // Two within a long delay: each at its own time.
        let bolts = [(0, 0, false), (10_000, 1, true), (10_600, 2, false)];
        assert_eq!([10_500, 11_000, 11_599, 11_600, 12_319, 12_320].map(|at| due(&bolts, at, 1000)), [None, Some((1, true)), Some((1, true)), Some((2, false)), Some((2, false)), None]);
    }

    #[test]
    fn lightning_in_the_clouds_as_the_camera_sees_it() {
        let mut clouds: Clouds = [0; GROUPS * GROUP];
        assert_eq!(lit(&clouds), [0; GROUPS]);
        // The third group of the recorded storm: four flashes, the last one first.
        let at = 2 * GROUP;
        clouds[at + 4] = 1.05f32.to_bits();
        clouds[at + 5] = 4;
        assert_eq!(lit(&clouds)[2], 0, "not begun");
        let one = at + 4 * 8;
        for (i, v) in [(0, 0.0f32), (1, 3000.0), (2, 302.0), (6, 0.37), (7, 1440.0)] {
            clouds[one + i] = v.to_bits();
        }
        assert_eq!(lit(&clouds), [0, 0, 4, 0, 0, 0, 0, 0]);
        let seen = |camera, heading| flash(&clouds, 2, 4, camera, heading);
        assert_eq!(seen([0.0, 0.0], 0.0), 160.0, "3 km to the north");
        assert!(seen([0.0, -3000.0], 0.0) < SEEN_FROM, "6 km");
        assert_eq!(seen([0.0, 0.0], 1.5), 0.0, "beside");
        assert_eq!(seen([0.0, 6000.0], 0.0), 0.0, "behind");
        // West is a quarter to the left.
        assert!(seen([3000.0, 3000.0], std::f32::consts::FRAC_PI_2) > 100.0 && seen([3000.0, 3000.0], -std::f32::consts::FRAC_PI_2) == 0.0);
        clouds[one + 6] = 1.09f32.to_bits();
        assert_eq!(lit(&clouds)[2], 0, "over");
        // Straight ahead, the ground, and a view over the horizon with the field of view observed in game.
        assert!(sky(0.0, 50.0) && sky(0.49, 0.87) && !sky(-0.6, 50.0) && !sky(-0.6, 0.87) && sky(-0.3, 50.0));
        assert!(sky(0.0, f32::NAN) && !sky(-1.0, 0.0));
        clouds[at + 5] = 70_000;
        assert_eq!(lit(&clouds)[2], 0, "not as known");
        clouds[one + 7] = f32::NAN.to_bits();
        assert_eq!(flash(&clouds, 2, 4, [0.0, 0.0], 0.0), 0.0);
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
