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

/// Where the player is in the water, swimming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Water {
    #[default]
    None,
    /// At the surface.
    Swims,
    Under,
}

const SWIMS: u64 = 0xED6A_4B3D_621C_D89C;
const SWIMS_UNDER: u64 = 0xAC66_D0CB_3FDB_7965;
/// Submersion level of the player in the water (0 to 1): for the log only.
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;
/// 0 none, 1 at the surface, 2 under it.
static WATER: AtomicU8 = AtomicU8::new(0);

/// What there is to show now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub police: Police,
    pub torch: bool,
    pub weak: bool,
    /// Just back at half the health.
    pub healed: bool,
    /// The player has just switched character: to Lucia (or to Jason).
    pub who: Option<(bool, u8)>,
    /// The player is dead, until the respawn.
    pub dead: bool,
    /// An adrenaline shot works.
    pub adrenaline: bool,
    /// The player is smoking a joint, or has just finished one.
    pub joint: Option<u8>,
    /// The player is taking cocaine.
    pub cocaine: bool,
    /// A lightning, just now: which, and whether it is a strong one.
    pub bolt: Option<(u8, bool)>,
    /// There is lightning about, seen or not, and the default colour goes dark with it.
    pub storm: bool,
    pub water: Water,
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
/// The last lightning: its time (ms), its number, and whether it is a strong one. Shown
/// immediately: with this rule, no delay tested in game gave a better result than none.
static BOLT: Mutex<(u64, u8, bool)> = Mutex::new((0, 0, false));

/// The lightning still to be seen at `at`.
fn fading(bolt: (u64, u8, bool), at: u64) -> Option<(u8, bool)> {
    (bolt.0 != 0 && at.saturating_sub(bolt.0) < crate::light::BOLT.as_millis() as u64).then_some((bolt.1, bolt.2))
}

/// A storm is over this long after the last flash (ms); in the storm recorded in game, two flashes
/// were never more than a few seconds apart. Then the time of the last flash, anywhere in the sky.
const OVER: u64 = 20_000;
static FLASHED_AT: AtomicU64 = AtomicU64::new(0);

/// Whether a group shows a flash that it did not show before.
fn flashes(was: &[u8; GROUPS], now: &[u8; GROUPS]) -> bool {
    was.iter().zip(now).any(|(was, now)| *now != 0 && now != was)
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
    if flashes(&was, &now) {
        FLASHED_AT.store(at, Relaxed);
    }
    let mut bolt = BOLT.lock().unwrap_or_else(|e| e.into_inner());
    let (last, number, _) = *bolt;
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
        *bolt = (at, number.wrapping_add(1), bright >= BRIGHT_FROM);
        static SAID: AtomicU8 = AtomicU8::new(0);
        if SAID.load(Relaxed) < 100 {
            SAID.fetch_add(1, Relaxed);
            tracing::info!("light bar: a lightning ({bright:.0}), the camera turned {:.0} and {:.0} up, fov {fov:.1}", heading.to_degrees(), up.to_degrees());
        }
    }
}

/// (player 0) -> the character currently played (u32), according to VISE's protagonist_switcher;
/// and whether a switch is in progress.
const WHO: u64 = 0x6BB6_83FC_651C_CE47;
const SWITCHES: u64 = 0xDDDB_538E_4C47_4272;
const JASON_IS: u32 = 0x072B_3FF4;
const LUCIA_IS: u32 = 0xD058_819F;
static LUCIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SWITCHED_AT: AtomicU64 = AtomicU64::new(0);
/// The character currently played: 0 unknown, 1 Jason, 2 Lucia.
static PLAYS: AtomicU8 = AtomicU8::new(0);

/// Whether the character currently played is Lucia; None: character unknown.
pub(crate) fn lucia() -> Option<bool> {
    match PLAYS.load(Relaxed) {
        0 => None,
        n => Some(n == 2),
    }
}

/// The player is still in transition: the game is loading, a switch is in progress, or the screen is dark.
const TAKEN: [u64; 5] = [LOADS, 0xAD68_86E2_12DF_34E0, 0x20D0_07B8_0AB8_D37F, 0x005D_10DB_F313_339C, SWITCHES];
const LOADS: u64 = 0x6F9A_64F3_8E2B_40A7;

/// The player's camera is active again: on foot, or in a vehicle. Over a long distance that is 8 s
/// after the switch itself (in-game log). Queried for one minute only: other cameras are out of scope.
const CAMERAS: [u64; 2] = [0xB7CB_1BED_799F_158E, 0x7989_721D_EFD1_FBB7];

/// Time from which the switch counts: the current time while the player is still in transition (or the
/// script did not run), if its colour was still on at the last check and it is under five minutes old.
fn counts_from(from: u64, began: u64, last: u64, at: u64, taken: bool) -> u64 {
    let held = taken || at.saturating_sub(last) > 500;
    if held && from != 0 && last.saturating_sub(from) < crate::light::WHO && at.saturating_sub(began) < 300_000 { at } else { from }
}

/// The character currently played, and whether it has changed: `was` is the last known one, None
/// while the game is loading.
fn switched(was: Option<bool>, now: u32) -> (Option<bool>, bool) {
    let now = match now {
        JASON_IS => Some(false),
        LUCIA_IS => Some(true),
        _ => None,
    };
    (now.or(was), now.is_some() && now != was)
}

/// (ped) -> the state of the ped's interaction with an item (u32). The states of a joint, in the
/// order observed in game. Without `smoke_joint_discard` (0x79EEBF15), in which the joint is thrown away.
const ITEM_STATE: u64 = 0x390A_1492_955C_235D;
const JOINT: [u32; 5] = [0x6130_5CC2, 0x0EE3_098C, 0x1AF2_1F22, 0xB7FA_B75E, 0x88C6_7AC9];
/// Cocaine, from the same log: it works about 3 s after this begins.
const COCAINE: u32 = 0x14E9_486F;
static TAKES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The title's byte of whether a focus boost is on: `_SET_PLAYER_SPECIAL_ABILITY_BOOST_ACTIVE`
/// keeps it there (before it those of the health and the stamina), from its code in the title.
const FOCUS_ON: usize = 0x09E2_4BC3;
/// Where it does, as a check of the version: `cmp byte [rip + ..], 0`.
const FOCUS_CODE: (usize, [u8; 7]) = (0x044F_B8CF, [0x80, 0x3D, 0xED, 0x92, 0x92, 0x05, 0x00]);

fn focus_marked() -> bool {
    /// 0: not looked at yet; 1: another version of the title.
    static AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let base = crate::title::base();
    if base != 0 && AT.load(Relaxed) == 0 {
        let known = crate::loader::peek::<[u8; 7]>(base + FOCUS_CODE.0) == Some(FOCUS_CODE.1);
        tracing::info!("light bar: the title's focus boost {}", if known { "can be read" } else { "is not where it was" });
        AT.store(if known { base + FOCUS_ON } else { 1 }, Relaxed);
    }
    let at = Some(AT.load(Relaxed)).filter(|&at| at > 1);
    at.and_then(crate::loader::peek::<u8>) == Some(1)
}

/// A drag of it, and `smoke_joint_discard`.
const DRAG: u32 = 0x1AF2_1F22;
const DISCARD: u32 = 0x79EE_BF15;
/// How long a joint's focus is taken to last, in the game's own time (ms): cocaine's stamina did
/// 30.3 s in the same log.
const FOCUS: u32 = 30_000;

/// The focus effect of a joint: it starts when a joint that has been smoked is thrown away
/// (tested in game), not when one is thrown away before being smoked.
struct Smoke {
    who: u8,
    puffed: bool,
    until: Option<u32>,
}

impl Smoke {
    /// Whether it works, at `timer` of the game.
    fn step(&mut self, item: u32, timer: u32, who: u8, loads: bool) -> bool {
        if loads || who != self.who {
            *self = Smoke { who, puffed: false, until: None };
        }
        match item {
            DRAG => self.puffed = true,
            DISCARD if self.puffed => (self.puffed, self.until) = (false, Some(timer.wrapping_add(FOCUS))),
            0 => self.puffed = false,
            _ => {}
        }
        self.until = self.until.filter(|t| (1..=FOCUS).contains(&t.wrapping_sub(timer)));
        self.until.is_some()
    }
}
static SMOKED_AT: AtomicU64 = AtomicU64::new(0);

/// How far a joint's colour has given way `ms` after it was last smoked, in tenths: in the last
/// second of 1.5 s. None: over.
pub(crate) fn joint_over(ms: u64) -> Option<u8> {
    (ms < 1500).then(|| (ms.saturating_sub(500) / 100) as u8)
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
    Seen { police, torch: bits & 4 != 0, weak: bits & 8 != 0, healed: false, who: None, dead: DEAD.load(Relaxed), adrenaline: ADRENALINE.load(Relaxed), joint: None, cocaine: TAKES.load(Relaxed), bolt: None, storm: false, water: match WATER.load(Relaxed) { 1 => Water::Swims, 2 => Water::Under, _ => Water::None }, stars: bits >> 4, lost: police == Police::Search }
}

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

/// As last read; nothing where that is over a second ago (the script stands still:
/// the pause menu, a loading screen), nor what is off in the menu.
pub(crate) fn now() -> Seen {
    // Not over because the script stands still: the pause menu would light the bar up.
    let storm = settings::storm_dark() && ticks().saturating_sub(FLASHED_AT.load(Relaxed)) < OVER;
    if ticks().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        return Seen { storm, ..Seen::default() };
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
        who: crate::light::who_over(ticks().saturating_sub(SWITCHED_AT.load(Relaxed))).map(|over| (LUCIA.load(Relaxed), over)).filter(|w| settings::who_light(w.0)),
        dead: seen.dead && settings::death_light(),
        adrenaline: seen.adrenaline && settings::adrenaline_light(),
        cocaine: seen.cocaine && settings::cocaine_light(),
        joint: if settings::joint_light() { joint_over(match SMOKED_AT.load(Relaxed) { 0 => u64::MAX, t => ticks().saturating_sub(t) }) } else { None },
        // From under the water there is no sky to be seen.
        bolt: if settings::bolt_light() && seen.water != Water::Under { fading(*BOLT.lock().unwrap_or_else(|e| e.into_inner()), ticks()) } else { None },
        storm,
        water: if settings::wet_light() { seen.water } else { Water::None },
        stars: if settings::stars() { seen.stars } else { 0 },
        lost: seen.lost,
    }
}

/// The engine's speed off the road, for the log: nobody knows yet what the title tells of
/// it in a plane. Every 5 seconds, while the light bar has something to show there.
fn tell_engine(at: u64) {
    static TOLD: Mutex<(u64, u32)> = Mutex::new((0, 0));
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.1 >= 100 || at.saturating_sub(told.0) < 5000 {
        return;
    }
    told.0 = at;
    let now = crate::now();
    if now.in_vehicle && !now.paused && settings::craft_light(&now).is_some() {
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
    let wet = settings::wet_light();
    let (joint, cocaine) = (settings::joint_light(), settings::cocaine_light());
    let who = settings::who_light(false) || settings::who_light(true);
    if settings::bolt_light() || settings::storm_dark() {
        storm(api, at);
        if at.saturating_sub(READ_AT.load(Relaxed)) >= 100 && !(chase || torch || heals || shot || death || wet || who || joint || cocaine || limit.is_some()) {
            READ_AT.store(at, Relaxed);
        }
    }
    if !(chase || torch || heals || shot || death || wet || who || joint || cocaine || limit.is_some()) || at.saturating_sub(READ_AT.load(Relaxed)) < 100 || !api.has(PLAYER_PED_ID) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let ask = |id: u64, cells: &[u64]| api.has(id).then(|| api.ask(id, cells)[0] as i32);
    // While the game loads, the player's ped appears and disappears: held and consumed items are not queried.
    let loads = (who || joint || cocaine || shot) && ask(LOADS, &[0]).is_some_and(|v| v & 0xFF != 0);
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
    if who && api.has(WHO) {
        static PLAYED: Mutex<Option<bool>> = Mutex::new(None);
        static BEGAN: AtomicU64 = AtomicU64::new(0);
        static LAST: AtomicU64 = AtomicU64::new(0);
        let mut played = PLAYED.lock().unwrap_or_else(|e| e.into_inner());
        // Another save is the same as a switch, whoever is played in it.
        static LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let anew = loads && !LOADED.swap(loads, Relaxed);
        if !loads {
            LOADED.store(false, Relaxed);
        }
        // Alive again after a death: handled in the same way.
        static DIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let died = ask(IS_DEAD, &[a, b]).is_some_and(|v| v & 0xFF == 1);
        let back = DIED.swap(died, Relaxed) && !died;
        if back {
            tracing::info!("light bar: he is back after his death");
        }
        let (now, news) = switched(if anew || back { None } else { *played }, api.ask(WHO, &[0])[0] as u32);
        if now != *played {
            tracing::info!("light bar: he plays {} (a switch under way: {:?})", if now == Some(true) { "Lucia" } else { "Jason" }, ask(SWITCHES, &[0]).map(|v| v & 0xFF));
        }
        *played = now;
        PLAYS.store(now.map_or(0, |lucia| 1 + u8::from(lucia)), Relaxed);
        if news {
            LUCIA.store(now == Some(true), Relaxed);
            SWITCHED_AT.store(at, Relaxed);
            BEGAN.store(at, Relaxed);
        } else {
            let tells = |id: &u64| ask(*id, &[0]).is_some_and(|v| v & 0xFF != 0);
            let looks = at.saturating_sub(BEGAN.load(Relaxed)) < 60_000 && !CAMERAS.iter().any(tells);
            let taken = looks || TAKEN.iter().any(tells);
            SWITCHED_AT.store(counts_from(SWITCHED_AT.load(Relaxed), BEGAN.load(Relaxed), LAST.load(Relaxed), at, taken), Relaxed);
        }
        LAST.store(at, Relaxed);
    }
    let item = if !loads && (joint || cocaine || shot) { ask(ITEM_STATE, &[a, b]).map_or(0, |v| v as u32) } else { 0 };
    if (cocaine && item == COCAINE) != TAKES.swap(cocaine && item == COCAINE, Relaxed) {
        tracing::info!("light bar: cocaine {}", if item == COCAINE { "is taken" } else { "was taken" });
    }
    if joint && JOINT.contains(&item) {
        if at.saturating_sub(SMOKED_AT.swap(at, Relaxed)) > 10_000 {
            tracing::info!("light bar: he smokes a joint");
        }
    }
    let stamina = shot && !loads && ask(DEPLETION, &[a, b]).is_some_and(|v| (0.0..0.75).contains(&f32::from_bits(v as u32)));
    // A joint gives focus: detected by the title's own marker or, if that is never seen, by a time
    // counted from the moment the joint has been smoked.
    static SMOKE: Mutex<Smoke> = Mutex::new(Smoke { who: 0, puffed: false, until: None });
    let timed = shot && api.has(crate::pace::TIMER) && {
        let timer = api.ask(crate::pace::TIMER, &[])[0] as u32;
        SMOKE.lock().unwrap_or_else(|e| e.into_inner()).step(item, timer, PLAYS.load(Relaxed), loads)
    };
    let marked = shot && !loads && focus_marked();
    static SEEN_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static MARKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if marked != MARKED.swap(marked, Relaxed) {
        tracing::info!("light bar: the title's focus boost {}", if marked { "is on" } else { "is off" });
    }
    // Trusted once it was on with a joint: only then it tells when that is over.
    let trusted = SEEN_ON.fetch_or(marked && timed, Relaxed) || marked;
    let works = stamina || marked || timed && !trusted;
    if works && !JOINT.contains(&item) {
        // It works: the joint's own colour does not come back after it.
        SMOKED_AT.store(0, Relaxed);
    }
    if works != ADRENALINE.swap(works, Relaxed) {
        tracing::info!("light bar: the boost {}", if works { "works" } else { "is over" });
    }
    let dead = death && ask(IS_DEAD, &[a, b]).is_some_and(|v| v & 0xFF == 1);
    if dead != DEAD.swap(dead, Relaxed) {
        tracing::info!("light bar: the player is {}", if dead { "dead" } else { "back" });
    }
    let yes = |id: u64| ask(id, &[a, b]).is_some_and(|v| v & 0xFF == 1);
    let water = if !wet { 0 } else if yes(SWIMS_UNDER) { 2 } else { u8::from(yes(SWIMS)) };
    // While the game loads, the player is deep in the sea for a moment (in-game log): the water counts
    // only after the player has been out of it once.
    static DRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    DRY.fetch_or(wet && water == 0, Relaxed);
    let water = if DRY.load(Relaxed) { water } else { 0 };
    static WET_SAID: AtomicU8 = AtomicU8::new(0);
    if water != WATER.swap(water, Relaxed) && WET_SAID.load(Relaxed) < 100 {
        WET_SAID.fetch_add(1, Relaxed);
        let level = ask(SUBMERGED, &[a, b]).map_or(f32::NAN, |v| f32::from_bits(v as u32));
        tracing::info!("light bar: {}, {level:.2} of him in the water", ["not swimming", "swimming", "under water"][usize::from(water)]);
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
    fn a_lightning_is_shown_at_once_until_it_has_faded() {
        let bolt = (10_000, 3, true);
        assert_eq!([10_000, 10_719, 10_720].map(|at| fading(bolt, at)), [Some((3, true)), Some((3, true)), None]);
        assert_eq!((fading(bolt, 9_990), fading((0, 0, false), 5)), (Some((3, true)), None), "none yet");
    }

    #[test]
    fn a_new_flash_keeps_the_storm_going() {
        let none = [0; GROUPS];
        let four = [0, 0, 4, 0, 0, 0, 0, 0];
        assert!(flashes(&none, &four) && flashes(&four, &[0, 0, 3, 0, 0, 0, 0, 0]) && flashes(&four, &[7, 0, 4, 0, 0, 0, 0, 0]));
        assert!(!flashes(&none, &none) && !flashes(&four, &four) && !flashes(&four, &none), "none, the same one, its end");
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
    fn a_joint_works_once_it_is_smoked() {
        let new = || Smoke { who: 1, puffed: false, until: None };
        // Thrown away immediately: states from an in-game log.
        let mut s = new();
        assert!([0x6130_5CC2, 0x0EE3_098C, DISCARD, 0].iter().all(|&i| !s.step(i, 1000, 1, false)));
        // Smoked.
        let mut s = new();
        assert!([0x6130_5CC2, DRAG].iter().all(|&i| !s.step(i, 1000, 1, false)));
        assert!(s.step(DISCARD, 2000, 1, false) && s.step(DISCARD, 3000, 1, false) && s.step(0, 31_900, 1, false));
        assert!(!s.step(0, 32_000, 1, false) && !s.step(0, 33_000, 1, false));
        // Another character, and a save loaded: over.
        for (who, loads) in [(2, false), (1, true)] {
            let mut s = new();
            s.step(DRAG, 0, 1, false);
            assert!(s.step(DISCARD, 100, 1, false) && !s.step(0, 200, who, loads));
        }
    }

    #[test]
    fn a_switch_counts_from_when_he_is_there() {
        assert_eq!(counts_from(1000, 1000, 1100, 1200, false), 1000, "there at once");
        assert_eq!(counts_from(1000, 1000, 1100, 1200, true), 1200, "on the way");
        assert_eq!(counts_from(1000, 1000, 1100, 9000, false), 9000, "the script stood still");
        assert_eq!(counts_from(1000, 1000, 5000, 5100, true), 1000, "over: a dark screen later is something else");
        assert_eq!(counts_from(300_900, 1000, 301_000, 301_100, true), 300_900, "not for ever");
        assert_eq!(counts_from(0, 0, 100, 200, true), 0, "never switched");
    }

    #[test]
    fn a_switch_is_from_one_known_to_the_other() {
        assert_eq!(switched(None, JASON_IS), (Some(false), true), "the game loads");
        assert_eq!(switched(None, 0), (None, false));
        assert_eq!(switched(Some(false), LUCIA_IS), (Some(true), true));
        assert_eq!(switched(Some(true), LUCIA_IS), (Some(true), false));
        assert_eq!(switched(Some(true), 0), (Some(true), false), "not told in between");
        assert_eq!(switched(Some(true), JASON_IS), (Some(false), true));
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
