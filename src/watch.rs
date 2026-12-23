//! What the light bar shows beside the driving: the police after the player, the
//! flashlight, low health. Asked of the title from the script, ten times a second and
//! only what is chosen in the menu.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::light::{Effect, Flash};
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
    /// Something that has just happened, as the game marks it.
    pub flash: Option<(u8, crate::light::Flash, bool)>,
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

/// The player's camera is active again: on foot, or in a vehicle. That is up to 9 s after the last
/// of [`TAKEN`] (in-game logs: 8.3 over a long distance, 6.9 after a load, 8.8 after a death).
const CAMERAS: [u64; 2] = [0xB7CB_1BED_799F_158E, 0x7989_721D_EFD1_FBB7];
/// It is waited for so long (ms) and no longer: a scene's camera is none of its business.
const AWAITED: u64 = 15_000;

/// The character currently played, and whether it has changed: `was` is the last known one, None
/// where any character counts as a change.
fn switched(was: Option<bool>, now: u32) -> (Option<bool>, bool) {
    let now = match now {
        JASON_IS => Some(false),
        LUCIA_IS => Some(true),
        _ => None,
    };
    (now.or(was), now.is_some() && now != was)
}

/// The character switched to, and the time from which that character's colour counts.
struct Switch {
    /// The last one known: Lucia, or Jason.
    played: Option<bool>,
    loads: bool,
    died: bool,
    /// Time of the switch to this character; time from which its colour counts (for another
    /// [`crate::light::WHO`]); time of the last check; time when the game last reported a transition (ms).
    began: u64,
    from: u64,
    last: u64,
    told: u64,
    /// The transition is complete: the colour is no longer held, and nothing more is queried.
    there: bool,
}

impl Switch {
    const NEW: Switch = Switch { played: None, loads: false, died: false, began: 0, from: 0, last: 0, told: 0, there: true };

    /// At `at` the character played is `now`. Its colour begins when it is switched to, when a save is
    /// loaded (not earlier: until then it may still be the previous character), and on a respawn after
    /// death: returns which of these, if any. The colour counts from the moment the transition is
    /// complete: no longer `taken`, and the player's `camera` active. Both are queried only until then.
    fn step(&mut self, at: u64, now: u32, died: bool, loads: bool, taken: impl Fn() -> bool, camera: impl Fn() -> bool) -> Option<&'static str> {
        let loaded = std::mem::replace(&mut self.loads, loads) && !loads;
        let back = std::mem::replace(&mut self.died, died) && !died;
        let (played, news) = switched(if loaded || back { None } else { self.played }, now);
        self.played = played;
        if news {
            (self.began, self.from, self.told, self.there) = (at, at, at, false);
        } else if !self.there {
            // The script stands still at times as the game loads.
            if at.saturating_sub(self.last) > 500 || taken() {
                self.told = at;
            }
            self.there = at.saturating_sub(self.began) >= 300_000 || self.told != at && (at.saturating_sub(self.told) >= AWAITED || camera());
            if !self.there {
                self.from = at;
            }
        }
        self.last = at;
        news.then_some(if back { "back after his death" } else if loaded { "a save is loaded" } else { "switched to" })
    }
}

/// ("jason" or "lucia") -> the character's Criminal Profile: the score (f32, -100 to 10; a violent
/// action lowers it, a professional one raises it), its level (i32: 7 Professional, 5 Hardened,
/// 4 Violent, 2 Psycho) and its state (i32: 3 is Irredeemable). From Kerosene's research/temperament.
const PROFILE: [u64; 3] = [0xDBC5_FD94_E329_B1B7, 0x6FD0_83FF_CF8D_1155, 0x8E7E_5529_D775_CC9F];
const PROFILE_OF: [u32; 2] = [0x257E_5BAC, 0x2FE5_AF54];
/// -> Jason and Lucia's relationship (f32, 0 to 100), and from where on its levels are (Kerosene's
/// relationship.cpp): Running on Empty, Not So Hot, Crazy in Love, Hot Together.
const LOVE: u64 = 0x90E7_41FD_01D3_9097;
const LOVE_LEVELS: [f32; 3] = [21.0, 61.0, 86.0];

/// The Criminal Profile of that level ([`PROFILE`]'s second, 0 where its third is 3).
fn rank(level: i32) -> Option<Flash> {
    Some(match level {
        7 => Flash::Professional,
        5 => Flash::Hardened,
        4 => Flash::Violent,
        2 => Flash::Psycho,
        0 => Flash::Irredeemable,
        _ => return None,
    })
}

/// What the game stores for the character: a value, and the level that results from it.
type Kept = (f32, i32);

/// Whether it went up, and by a whole level; None: not at all, or nothing is known from before.
fn moved(was: Option<Kept>, now: Kept) -> Option<(bool, bool)> {
    let was = was?;
    if now.1 != was.1 {
        return Some((now.1 > was.1, true));
    }
    ((now.0 - was.0).abs() >= 0.01).then_some((now.0 > was.0, false))
}

/// (ped) -> the state of the ped's interaction with an item (u32). The states of a joint, in the
/// order observed in game. Without `smoke_joint_discard` (0x79EEBF15), in which the joint is thrown away.
const ITEM_STATE: u64 = 0x390A_1492_955C_235D;
const JOINT: [u32; 5] = [0x6130_5CC2, 0x0EE3_098C, 0x1AF2_1F22, 0xB7FA_B75E, 0x88C6_7AC9];
/// Cocaine, from the same log: it works about 3 s after this begins.
const COCAINE: u32 = 0x14E9_486F;
static TAKES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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
    /// Whether the effect is active at the game's `timer`. `over`: the player died, or another save is loaded.
    fn step(&mut self, item: u32, timer: u32, who: u8, over: bool) -> bool {
        if over || who != self.who {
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
    Seen { police, torch: bits & 4 != 0, weak: bits & 8 != 0, healed: false, flash: None, who: None, dead: DEAD.load(Relaxed), adrenaline: ADRENALINE.load(Relaxed), joint: None, cocaine: TAKES.load(Relaxed), bolt: None, storm: false, water: match WATER.load(Relaxed) { 1 => Water::Swims, 2 => Water::Under, _ => Water::None }, stars: bits >> 4, lost: police == Police::Search }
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
        flash: crate::hits::now(),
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

/// A save is being loaded: no time to ask for people.
static LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn loading() -> bool {
    LOADING.load(Relaxed)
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
    let [hits, profile, love] = [Effect::Hits, Effect::Profile, Effect::Love].map(|e| Flash::ALL.into_iter().any(|f| f.effect() == e && settings::flash_light(f)));
    if settings::bolt_light() || settings::storm_dark() {
        storm(api, at);
        if at.saturating_sub(READ_AT.load(Relaxed)) >= 100 && !(chase || torch || heals || shot || death || wet || who || profile || love || hits || joint || cocaine || limit.is_some()) {
            READ_AT.store(at, Relaxed);
        }
    }
    if !(chase || torch || heals || shot || death || wet || who || profile || love || hits || joint || cocaine || limit.is_some()) || at.saturating_sub(READ_AT.load(Relaxed)) < 100 || !api.has(PLAYER_PED_ID) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let ask = |id: u64, cells: &[u64]| api.has(id).then(|| api.ask(id, cells)[0] as i32);
    // While the game loads, the player's ped appears and disappears: held and consumed items are not queried.
    let loads = (who || profile || love || hits || joint || cocaine || shot) && ask(LOADS, &[0]).is_some_and(|v| v & 0xFF != 0);
    LOADING.store(loads, Relaxed);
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
    let died = (who || shot || death) && ask(IS_DEAD, &[a, b]).is_some_and(|v| v & 0xFF == 1);
    // Also for the joint: its focus belongs to the character who smoked it.
    if (who || shot || profile || love) && api.has(WHO) {
        static SWITCH: Mutex<Switch> = Mutex::new(Switch::NEW);
        let mut switch = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        let tells = |id: &u64| ask(*id, &[0]).is_some_and(|v| v & 0xFF != 0);
        let whom = api.ask(WHO, &[0])[0] as u32;
        let news = switch.step(at, whom, died, loads, || TAKEN.iter().any(tells), || CAMERAS.iter().any(tells));
        PLAYS.store(switch.played.map_or(0, |lucia| 1 + u8::from(lucia)), Relaxed);
        if let (Some(lucia), Some(why)) = (switch.played, news) {
            tracing::info!("light bar: he plays {}: {why}", if lucia { "Lucia" } else { "Jason" });
            LUCIA.store(lucia, Relaxed);
        }
        SWITCHED_AT.store(switch.from, Relaxed);
        // The character's profile, and the relationship of both characters: within this save only, and the
        // previous value belongs to the character currently played.
        static KEPT: Mutex<[Option<(bool, Kept)>; 2]> = Mutex::new([None; 2]);
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let settled = !loads && news.is_none();
        let is = [
            switch.played.filter(|_| profile && settled && PROFILE.iter().all(|&id| api.has(id))).map(|lucia| {
                let [score, level, state] = PROFILE.map(|id| api.ask(id, &[u64::from(PROFILE_OF[usize::from(lucia)])])[0] as u32);
                (lucia, (f32::from_bits(score), if state == 3 { 0 } else { level as i32 }))
            }),
            (love && settled && api.has(LOVE)).then(|| {
                let value = f32::from_bits(api.ask(LOVE, &[])[0] as u32);
                (false, (value, LOVE_LEVELS.iter().filter(|&&from| value >= from).count() as i32))
            }),
        ];
        for (n, is) in is.into_iter().enumerate() {
            let is = is.filter(|i| i.1.0.is_finite());
            let was = kept[n].filter(|w| is.is_some_and(|i| i.0 == w.0)).map(|w| w.1);
            kept[n] = is;
            let Some((_, now)) = is else { continue };
            static SAID: AtomicU64 = AtomicU64::new(0);
            if was != Some(now) && SAID.fetch_add(1, Relaxed) < 200 {
                tracing::info!("light bar: {} {:.2}, level {} (before: {was:?})", ["criminal profile", "relationship"][n], now.0, now.1);
            }
            if let Some((up, level)) = moved(was, now) {
                let small = [[Flash::ProfileDown, Flash::ProfileUp], [Flash::LoveDown, Flash::LoveUp]][n][usize::from(up)];
                match rank(now.1).filter(|&r| n == 0 && level && settings::flash_light(r)) {
                    Some(rank) => crate::hits::add(rank, true),
                    // Its colour is off: as any other action. No colours of their own: as a level of the relationship.
                    None => crate::hits::add(small, level && !(n == 0 && settings::each_profile())),
                }
            }
        }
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
    // A joint gives focus: the game does not report that, only that the joint has been smoked.
    static SMOKE: Mutex<Smoke> = Mutex::new(Smoke { who: 0, puffed: false, until: None });
    let focus = shot && api.has(crate::pace::TIMER) && {
        let timer = api.ask(crate::pace::TIMER, &[])[0] as u32;
        SMOKE.lock().unwrap_or_else(|e| e.into_inner()).step(item, timer, PLAYS.load(Relaxed), loads || died)
    };
    let works = stamina || focus;
    if works && !JOINT.contains(&item) {
        // It works: the joint's own colour does not come back after it.
        SMOKED_AT.store(0, Relaxed);
    }
    if works != ADRENALINE.swap(works, Relaxed) {
        tracing::info!("light bar: the boost {}", if works { "works" } else { "is over" });
    }
    let dead = death && died;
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
    fn each_profile_has_a_flash_of_its_own() {
        assert_eq!([7, 5, 4, 2, 0].map(rank), [Flash::Professional, Flash::Hardened, Flash::Violent, Flash::Psycho, Flash::Irredeemable].map(Some));
        assert_eq!(rank(3), None);
        assert!(Flash::ALL.iter().enumerate().all(|(n, &f)| f as usize == n));
    }

    #[test]
    fn what_the_game_keeps_of_him_goes_up_and_down() {
        assert_eq!(moved(None, (-25.0, 5)), None, "a save is loaded");
        assert_eq!(moved(Some((-25.0, 5)), (-25.0, 5)), None);
        assert_eq!(moved(Some((-25.0, 5)), (-25.5, 5)), Some((false, false)));
        assert_eq!(moved(Some((-25.0, 5)), (-24.0, 5)), Some((true, false)));
        assert_eq!(moved(Some((-40.5, 5)), (-42.5, 4)), Some((false, true)), "Hardened to Violent");
        assert_eq!(moved(Some((-90.0, 2)), (-90.0, 0)), Some((false, true)), "Irredeemable");
        assert_eq!(moved(Some((60.0, 1)), (62.0, 2)), Some((true, true)));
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
        // Another character; a save loaded, or the player has died: the effect is over.
        for (who, over) in [(2, false), (1, true)] {
            let mut s = new();
            s.step(DRAG, 0, 1, false);
            assert!(s.step(DISCARD, 100, 1, false) && !s.step(0, 200, who, over));
        }
    }

    /// When the character's colour is shown (first and last check, ms), checked every 0.1 s until `to`.
    /// Input as observed in game: the character currently played, dead, loading, in transition, the camera.
    fn shown(to: u64, tells: impl Fn(u64) -> (u32, bool, bool, bool, bool)) -> Vec<(bool, u64, u64)> {
        const T0: u64 = 10_000_000;
        let mut switch = Switch::NEW;
        let mut all: Vec<(bool, u64, u64)> = Vec::new();
        for t in (0..to).step_by(100) {
            let (whom, died, loads, taken, camera) = tells(t);
            switch.step(T0 + t, whom, died, loads, || taken || loads, || camera);
            let Some(lucia) = switch.played.filter(|_| switch.from != 0 && crate::light::who_over(T0 + t - switch.from).is_some()) else { continue };
            match all.last_mut().filter(|l| l.0 == lucia && l.2 + 100 == t) {
                Some(l) => l.2 = t,
                None => all.push((lucia, t, t)),
            }
        }
        all
    }

    #[test]
    fn whom_he_comes_to_is_shown_until_he_is_there() {
        let within = |t: u64, spans: &[(u64, u64)]| spans.iter().any(|s| (s.0..s.1).contains(&t));
        // Game start, Lucia's save: the camera is active for a moment, and again long before the transition ends.
        let r = shown(40_000, |t| {
            let camera = t < 2200 || t >= 21_000;
            (if t < 600 { 0 } else { LUCIA_IS }, false, t < 5000, within(t, &[(5000, 11_300), (18_200, 20_600)]), camera)
        });
        assert_eq!(r, [(true, 600, 22_800)]);
        // Over a long distance: the switch ends 8.3 s before the player's camera is active.
        let far = |t: u64| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, within(t, &[(1100, 12_100)]), within(t, &[(0, 2200), (20_400, 90_000)]));
        assert_eq!(shown(60_000, far), [(true, 0, 1900), (false, 5000, 22_200)]);
        // Close by: at once.
        assert_eq!(shown(60_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, true)), [(true, 0, 1900), (false, 5000, 6900)]);
        // Another save, the same one played: from when it is loaded.
        let save = |t: u64, whom| (whom, false, within(t, &[(10_000, 22_600)]), within(t, &[(22_600, 23_900), (30_800, 33_200)]), !within(t, &[(20_500, 40_100)]));
        assert_eq!(shown(60_000, |t| save(t, JASON_IS)), [(false, 0, 1900), (false, 22_600, 41_900)]);
        // The other one: never first the one from before.
        assert_eq!(shown(60_000, |t| save(t, if t < 15_000 { JASON_IS } else { LUCIA_IS })), [(false, 0, 1900), (true, 15_000, 41_900)]);
        // Death and respawn: two dark screens and a scene before the player's camera is active.
        let r = shown(60_000, |t| (JASON_IS, within(t, &[(10_000, 17_600)]), false, within(t, &[(16_000, 22_100), (29_000, 30_400)]), !within(t, &[(10_100, 17_500), (18_900, 39_100)])));
        assert_eq!(r, [(false, 0, 1900), (false, 17_600, 40_900)]);
        // A scene right after it, with a camera of its own: not for as long as that lasts.
        let r = shown(120_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, t < 5500));
        assert_eq!(r, [(true, 0, 1900), (false, 5000, 6900)], "once the camera was his, it is over");
        let r = shown(120_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, t < 5000));
        assert_eq!(r, [(true, 0, 1900), (false, 5000, 5000 + AWAITED + 1800)]);
        // A dark screen later is something else.
        assert_eq!(shown(60_000, |t| (JASON_IS, false, false, within(t, &[(3000, 9000)]), true)), [(false, 0, 1900)]);
    }

    /// The script stood still as the game loaded: it counts from then on.
    #[test]
    fn a_look_that_came_late_is_no_end_of_it() {
        let mut switch = Switch::NEW;
        let step = |switch: &mut Switch, at, camera| (switch.step(at, LUCIA_IS, false, false, || false, || camera), switch.from);
        assert_eq!(step(&mut switch, 1000, false), (Some("switched to"), 1000));
        assert_eq!(step(&mut switch, 1100, false), (None, 1100));
        assert_eq!(step(&mut switch, 9000, true), (None, 9000));
        assert_eq!(step(&mut switch, 9100, true), (None, 9000));
        // Once the transition is complete, a pause does not bring the colour back.
        assert_eq!(step(&mut switch, 60_000, false), (None, 9000));
        // Not for ever, whatever the game says.
        let mut switch = Switch::NEW;
        let last = (1..5000).map(|n| { switch.step(n * 100, LUCIA_IS, false, false, || true, || false); switch.from }).last();
        assert_eq!(last, Some(300_000));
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
