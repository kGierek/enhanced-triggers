//! State for the light bar that does not depend on driving: a police chase, the flashlight, low health and others. The
//! script queries it from the title ten times per second, and only what is enabled in the menu. Death and the onset of
//! adrenaline are also passed on to the haptic feedback.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::light::{Effect, Flash};
use crate::settings;
use crate::vh::Api;

const WANTED: u64 = 0xF674_0262_543A_CD06;
/// (ped, slot, inactive too) -> int: evasion state of the player. 0: the stars are dim (a crime is reported, no police
/// present yet); 1: the police see the player; 3: the police search (the stars blink); 2: transition between 1 and 3,
/// in either direction.
const EVASION: u64 = 0x336F_F3B1_61B9_577A;
/// _GET_WANTED_INCIDENT_FOR_PED (ped, slot, inactive too) -> int: the police case, -1 none. A crime that is only
/// reported already has a case, while the player's wanted level and score are still 0 and the game shows its stars dim.
const INCIDENT: u64 = 0xC608_3B9E_AAA4_6238;
/// _GET_WANTED_LAW_INCIDENT_POSITION (case, bool) -> vector: centre of the case's area; and GET_ENTITY_COORDS (entity,
/// bool) -> vector. Outside of that area the game shows no stars while nobody pursues the player, although the case
/// continues. The map shows two circles with the same centre: _GET_WANTED_INCIDENT_SEARCH_RADIUS (case) -> float (m;
/// measured: 150) and _GET_WANTED_INCIDENT_RADIUS (measured: 30).
const CASE_PLACE: u64 = 0x0AD1_7D3F_EACC_4526;
const CIRCLES: [u64; 2] = [0xCB05_E36A_4C6A_877F, 0xA738_5770_3784_1648];
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const FLASHLIGHT: u64 = 0x338B_A50A_44ED_0EE7;
const HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const MAX_HEALTH: u64 = 0x92E8_F3C3_EA28_A89F;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Police {
    #[default]
    None,
    /// Wanted, but no police present yet.
    Reported,
    /// The chase has just begun, for the duration of [`BEGINS`]. Set only by [`now`].
    Begins,
    /// The police see the player.
    See,
    /// Wanted, but out of sight of the police.
    Search,
}

const SWIMS: u64 = 0xED6A_4B3D_621C_D89C;
const SWIMS_UNDER: u64 = 0xAC66_D0CB_3FDB_7965;
/// Submersion level of the player in the water (0 to 1): for the log only.
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;
/// Whether the player is under water.
static UNDER: AtomicBool = AtomicBool::new(false);
/// Depth of the player below the place of the submersion (dm); [`UNKNOWN`]: not under water, or not known.
static DEPTH: AtomicU32 = AtomicU32::new(UNKNOWN);
/// The player's distance from the middle of the area that the police search, in percent of its radius; [`UNKNOWN`]: not known.
static APART: AtomicU32 = AtomicU32::new(UNKNOWN);
const UNKNOWN: u32 = u32::MAX;

/// A dive: the height at which the player went under, the lowest one so far (m), and the time at which it began (ms).
struct Dive {
    from: f32,
    lowest: f32,
    at: u64,
}

/// The value of [`DEPTH`] or [`APART`], if it is known.
fn given(of: &AtomicU32) -> Option<u32> {
    Some(of.load(Relaxed)).filter(|v| *v != UNKNOWN)
}

/// What the light bar can show now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub police: Police,
    /// While the police search: the player's distance from the middle of the area, in percent of its radius, if known.
    pub apart: Option<u8>,
    /// The player is getting into a car that the police know, for the duration of the warning (known.rs).
    pub known: bool,
    pub torch: bool,
    pub weak: bool,
    /// The heart while the health is low: the time since its last beat, and the interval to the next one (ms).
    pub beat: Option<(u64, u64)>,
    /// The time since the health last decreased (ms).
    pub hurt: Option<u64>,
    /// The health has just returned to half.
    pub healed: bool,
    /// An event that has just occurred and that the game itself also marks: its number, its kind, and whether it is
    /// shown three times.
    pub flash: Option<(u8, crate::light::Flash, bool)>,
    /// The time by which these events are timed (ms): slower in slow motion ([`crate::pace::event_ms`]). None: real time.
    pub event_ms: Option<u64>,
    /// The player has just switched character: whether to Lucia (otherwise to Jason), and how far the colour has faded,
    /// in tenths.
    pub who: Option<(bool, u8)>,
    /// Focus is active; and how much of it is left (percent), if known.
    pub focus: Option<Option<u8>>,
    /// The player is dead, until the respawn; and the position in the heartbeats on death (ms), synchronized with the
    /// actuators. None: counted from the moment at which the light bar begins to show them.
    pub dead: bool,
    pub dying: Option<u64>,
    /// A flashbang has just exploded near the player: how far its light has faded, in tenths.
    pub dazed: Option<u8>,
    /// A stun gun has the player: the number of the stun, the time since it began (ms), and the progress of the fade-out after
    /// its end, in tenths.
    pub shock: Option<(u8, u64, u8)>,
    /// The driver of an oncoming vehicle flashes the headlights: the number of the flash, the time since it began (ms), and its
    /// brightness (percent).
    pub beams: Option<(u8, u64, u8)>,
    /// The lamp of the metal detector while it is aimed.
    pub lamp: Option<crate::detector::Lamp>,
    /// An adrenaline shot is active; and the time since the first beat of its heartbeat (ms), synchronized with the
    /// actuators. None: no heartbeat, the colour is steady.
    pub adrenaline: bool,
    pub adrenaline_ms: Option<u64>,
    /// The player is smoking a joint, or has just finished one: how far the colour has faded, in tenths.
    pub joint: Option<u8>,
    /// The player is taking cocaine.
    pub cocaine: bool,
    /// A flash of lightning just now: its number, and whether it is a strong one.
    pub bolt: Option<(u8, bool)>,
    /// There is lightning in the sky, whether the player can see it or not: the default colour goes dark.
    pub storm: bool,
    /// The player is under water; and the depth below the place of the submersion (dm).
    pub under: bool,
    pub depth: Option<u16>,
    /// The player's air runs out: the time since the last flash (ms), and whether none is left (breath.rs).
    pub air: Option<(u64, bool)>,
    /// The time since the engine of the player's car has drowned (ms), while the player is in it (sinks.rs).
    pub sinks: Option<u64>,
    /// The rag of the molotov cocktail in the player's hand burns: the number of the flame, the time since it was lit (ms), and
    /// the progress of the fade-out after its end, in tenths ([`crate::haptics::rag::flame`]).
    pub flame: Option<(u8, u64, u8)>,
    /// How long ago the two characters took each other's hand (ms), and the progress of the fade-out after they have let go, in
    /// tenths ([`crate::hands::hearts`]).
    pub hands: Option<(u64, u8)>,
    /// The wanted stars (0 to 6), and whether the police search for the player.
    pub stars: u8,
    pub lost: bool,
    /// Brightness of the stars as the controller encodes it (see `light::LEVEL`): 0 full, 2 lowest. While a crime is
    /// only reported, see [`REPORTED`].
    pub dim: u8,
}

/// The state of the police from the wanted level and the evasion state. `was`: the previous state; `evasion` None: that
/// native is not available.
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

/// The police cases against the player, by number (-1: none).
struct Cases {
    /// The case for which the player is or was pursued: what remains of it is not a new report.
    chased: i32,
    /// The case that has already been reported as new.
    told: i32,
    /// Within the outer circle, and the inner one.
    within: [bool; 2],
}

impl Cases {
    const NONE: Cases = Cases { chased: -1, told: -1, within: [false; 2] };

    /// `apart`: the player's distance from the centre of the case's area, and the radii of its outer and
    /// inner circles (m), where the game provides them. Returns whether the player is only reported, and
    /// inside the area; and whether that is new.
    fn step(&mut self, wanted: i32, case: i32, apart: Option<(f32, [f32; 2])>) -> (bool, bool) {
        if case < 0 {
            *self = Cases::NONE;
            return (false, false);
        }
        // Unknown position: in neither circle, as the stars might otherwise stay lit permanently. At the edges there is
        // a hysteresis of 5 m and 2 m.
        self.within = apart.map_or([false; 2], |(apart, reach)| [0, 1].map(|i| reach[i] > 0.0 && apart <= reach[i] + if self.within[i] { [5.0, 2.0][i] } else { 0.0 }));
        if wanted > 0 {
            self.chased = case;
            return (false, false);
        }
        let there = case != self.chased && self.within != [false; 2];
        let news = there && self.told != case;
        if news {
            self.told = case;
        }
        (there, news)
    }
}

/// Whether a chase begins: the player has just become wanted, or the police have just arrived. Being seen again after
/// the police had lost the player does not count.
fn begins(was: Police, now: Police) -> bool {
    was == Police::None && now != Police::None || was == Police::Reported && now == Police::See
}

/// (ped) -> float: rate at which the stamina decreases. 1.0, and 0.5 while an adrenaline shot is active (measured
/// duration of its effect: 56 s).
const DEPLETION: u64 = 0xA65F_76A4_7DA0_922A;
static ADRENALINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether an adrenaline shot, cocaine or a joint is in effect, whatever the light bar shows. Read while something depends on
/// it.
pub(crate) fn adrenaline() -> bool {
    ADRENALINE.load(Relaxed)
}
#[cfg(test)]
pub(crate) fn as_if_adrenaline(works: bool) {
    ADRENALINE.store(works, Relaxed);
}

/// Time at which the adrenaline heartbeat was started (ms; 0: not started, or cancelled).
static ADRENALINE_AT: AtomicU64 = AtomicU64::new(0);

pub(crate) const IS_DEAD: u64 = 0x18AF_B445_82A4_E077;
static DEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Time of the player's death (ms).
static DIED_AT: AtomicU64 = AtomicU64::new(0);

/// Lightning in the clouds, in build 1.0.2.1: up to eight contiguous groups of up to ten flashes. A group: its
/// position, the seconds until it begins at +0x10 (below 0 from then on), the number of flashes still to come at +0x14.
/// Then its flashes, 0x20 bytes each, shown one after another starting with the last: the position, the progress of the
/// flash at +0x18 (0 to 1 within about 0.1 s), and the brightness at +0x1C. The rule of [`flash`] detects 95% of the
/// visible flashes (measured: 76 of 80).
const CLOUDS: usize = 0x9AA_BD00;
const GROUPS: usize = 8;
const GROUP: usize = 0x160 / 4;
type Clouds = [u32; GROUPS * GROUP];
/// Visibility thresholds of a flash: brightness divided by the square of the distance in kilometres, for any flash and
/// for a strong one; and angular offset from the direction of the camera (radians). Measured: with a threshold of 60,
/// almost all visible flashes are detected, but a third of the detected ones are not visible; with 100, a quarter.
const SEEN_FROM: f32 = 100.0;
const BRIGHT_FROM: f32 = 200.0;
const BESIDE: f32 = 0.9;
/// Minimum interval between two flashes of the light bar (ms).
const BETWEEN: u64 = 500;
const CAMERA: u64 = 0x13D4_BE90_ACAD_1FDA;
/// Rotation of the camera (radians); heading 0 is north.
const CAMERA_TURNED: u64 = 0x7A22_D935_9FD9_7A42;
/// Vertical field of view.
const CAMERA_FOV: u64 = 0xE1AF_7095_FB50_8868;
/// The last lightning: its time (ms), its number, and whether it is a strong one. It is shown immediately, as a delay
/// does not improve the match with the visible flash.
static BOLT: Mutex<(u64, u8, bool)> = Mutex::new((0, 0, false));

/// The lightning that the light bar still shows at `at`.
fn fading(bolt: (u64, u8, bool), at: u64) -> Option<(u8, bool)> {
    (bolt.0 != 0 && at.saturating_sub(bolt.0) < crate::light::BOLT.as_millis() as u64).then_some((bolt.1, bolt.2))
}

/// A storm is over this long after the last flash (ms). Within a storm, two flashes are at most a few seconds apart
/// (measured). `FLASHED_AT`: the time of the last flash anywhere in the sky (ms).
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

/// Brightness of that flash as seen from the camera; 0 if it is outside the camera's direction.
fn flash(clouds: &Clouds, group: usize, n: u8, camera: [f32; 2], heading: f32) -> f32 {
    let one = &clouds[group * GROUP + usize::from(n) * 8..][..8];
    let [x, y] = [f32::from_bits(one[0]) - camera[0], f32::from_bits(one[1]) - camera[1]];
    let far = x.hypot(y).max(100.0);
    let ahead = (y * heading.cos() - x * heading.sin()) / far;
    let bright = f32::from_bits(one[7]) / (far / 1000.0).powi(2);
    if ahead >= BESIDE.cos() && bright.is_finite() { bright } else { 0.0 }
}

/// Whether the sky is in the picture. `up`: how far the camera points above the horizon (radians); `fov`: in radians or
/// degrees, as the title provides it.
fn sky(up: f32, fov: f32) -> bool {
    let fov = if fov > 4.0 { fov.to_radians() } else { fov };
    let half = if (0.1..2.5).contains(&fov) { fov / 2.0 } else { 0.4 };
    up + half > 0.05
}

/// Called by the script every frame: a flash lasts only a few frames.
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

/// Whether the player's camera is active, on foot and in a vehicle. After a transition it becomes active up to 9 s
/// after the last of [`TAKEN`] (measured: 8.3 s after a switch over a long distance, 6.9 s after loading a save, 8.8 s
/// after a death).
const CAMERAS: [u64; 2] = [0xB7CB_1BED_799F_158E, 0x7989_721D_EFD1_FBB7];
/// Maximum time to wait for the player's camera (ms). A scene may have a camera of its own for longer than that.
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
    /// The last known character: Lucia, or Jason.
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

    /// One check at the time `at` (ms); `now`: the character played. Returns the reason if the colour of a character
    /// begins: a switch to that character, a loaded save (not earlier, as until then it may still be the previous
    /// character), or a respawn after death. The duration of the colour counts from the end of the transition: no
    /// longer `taken`, and the player's `camera` active. Both are queried only until then.
    fn step(&mut self, at: u64, now: u32, died: bool, loads: bool, taken: impl Fn() -> bool, camera: impl Fn() -> bool) -> Option<&'static str> {
        let loaded = std::mem::replace(&mut self.loads, loads) && !loads;
        let back = std::mem::replace(&mut self.died, died) && !died;
        let (played, news) = switched(if loaded || back { None } else { self.played }, now);
        self.played = played;
        if news {
            (self.began, self.from, self.told, self.there) = (at, at, at, false);
        } else if !self.there {
            // While the game loads, the script is interrupted at times.
            if at.saturating_sub(self.last) > 500 || taken() {
                self.told = at;
            }
            self.there = at.saturating_sub(self.began) >= 300_000 || self.told != at && (at.saturating_sub(self.told) >= AWAITED || camera());
            if !self.there {
                self.from = at;
            }
        }
        self.last = at;
        news.then_some(if back { "back after the death" } else if loaded { "a save is loaded" } else { "switched to" })
    }
}

/// ("jason" or "lucia") -> the character's Criminal Profile: the score (f32, -100 to 10; a violent
/// action lowers it, a professional one raises it), its level (i32: 7 Professional, 5 Hardened,
/// 4 Violent, 2 Psycho) and its state (i32: 3 is Irredeemable). From Kerosene's research/temperament.
const PROFILE: [u64; 3] = [0xDBC5_FD94_E329_B1B7, 0x6FD0_83FF_CF8D_1155, 0x8E7E_5529_D775_CC9F];
const PROFILE_OF: [u32; 2] = [0x257E_5BAC, 0x2FE5_AF54];
/// -> the relationship of Jason and Lucia (f32, 0 to 100), and the thresholds between its four levels (Kerosene's
/// relationship.cpp): Running on Empty, Not So Hot, Crazy in Love, Hot Together.
const LOVE: u64 = 0x90E7_41FD_01D3_9097;
const LOVE_LEVELS: [f32; 3] = [21.0, 61.0, 86.0];

/// The Criminal Profile for a level (the second value of [`PROFILE`]; 0 if the third one is 3).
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

/// How a value has changed: whether it has increased, and whether its level has changed. None: no change, or no
/// previous value.
fn moved(was: Option<Kept>, now: Kept) -> Option<(bool, bool)> {
    let was = was?;
    if now.1 != was.1 {
        return Some((now.1 > was.1, true));
    }
    ((now.0 - was.0).abs() >= 0.01).then_some((now.0 > was.0, false))
}

/// (ped) -> the state of the ped's interaction with an item (u32); and the states of a joint in the order in which they
/// occur, except `smoke_joint_discard` (0x79EEBF15), in which the joint is thrown away.
pub(crate) const ITEM_STATE: u64 = 0x390A_1492_955C_235D;
const JOINT: [u32; 5] = [0x6130_5CC2, 0x0EE3_098C, 0x1AF2_1F22, 0xB7FA_B75E, 0x88C6_7AC9];
/// The state in which cocaine is taken. The effect starts about 3 s after the beginning of this state (measured).
pub(crate) const COCAINE: u32 = 0x14E9_486F;
static TAKES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The state in which the player inhales, and `smoke_joint_discard`.
const DRAG: u32 = 0x1AF2_1F22;
const DISCARD: u32 = 0x79EE_BF15;
/// Duration of the focus effect of a joint (ms of game time). An assumption, as the title does not report the effect;
/// the stamina effect of cocaine lasts 30.3 s (measured).
const FOCUS: u32 = 30_000;

/// The focus effect of a joint. It starts when the joint is thrown away after it has been smoked, and not if it is
/// thrown away unused.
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

/// How far the colour of a joint has faded `ms` after it was last smoked, in tenths. It lasts 1.5 s and fades during
/// the last second. None: over.
pub(crate) fn joint_over(ms: u64) -> Option<u8> {
    (ms < 1500).then(|| (ms.saturating_sub(500) / 100) as u8)
}

/// How long a healing is shown (ms), and when it took place.
const HEALED: u64 = 1500;
static HEALED_AT: AtomicU64 = AtomicU64::new(0);
/// The health has been below 40% since it was last at half. Smaller losses do not lead to a healing signal.
static HURT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Returns the new `hurt`, and whether the health has just returned to half. By itself, health regenerates only up to
/// half.
fn healed(health: i32, max: i32, hurt: bool) -> (bool, bool) {
    let (health, max) = (i64::from(health), i64::from(max));
    if health <= 0 || max <= 0 {
        // The player is dead: a later increase is not a healing.
        (false, false)
    } else if health * 2 >= max {
        (false, hurt)
    } else {
        (hurt || health * 100 < max * 40, false)
    }
}

/// Whether the health is below `limit` percent; once it is, until 5 percentage points above that. Death does not count.
fn weak(health: i32, max: i32, limit: i32, was: bool) -> bool {
    health > 0 && max > 0 && i64::from(health) * 100 < i64::from(max) * i64::from(limit + if was { 5 } else { 0 })
}

/// The health since the last damage: its last value, and the lowest one.
struct Recovers {
    last: i32,
    least: i32,
}

impl Recovers {
    const NEW: Self = Self { last: 0, least: 0 };
    /// Increase from which on the player recovers (percent of the maximum).
    const RISES: i64 = 3;

    /// Processes one reading. Returns whether the health has increased since the last damage.
    fn step(&mut self, health: i32, max: i32) -> bool {
        if health < self.last || self.last <= 0 {
            self.least = health;
        }
        self.last = health;
        max > 0 && (i64::from(health) - i64::from(self.least)) * 100 >= i64::from(max) * Self::RISES
    }
}

/// When the health last decreased (ms).
static HURT_AT: AtomicU64 = AtomicU64::new(0);

/// The health as a share of the threshold, while it is low (`f32` bits; NaN: it is not).
static LEFT: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// How long the beginning of a chase is shown (ms): eight quick changes. After a report nothing more is shown until the
/// police arrive, which counts as a beginning as well.
const BEGINS: u64 = 8 * crate::light::QUICK;
/// When a chase last began (ms).
static BEGAN_AT: AtomicU64 = AtomicU64::new(0);

/// While the player is only reported, the brightness of the stars in the area's outer circle, and in the inner one,
/// where they are brighter. The controller also has a medium level (1), which cannot be distinguished from the lowest
/// one.
const REPORTED: [u8; 2] = [2, 0];

/// The last reading as bits: 1 and 2 the police (1 see, 2 search, 3 only reported), 4 the flashlight, 8 low health, 16
/// to 64 the number of stars, 128 inside the inner circle; and its time (ms).
static SEEN: AtomicU8 = AtomicU8::new(0);
static READ_AT: AtomicU64 = AtomicU64::new(0);

fn unpack(bits: u8) -> Seen {
    let police = match bits & 3 { 1 => Police::See, 2 => Police::Search, 3 => Police::Reported, _ => Police::None };
    Seen { police, torch: bits & 4 != 0, weak: bits & 8 != 0, dead: DEAD.load(Relaxed), adrenaline: ADRENALINE.load(Relaxed), cocaine: TAKES.load(Relaxed), under: UNDER.load(Relaxed), stars: bits >> 4 & 7, lost: police == Police::Search, dim: if police == Police::Reported { REPORTED[usize::from(bits >> 7)] } else { 0 }, ..Seen::default() }
}

fn ticks() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// The state as last read, limited to what is enabled in the menu. If the last reading is more than a second old, it is
/// empty except for the storm: the script does not run in the pause menu or on a loading screen.
pub(crate) fn now() -> Seen {
    let hands = if settings::hands_light() { crate::hands::hearts() } else { None };
    let lamp = settings::detector_light().and_then(crate::detector::lamp);
    let flame = if settings::molotov_light() { crate::haptics::rag::flame() } else { None };
    let focus = if settings::focus_light() { crate::focus::left() } else { None };
    let shock = if settings::stun_light() { crate::hurt::shock() } else { None };
    let beams = if settings::flashed_light() { crate::beams::now() } else { None };
    let sinks = if settings::sinking_light() { crate::sinks::since(ticks()) } else { None };
    Seen { hands, lamp, flame, focus, shock, beams, sinks, event_ms: Some(crate::pace::event_ms()), ..with_siren(asked(), settings::siren_light(), crate::ride::siren()) }
}

/// Adds the siren of the player's own vehicle, in the same two colours. `how`: 0 off, 1 only the quick changes at its
/// start, 2 for as long as it is on. A police chase takes priority, so that it remains distinguishable.
fn with_siren(seen: Seen, how: u8, on_for: Option<u64>) -> Seen {
    let own = match (how, on_for) {
        (1, Some(ms)) if ms < BEGINS => Police::Begins,
        (2, Some(_)) => Police::See,
        _ => Police::None,
    };
    Seen { police: if seen.police == Police::None { own } else { seen.police }, ..seen }
}

/// Position in the heartbeats on death (ms), `since` ms after the death, if the actuators play them `late` ms after it.
/// None: not yet begun.
fn dying(since: u64, late: u64) -> Option<u64> {
    since.checked_sub(late)
}

/// Time since the first beat of the adrenaline heartbeat that was started at `started`, with `latency` to that beat
/// (None: no heartbeat at `now`); and whether the colour is shown: from the first beat on, or always without a
/// heartbeat. All in ms.
fn adrenaline_phase(now: u64, started: u64, latency: u64) -> (Option<u64>, bool) {
    let phase = if started == 0 { Some(u64::MAX) } else { now.saturating_sub(started).checked_sub(latency) };
    (phase.filter(|ms| *ms < crate::light::ADRENALINE_END), phase.is_some())
}

fn asked() -> Seen {
    // The storm must not end while the script does not run: otherwise the bar would light up in the pause menu.
    let storm = settings::storm_dark() && ticks().saturating_sub(FLASHED_AT.load(Relaxed)) < OVER;
    if ticks().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        return Seen { storm, ..Seen::default() };
    }
    let seen = unpack(SEEN.load(Relaxed));
    if crate::paused() {
        // The actuators cancel the heartbeat as well.
        ADRENALINE_AT.store(0, Relaxed);
    }
    let (adrenaline_ms, coloured) = adrenaline_phase(ticks(), ADRENALINE_AT.load(Relaxed), crate::haptics::heart::adrenaline_latency());
    let dying = if seen.dead { dying(ticks().saturating_sub(DIED_AT.load(Relaxed)), crate::haptics::heart::late()) } else { None };
    Seen {
        police: match seen.police {
            _ if !settings::police_light() => Police::None,
            Police::None => Police::None,
            _ if ticks().saturating_sub(BEGAN_AT.load(Relaxed)) < BEGINS => Police::Begins,
            Police::Reported => Police::None,
            police => police,
        },
        apart: given(&APART).map(|percent| percent.min(100) as u8),
        known: settings::known_car_light() && crate::known::warns(ticks()),
        torch: seen.torch && settings::torch_light(),
        weak: seen.weak && settings::weak_light().is_some(),
        beat: crate::frail::beat(),
        hurt: Some(ticks().saturating_sub(HURT_AT.load(Relaxed))),
        healed: settings::healed_light() && ticks().saturating_sub(HEALED_AT.load(Relaxed)) < HEALED,
        flash: crate::hits::now(),
        who: crate::light::who_over(ticks().saturating_sub(SWITCHED_AT.load(Relaxed))).map(|over| (LUCIA.load(Relaxed), over)).filter(|w| settings::who_light(w.0)),
        focus: None,
        dead: seen.dead && settings::death_light() && dying.is_some(),
        dying,
        dazed: if settings::flashbang_light() { crate::dazed::white(ticks()) } else { None },
        lamp: None,
        adrenaline: seen.adrenaline && settings::adrenaline_light() && coloured,
        adrenaline_ms,
        cocaine: seen.cocaine && settings::cocaine_light(),
        joint: if settings::joint_light() { joint_over(match SMOKED_AT.load(Relaxed) { 0 => u64::MAX, t => ticks().saturating_sub(t) }) } else { None },
        // The sky is not visible from under water.
        bolt: if settings::bolt_light() && !seen.under { fading(*BOLT.lock().unwrap_or_else(|e| e.into_inner()), ticks()) } else { None },
        storm,
        under: seen.under && settings::wet_light(),
        depth: given(&DEPTH).filter(|_| seen.under).map(|dm| dm.min(60_000) as u16),
        air: if settings::air_light() { crate::breath::low(ticks()) } else { None },
        sinks: None,
        hands: None,
        flame: None,
        stars: if settings::stars() { seen.stars } else { 0 },
        lost: seen.lost,
        dim: seen.dim,
        event_ms: None,
        shock: None,
        beams: None,
    }
}

/// Diagnostic output: the engine speed of boats and aircraft every 5 s, while the light bar shows something for such a
/// vehicle. The values that the title provides for planes are not documented.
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

/// Whether a save is being loaded: peds must not be queried then.
pub(crate) fn loading(api: &Api) -> bool {
    api.has(LOADS) && api.ask(LOADS, &[0])[0] & 0xFF != 0
}

/// Whether the game is loading or the player is in transition.
pub(crate) fn taken(api: &Api) -> bool {
    TAKEN.iter().any(|&id| api.has(id) && api.ask(id, &[0])[0] & 0xFF != 0)
}

/// Whether the player is swimming underwater.
pub(crate) fn under(api: &Api, [a, b]: [u64; 2]) -> bool {
    api.has(SWIMS_UNDER) && api.ask(SWIMS_UNDER, &[a, b])[0] & 0xFF == 1
}

/// Called by the script, every frame.
pub(crate) fn poll(api: &Api) {
    /// Number of lines logged.
    static SAID: Mutex<u32> = Mutex::new(0);
    let (chase, torch) = (settings::police_light() || settings::stars(), settings::torch_light());
    // Low health: on the light bar, or in the grips while aiming (frail.rs).
    let limit = (settings::weak_light().is_some() || crate::haptics::plays() && crate::haptics::is_new() && settings::haptics_heart() > 0.0).then(settings::weak_share);
    let at = ticks();
    tell_engine(at);
    // The heartbeats in the actuators do not depend on the light bar options.
    let (heals, shot, death) = (settings::healed_light(), settings::adrenaline_light() || crate::haptics::heart::adrenaline_enabled() || settings::adrenaline_triggers() || crate::haptics::frail::wanted(), settings::death_light() || crate::haptics::heart::is_felt());
    let wet = settings::wet_light() || settings::air_light();
    let (joint, cocaine) = (settings::joint_light(), settings::cocaine_light());
    let who = settings::who_light(false) || settings::who_light(true);
    let [hits, profile, love] = [Effect::Hits, Effect::Profile, Effect::Love].map(|e| Flash::ALL.into_iter().any(|f| f.effect() == e && settings::flash_light(f)));
    let car = settings::known_car_light();
    let any = chase || torch || heals || shot || death || wet || who || profile || love || hits || joint || cocaine || car || limit.is_some();
    // The beats of the heart need every frame; the health is read with all the rest.
    let left = Some(f32::from_bits(LEFT.load(Relaxed))).filter(|left| left.is_finite() && limit.is_some() && at.saturating_sub(READ_AT.load(Relaxed)) < 1000);
    let player = if left.is_some() && api.has(PLAYER_PED_ID) { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
    crate::frail::poll(api, player, at, left, adrenaline());
    if settings::bolt_light() || settings::storm_dark() {
        storm(api, at);
        if at.saturating_sub(READ_AT.load(Relaxed)) >= 100 && !any {
            READ_AT.store(at, Relaxed);
        }
    }
    if !any || at.saturating_sub(READ_AT.load(Relaxed)) < 100 || !api.has(PLAYER_PED_ID) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let ask = |id: u64, cells: &[u64]| api.has(id).then(|| api.ask(id, cells)[0] as i32);
    // While the game loads, the player's ped appears and disappears: held and consumed items are not queried.
    let loads = loading(api);
    let was = SEEN.load(Relaxed);
    let old = unpack(was);
    let mut bits = 0;
    if chase && !loads {
        let wanted = ask(WANTED, &[a, b]).unwrap_or(0);
        let evasion = if wanted > 0 { ask(EVASION, &[a, b, 0, 0]) } else { None };
        static CASES: Mutex<Cases> = Mutex::new(Cases::NONE);
        let case = ask(INCIDENT, &[a, b, 0, 0]).unwrap_or(-1);
        let apart = (case >= 0 && [CASE_PLACE, CIRCLES[0], CIRCLES[1], COORDS].iter().all(|&id| api.has(id))).then(|| {
            // x and y are in the first cell.
            let [me, middle] = [api.ask(COORDS, &[a, b, 1]), api.ask(CASE_PLACE, &[case as u64, 0])].map(|v| [v[0] as u32, (v[0] >> 32) as u32].map(f32::from_bits));
            ((me[0] - middle[0]).hypot(me[1] - middle[1]), CIRCLES.map(|id| f32::from_bits(api.ask(id, &[case as u64])[0] as u32)))
        });
        // The stars of the case as the title stores them: a case without stars shows none; for a case that is not
        // found, one star is shown.
        let known = (wanted <= 0 && case >= 0).then(|| crate::case::stars(case));
        static TOLD: Mutex<(u32, Option<(i32, Option<i32>)>)> = Mutex::new((0, None));
        let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(is) = known.map(|stars| (case, stars)).filter(|is| told.1 != Some(*is) && told.0 < 100) {
            *told = (told.0 + 1, Some(is));
            tracing::info!("light bar: police case {case} while the player is not wanted, its stars: {}", is.1.map_or("not found".into(), |n| n.to_string()));
        }
        drop(told);
        let mut cases = CASES.lock().unwrap_or_else(|e| e.into_inner());
        let (reported, news) = if known == Some(Some(0)) { (false, false) } else { cases.step(wanted, case, apart) };
        bits |= if cases.within[1] { 0x80 } else { 0 };
        drop(cases);
        let (wanted, now) = if reported { (known.flatten().unwrap_or(1), Police::Reported) } else { (wanted, police(wanted, evasion, old.police)) };
        let share = apart.filter(|(_, [outer, _])| now == Police::Search && *outer > 0.0).map(|(apart, [outer, _])| 100.0 * apart / outer);
        APART.store(share.filter(|v| v.is_finite()).map_or(UNKNOWN, |v| v.min(1000.0) as u32), Relaxed);
        if if reported { news } else { begins(old.police, now) } {
            BEGAN_AT.store(at, Relaxed);
        }
        bits |= match now { Police::None | Police::Begins => 0, Police::See => 1, Police::Search => 2, Police::Reported => 3 };
        bits |= if (1..=6).contains(&wanted) { (wanted as u8) << 4 } else { 0 };
    }
    if torch && ask(FLASHLIGHT, &[a, b]).is_some_and(|v| v & 0xFF == 1) {
        bits |= 4;
    }
    // A different character than before, after a switch or a loaded save: that is not healing. The ped's number is the
    // same for both characters, so the character is compared instead; and the game may report the new character one
    // check earlier or later than the new health.
    static WHOSE: AtomicU32 = AtomicU32::new(0);
    static CAME_AT: AtomicU64 = AtomicU64::new(0);
    let whom = if api.has(WHO) { api.ask(WHO, &[0])[0] as u32 } else { 0 };
    let same = whom == 0 || WHOSE.swap(whom, Relaxed) == whom;
    if !same || loads {
        CAME_AT.store(at, Relaxed);
    }
    let settled = at.saturating_sub(CAME_AT.load(Relaxed)) >= 1000;
    if (heals || limit.is_some())
        && let (Some(health), Some(max)) = (ask(HEALTH, &[a, b]), ask(MAX_HEALTH, &[a, b, 0]))
    {
        let low = limit.filter(|&limit| weak(health, max, limit, f32::from_bits(LEFT.load(Relaxed)).is_finite() && same));
        // In a vehicle the bar shows its state again as soon as the player recovers, until the next damage.
        static RECOVERS: Mutex<Recovers> = Mutex::new(Recovers::NEW);
        let mut recovers = RECOVERS.lock().unwrap_or_else(|e| e.into_inner());
        if !settled {
            *recovers = Recovers::NEW;
        }
        if health < recovers.last {
            HURT_AT.store(at, Relaxed);
        }
        let safe = recovers.step(health, max) && crate::title::driving();
        drop(recovers);
        bits |= if low.is_some() && !safe { 8 } else { 0 };
        LEFT.store(low.map_or(f32::NAN, |limit| health as f32 * 100.0 / (max as f32 * limit as f32)).to_bits(), Relaxed);
        let (hurt, done) = if settled { healed(health, max, HURT.load(Relaxed)) } else { (false, false) };
        HURT.store(hurt, Relaxed);
        // Shown one check later, if the character played is still the same.
        static DONE: AtomicBool = AtomicBool::new(false);
        if DONE.swap(done, Relaxed) && settled {
            HEALED_AT.store(at, Relaxed);
            if heals {
                tracing::info!("light bar: healed, {health} of {max}");
            }
        }
    }
    if car {
        crate::known::poll(api, [a, b], at, settled && !loads);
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
            tracing::info!("light bar: the character is {}: {why}", if lucia { "Lucia" } else { "Jason" });
            LUCIA.store(lucia, Relaxed);
        }
        SWITCHED_AT.store(switch.from, Relaxed);
        // Last values of the character's profile, with the character to whom it belongs, and of the relationship
        // between the two characters. They are only compared within the same save and for the same character.
        static KEPT: Mutex<[Option<(bool, Kept)>; 2]> = Mutex::new([None; 2]);
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let settled = !loads && news.is_none();
        // An action that affects the relationship counts even where the value itself does not change.
        let mut closer = if love { crate::love::look(api, at, settled) } else { None };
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
            let deed = if n == 1 { closer.take() } else { None };
            if let Some((up, level)) = moved(was, now).or(deed.filter(|_| was.is_some()).map(|up| (up, false))) {
                let either = [[Flash::ProfileDown, Flash::ProfileUp], [Flash::LoveDown, Flash::LoveUp]][n][usize::from(up)];
                // With separate colours the flash has the colour of the profile, whichever way it moves.
                let own = n == 0 && settings::value(settings::EACH_PROFILE) != 0;
                if let Some(flash) = if own { rank(now.1) } else { Some(either) } {
                    crate::hits::add(flash, level);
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
            tracing::info!("light bar: a joint is smoked");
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
        // The effect is active: the colour of the joint itself does not return after it.
        SMOKED_AT.store(0, Relaxed);
    }
    // The heartbeat starts when the effect does. After loading a save or a character switch the effect may be active
    // already: no heartbeat then.
    static STAMINA: AtomicBool = AtomicBool::new(false);
    let onset = !STAMINA.swap(stamina, Relaxed) && stamina && settled && !died && crate::haptics::heart::adrenaline_enabled();
    if onset || loads || died {
        ADRENALINE_AT.store(if onset { ticks() } else { 0 }, Relaxed);
        crate::haptics::heart::adrenaline(onset);
    }
    if onset {
        tracing::info!("light bar: adrenaline onset, heartbeat after {} ms", crate::haptics::heart::adrenaline_latency());
    }
    crate::haptics::heart::boosted((settled && !died && !loads).then_some([stamina, focus]));
    if works != ADRENALINE.swap(works, Relaxed) {
        tracing::info!("light bar: the boost {}", if works { "works" } else { "is over" });
    }
    let dead = death && died;
    if dead != DEAD.swap(dead, Relaxed) {
        if dead {
            DIED_AT.store(ticks(), Relaxed);
        }
        crate::haptics::heart::dies(dead);
        tracing::info!("light bar: the player is {}{}", if dead { "dead" } else { "back" }, if dead { format!("; the heartbeats are felt {} ms later", crate::haptics::heart::late()) } else { String::new() });
    }
    let yes = |id: u64| ask(id, &[a, b]).is_some_and(|v| v & 0xFF == 1);
    let under = wet && yes(SWIMS_UNDER);
    // While the game loads, the player is briefly deep in the sea: the water counts only after the player has been out
    // of it once.
    static DRY: AtomicBool = AtomicBool::new(false);
    let dry = DRY.load(Relaxed) || wet && !under && !yes(SWIMS);
    DRY.store(dry, Relaxed);
    let under = under && dry;
    // The depth counts from the place where the player went under.
    static DIVE: Mutex<Option<Dive>> = Mutex::new(None);
    let mut dive = DIVE.lock().unwrap_or_else(|e| e.into_inner());
    let height = if under && api.has(COORDS) { f32::from_bits(api.ask(COORDS, &[a, b, 1])[1] as u32) } else { f32::NAN };
    if !under && let Some(over) = dive.take() && crate::haptics::measure::ON {
        tracing::info!("light bar: was under water for {:.1} s, {:.1} m deep at most", (ticks().saturating_sub(over.at)) as f64 / 1000.0, over.from - over.lowest);
    }
    if height.is_finite() {
        let dive = dive.get_or_insert(Dive { from: height, lowest: height, at: ticks() });
        dive.lowest = dive.lowest.min(height);
    }
    crate::breath::poll(api, [a, b], under && !died && !loads, at);
    DEPTH.store(dive.as_ref().map(|dive| 10.0 * (dive.from - height)).filter(|dm| dm.is_finite()).map_or(UNKNOWN, |dm| dm.clamp(0.0, 60_000.0) as u32), Relaxed);
    drop(dive);
    static WET_SAID: AtomicU8 = AtomicU8::new(0);
    if under != UNDER.swap(under, Relaxed) && WET_SAID.load(Relaxed) < 100 {
        WET_SAID.fetch_add(1, Relaxed);
        let level = ask(SUBMERGED, &[a, b]).map_or(f32::NAN, |v| f32::from_bits(v as u32));
        tracing::info!("light bar: {}, {level:.2} of the body in the water", if under { "under water" } else { "not under water" });
    }
    SEEN.store(bits, Relaxed);
    READ_AT.store(at, Relaxed);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if bits != was && *said < 200 {
        *said += 1;
        let now = unpack(bits);
        tracing::info!("light bar: police {:?}, {} stars{}, flashlight {}, low health {}", now.police, now.stars, if now.police != Police::Reported { "" } else if bits & 0x80 != 0 { " (inner circle)" } else { " (outer circle, dim)" }, now.torch, now.weak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state of the simulated game in [`as_the_game_goes`].
    #[derive(Clone, Copy)]
    struct World {
        lucia: bool,
        health: i32,
        dead: bool,
        loads: bool,
        wanted: i32,
        evasion: i32,
        case: i32,
        /// The player's distance from the centre of the case's area.
        apart: f32,
        score: f32,
        level: i32,
        love: f32,
        /// The distance to the other character, and whether the player's hands are free.
        other: f32,
        hands_free: bool,
        /// The ped the player is aiming at (0: none), whether it is dead, and who killed it.
        aim: u64,
        killed: bool,
        by_player: bool,
    }
    static WORLD: Mutex<World> = Mutex::new(World::CALM);
    impl World {
        const CALM: World = World { lucia: false, health: 200, dead: false, loads: false, wanted: 0, evasion: 0, case: -1, apart: 0.0, score: 0.0, level: 5, love: 31.0, other: 50.0, hands_free: true, aim: 0, killed: false, by_player: true };
        fn says(self, id: u64, cells: &[u64]) -> Option<[u64; 2]> {
            let f = |v: f32| u64::from(v.to_bits());
            let one = |v: u64| Some([v, 0]);
            match id {
                // The same number for both characters.
                PLAYER_PED_ID => Some([7, 1]),
                WANTED => one(self.wanted as u32 as u64),
                EVASION => one(self.evasion as u32 as u64),
                INCIDENT => one(self.case as u32 as u64),
                CASE_PLACE => Some([f(100.0) | f(50.0) << 32, 0]),
                COORDS => Some([f(100.0 + self.apart + if cells[0] == 99 { self.other } else { 0.0 }) | f(50.0) << 32, 0]),
                // The other character; on foot; the player's hands.
                0xDA47_D31E_9BE2_9968 => Some([99, 1]),
                0x3855_BEAA_4F89_FCCE => one(match cells[2] { 16 => 1, 19 => self.hands_free.into(), _ => 0 }),
                // The ped aimed at, written to the requested location; it exists, is a person, and was hurt by the
                // player.
                0xF47C_F152_597E_83EE if self.aim != 0 => {
                    // SAFETY: the buffer provided by the caller, on the same thread.
                    unsafe { (cells[1] as *mut [u64; 2]).write([self.aim, 1]) };
                    one(1)
                }
                0xD1F0_E988_2BD4_2914 | 0xD225_B15A_307E_896E => one(1),
                0xEEBC_5379_8491_8413 => one(self.by_player.into()),
                IS_DEAD if cells[0] == self.aim => one(self.killed.into()),
                id if id == CIRCLES[0] => one(f(150.0)),
                id if id == CIRCLES[1] => one(f(30.0)),
                HEALTH => one(self.health as u32 as u64),
                MAX_HEALTH => one(200),
                IS_DEAD => one(self.dead.into()),
                LOADS => one(self.loads.into()),
                WHO => one(if self.lucia { LUCIA_IS } else { JASON_IS }.into()),
                DEPLETION => one(f(1.0)),
                LOVE => one(f(self.love)),
                // The player's camera, always active.
                id if id == CAMERAS[0] => one(1),
                id if id == PROFILE[0] => one(f(if cells[0] as u32 == PROFILE_OF[0] { self.score } else { -20.0 })),
                id if id == PROFILE[1] => one(if cells[0] as u32 == PROFILE_OF[0] { self.level as u32 as u64 } else { 4 }),
                _ => None,
            }
        }
    }

    /// A complete sequence of game states, polled as in the game, and what is to be shown in each of them.
    #[test]
    #[ignore = "takes half a minute"]
    fn as_the_game_goes() {
        use std::time::{Duration, Instant};
        settings::reset();
        let api = crate::vh::fake::game(Box::new(|id, cells| WORLD.lock().unwrap().says(id, cells)));
        // Sets a state and polls it for `ms`, at least once. Returns what is shown then.
        let go = |world: World, ms: u64| {
            *WORLD.lock().unwrap() = world;
            let until = Instant::now() + Duration::from_millis(ms);
            loop {
                std::thread::sleep(Duration::from_millis(110));
                poll(&api);
                if Instant::now() >= until {
                    return now();
                }
            }
        };
        let calm = World::CALM;
        let shown = |s: Seen| (s.police, s.stars, s.dim, s.lost);
        go(calm, 2300);
        assert_eq!(Seen { under: false, ..now() }, Seen::default(), "nothing");
        // A crime is reported: a few quick changes of the bar, then only the stars: full in the inner circle, dim in
        // the outer one, none outside. When the player returns, the stars are shown without the quick changes.
        let seen = World { case: 0, apart: 10.0, ..calm };
        assert_eq!(shown(go(seen, 0)), (Police::Begins, 1, 0, false));
        assert_eq!(shown(go(seen, 1400)), (Police::None, 1, 0, false));
        assert_eq!(shown(go(World { apart: 60.0, ..seen }, 0)), (Police::None, 1, 2, false));
        assert_eq!(shown(go(World { apart: 170.0, ..seen }, 0)), (Police::None, 0, 0, false));
        assert_eq!(shown(go(World { apart: 140.0, ..seen }, 0)), (Police::None, 1, 2, false));
        // The police arrive: quick changes again, then the chase; they lose the player; it is over, and
        // what remains of the case has no effect.
        let chased = World { wanted: 3, evasion: 1, apart: 60.0, ..seen };
        assert_eq!(shown(go(chased, 0)), (Police::Begins, 3, 0, false));
        assert_eq!(shown(go(chased, 1400)), (Police::See, 3, 0, false));
        assert_eq!(shown(go(World { evasion: 3, ..chased }, 0)), (Police::Search, 3, 0, true));
        assert_eq!(shown(go(World { wanted: 0, evasion: 0, ..chased }, 0)), (Police::None, 0, 0, false));
        assert_eq!(shown(go(calm, 0)), (Police::None, 0, 0, false));
        // Injured, then healed to half: the signal is shown once.
        let hurt = World { health: 30, ..calm };
        assert_eq!((go(hurt, 0).weak, go(hurt, 0).healed), (true, false));
        assert_eq!((go(calm, 200).healed, go(calm, 1600).healed), (true, false));
        // Injured, then a switch to the other character, who is healthy: that is not healing, whether the game reports
        // the new character in the same check as the new health, one check earlier or one check later.
        let lucia = World { lucia: true, ..calm };
        for first in [lucia, World { lucia: true, ..hurt }, calm] {
            assert!(go(hurt, 1300).weak);
            go(first, 0);
            let s = go(lucia, 0);
            assert!(!s.weak && s.who.is_some());
            assert!(!now().healed && (0..14).all(|_| !go(lucia, 0).healed), "health {}, Lucia {}", first.health, first.lucia);
        }
        // Healing of Lucia is detected in the same way as for Jason.
        go(World { health: 30, ..lucia }, 0);
        assert!(go(lucia, 200).healed);
        // Loading a save is not healing either, nor is a respawn after death.
        go(World { health: 60, ..lucia }, 1600);
        go(World { health: 60, loads: true, ..lucia }, 0);
        assert!(!go(World { loads: true, ..calm }, 0).healed && !go(calm, 0).healed && !go(calm, 0).healed, "a save is loaded");
        go(World { health: 0, dead: true, ..calm }, 1300);
        assert!(now().dead && !go(calm, 0).healed && !go(calm, 0).healed, "back");
        // The player's actions: a bad one, a good one; a change of profile, three times; the two characters
        // closer, and further apart. Each is shown once.
        let flash = |s: Seen| s.flash.map(|f| (f.1, f.2));
        go(calm, 3200);
        assert_eq!(flash(now()), None);
        let bad = World { score: -4.0, ..calm };
        assert_eq!((flash(go(bad, 0)), flash(go(bad, 800))), (Some((Flash::ProfileDown, false)), None));
        assert_eq!((flash(go(calm, 0)), flash(go(calm, 800))), (Some((Flash::ProfileUp, false)), None));
        let violent = World { level: 4, ..bad };
        assert_eq!((flash(go(violent, 0)), flash(go(violent, 3000)), flash(go(violent, 800))), (Some((Flash::ProfileDown, true)), Some((Flash::ProfileDown, true)), None));
        let hug = World { love: 32.0, ..violent };
        assert_eq!((flash(go(hug, 0)), flash(go(hug, 1000)), flash(go(hug, 500))), (Some((Flash::LoveUp, false)), Some((Flash::LoveUp, false)), None));
        // With separate colours each profile has its own one, as it is reached and for an action; the two for up and down are not used.
        settings::step(settings::EACH_PROFILE, 1);
        assert!(!settings::flash_light(Flash::ProfileUp) && !settings::flash_light(Flash::ProfileDown));
        assert_eq!((flash(go(World { level: 2, ..hug }, 0)), flash(go(World { level: 2, ..hug }, 3800))), (Some((Flash::Psycho, true)), None));
        assert_eq!((flash(go(World { level: 2, score: -9.0, ..hug }, 0)), flash(go(World { level: 2, score: -9.0, ..hug }, 1600))), (Some((Flash::Psycho, false)), None));
        settings::to_default(settings::UP_DOWN);
        // The ped aimed at is killed by the player: red. Killed by another, or not aimed at: nothing.
        let calm = World { level: 2, score: -9.0, ..hug };
        let shoot = |world: World| {
            *WORLD.lock().unwrap() = world;
            for _ in 0..6 {
                std::thread::sleep(Duration::from_millis(20));
                crate::hits::poll(&api);
            }
            flash(now())
        };
        let aims = World { aim: 40, ..calm };
        assert_eq!((shoot(aims), shoot(World { killed: true, ..aims })), (None, Some((Flash::Killed, false))));
        go(calm, 800);
        assert_eq!((shoot(World { aim: 41, ..calm }), shoot(World { aim: 41, killed: true, by_player: false, ..calm })), (None, None));
        // Next to the other character, R2 makes the two hold hands for as long as it is held: the
        // heartbeat plays then. Not at a greater distance, nor with a weapon in hand, nor in a car, nor
        // for long while the game loads.
        let pull = |r2: u8| {
            let mut report = [0u8; 64];
            (report[0], report[6], report[8]) = (1, r2, 8);
            crate::pad::own_report(0x0DF2, &mut report);
            crate::hands::now(false, [0, r2])
        };
        let hands = |world: World, r2: u8, weapon: u32, driving: bool, ms: u64| {
            *WORLD.lock().unwrap() = world;
            for _ in 0..ms / 20 {
                std::thread::sleep(Duration::from_millis(20));
                pull(r2);
                crate::hands::poll(&api, weapon, driving);
            }
            pull(r2).0
        };
        let beside = World { other: 1.5, ..calm };
        let held = World { hands_free: false, ..beside };
        assert_eq!((hands(calm, 0, 0, false, 100), hands(beside, 0, 0, false, 100), hands(beside, 200, 0, false, 200), hands(held, 200, 0, false, 200)), (false, true, true, true));
        assert!((0..60).map(|_| { std::thread::sleep(Duration::from_millis(20)); hands(held, 200, 0, false, 20); pull(200).1 }).any(|beat| beat), "a heart");
        assert!(hands(World { other: 2.8, ..held }, 200, 0, false, 100), "a step aside");
        assert!(!hands(World { other: 4.0, ..held }, 200, 0, false, 100), "too far");
        assert!(hands(beside, 0, 0, false, 100) && !hands(beside, 200, 0, false, 1300), "R2 does something else");
        assert!(hands(beside, 0, 0, false, 100) && !hands(beside, 0, 0x5875_B5DC, false, 100), "a weapon");
        // The hearts of the light bar: shown while the two characters hold hands, and fading out for a moment afterwards.
        assert!(hands(held, 200, 0, false, 200) && now().hands.is_some_and(|(ms, over)| ms < 400 && over == 0));
        assert!(hands(beside, 0, 0, false, 300) && now().hands.is_some_and(|(ms, over)| ms < 900 && (1..8).contains(&over)), "let go");
        assert!(hands(beside, 0, 0, false, 800) && now().hands.is_none(), "faded out");
        settings::step(settings::HANDS_LIGHT, 1);
        assert!(hands(held, 200, 0, false, 200) && now().hands.is_none(), "switched off");
        settings::to_default(settings::HANDS_LIGHT);
        assert!(hands(beside, 0, 0, false, 100) && !hands(beside, 0, 0, true, 100), "a car");
        assert!(hands(beside, 0, 0, false, 100) && hands(World { loads: true, ..beside }, 0, 0, false, 200) && !hands(World { loads: true, ..beside }, 0, 0, false, 600), "it loads");
        pull(0);
        settings::reset();
    }

    /// The flame of a molotov cocktail: shown while its option is on; it ends when the player dies, when a save is loaded, and
    /// with another weapon in the hand.
    #[test]
    fn the_flame_of_a_rag_ends_with_the_bottle_and_with_the_player() {
        use crate::haptics::rag;
        settings::reset();
        let api = crate::vh::fake::game(Box::new(|id, cells| WORLD.lock().unwrap().says(id, cells)));
        // The progress of the fade-out in tenths, after a frame of the script in this state.
        let over = |world: World| {
            *WORLD.lock().unwrap() = world;
            rag::poll(&api);
            now().flame.map(|(_, _, over)| over)
        };
        let calm = World::CALM;
        rag::lit(700);
        assert!(now().flame.is_some_and(|(_, ms, over)| (700..900).contains(&ms) && over == 0) && over(calm) == Some(0));
        settings::set(settings::MOLOTOV_LIGHT, 0);
        assert_eq!(over(calm), None, "its option is off");
        settings::to_default(settings::MOLOTOV_LIGHT);
        settings::set(settings::LIGHT_BAR, 1);
        assert_eq!(over(calm), None, "the light bar is not the mod's");
        settings::to_default(settings::LIGHT_BAR);
        assert_eq!(over(calm), Some(0));
        for ends in [World { dead: true, ..calm }, World { loads: true, ..calm }, calm] {
            rag::lit(700);
            if !ends.dead && !ends.loads {
                crate::title::as_if(false, (0x82AC_E2D4, 0), [None; 2]);
            }
            over(ends);
            std::thread::sleep(std::time::Duration::from_millis(60));
            assert!(over(calm).is_some_and(|over| (2..6).contains(&over)), "it fades out");
            std::thread::sleep(std::time::Duration::from_millis(260));
            assert_eq!(over(calm), None);
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
        settings::reset();
    }

    #[test]
    fn the_players_own_siren() {
        let of = |police, how, on_for| with_siren(Seen { police, ..Seen::default() }, how, on_for).police;
        let none = |how, on_for| of(Police::None, how, on_for);
        assert_eq!([none(2, Some(0)), none(2, Some(60_000)), none(2, None)], [Police::See, Police::See, Police::None]);
        assert_eq!([none(1, Some(0)), none(1, Some(BEGINS)), none(1, None)], [Police::Begins, Police::None, Police::None]);
        assert_eq!(none(0, Some(0)), Police::None);
        assert_eq!((of(Police::Search, 2, Some(0)), of(Police::See, 1, Some(0))), (Police::Search, Police::See));
    }

    #[test]
    fn dim_stars_only_inside_the_search_area() {
        let mut c = Cases::NONE;
        let at = |apart: f32| Some((apart, [150.0, 30.0]));
        assert_eq!(c.step(0, -1, None), (false, false), "nothing");
        assert_eq!([c.step(0, 0, at(20.0)), c.step(0, 0, at(20.0))], [(true, true), (true, false)], "reported, and new only once");
        // Leaving the inner circle, leaving the outer one and returning is not a new report. At the edges the state
        // does not flicker.
        let walk = [20.0, 31.0, 33.0, 31.0, 93.0, 153.0, 156.0, 153.0, 149.0, 29.0].map(|apart| { let on = c.step(0, 0, at(apart)); (on, c.within[1]) });
        assert_eq!(walk.map(|w| w.0.0), [true, true, true, true, true, true, false, false, true, true]);
        assert_eq!(walk.map(|w| w.1), [true, true, false, false, false, false, false, false, false, true]);
        assert!(walk.iter().all(|w| !w.0.1));
        assert_eq!(c.step(2, 0, at(20.0)), (false, false), "the police are present: not reported here");
        assert_eq!(c.step(0, 0, at(20.0)), (false, false), "what a chase left");
        assert_eq!(c.step(0, 1, at(20.0)), (true, true), "another crime");
        assert_eq!([c.step(0, -1, None), c.step(0, 1, at(100.0))], [(false, false), (true, true)], "it has ended, and begins anew");
        assert_eq!((c.step(0, 2, None), c.within), ((false, false), [false; 2]), "not told: nothing, not for good");
        assert_eq!((c.step(0, 3, Some((0.0, [0.0; 2]))), c.within), ((false, false), [false; 2]));
        assert_eq!(c.step(0, 4, Some((f32::NAN, [150.0, 30.0]))), (false, false));
    }

    #[test]
    fn the_stars_are_as_bright_as_the_police_are_near() {
        let of = |bits: u8| { let s = unpack(bits); (s.police, s.stars, s.dim) };
        assert_eq!([0x23, 0xA3, 0x21, 0xA1, 0xE2, 0x80].map(of), [
            (Police::Reported, 2, 2), (Police::Reported, 2, 0), (Police::See, 2, 0), (Police::See, 2, 0), (Police::Search, 6, 0), (Police::None, 0, 0),
        ]);
    }

    #[test]
    fn the_state_of_the_police_during_a_chase() {
        let mut was = Police::None;
        let mut all = Vec::new();
        let mut begun = Vec::new();
        // Reported, searched for, seen, lost, seen again, lost, over; with evasion state 2 in the transitions.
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

    /// A flash of lightning is shown from its detection on, for the duration of [`crate::light::BOLT`].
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
        // The third group has four flashes, of which the last one is shown first.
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
        // West is a quarter turn to the left.
        assert!(seen([3000.0, 3000.0], std::f32::consts::FRAC_PI_2) > 100.0 && seen([3000.0, 3000.0], -std::f32::consts::FRAC_PI_2) == 0.0);
        clouds[one + 6] = 1.09f32.to_bits();
        assert_eq!(lit(&clouds)[2], 0, "over");
        // Straight ahead, towards the ground, and slightly down with the horizon in view, with the field of view in
        // degrees and in radians.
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
    fn the_titles_profile_values_rise_and_fall() {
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
        // Thrown away unused.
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

    /// Periods in which the colour of a character is shown (character, first and last check in ms), with one check
    /// every 0.1 s until `to`. `tells` returns the title's state at a time (ms): the character played, dead, loading,
    /// in transition, the player's camera active.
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
    fn the_light_of_a_switch_lasts_until_it_ends() {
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
        // Over a short distance: immediately.
        assert_eq!(shown(60_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, true)), [(true, 0, 1900), (false, 5000, 6900)]);
        // Another save with the same character: from the moment at which it is loaded.
        let save = |t: u64, whom| (whom, false, within(t, &[(10_000, 22_600)]), within(t, &[(22_600, 23_900), (30_800, 33_200)]), !within(t, &[(20_500, 40_100)]));
        assert_eq!(shown(60_000, |t| save(t, JASON_IS)), [(false, 0, 1900), (false, 22_600, 41_900)]);
        // A save with the other character: the previous one is never shown first.
        assert_eq!(shown(60_000, |t| save(t, if t < 15_000 { JASON_IS } else { LUCIA_IS })), [(false, 0, 1900), (true, 15_000, 41_900)]);
        // Death and respawn: two dark screens and a scene before the player's camera is active.
        let r = shown(60_000, |t| (JASON_IS, within(t, &[(10_000, 17_600)]), false, within(t, &[(16_000, 22_100), (29_000, 30_400)]), !within(t, &[(10_100, 17_500), (18_900, 39_100)])));
        assert_eq!(r, [(false, 0, 1900), (false, 17_600, 40_900)]);
        // A scene with a camera of its own directly after the switch: the colour is not held for the whole scene.
        let r = shown(120_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, t < 5500));
        assert_eq!(r, [(true, 0, 1900), (false, 5000, 6900)], "once the camera is the player's, it is over");
        let r = shown(120_000, |t| (if t < 5000 { LUCIA_IS } else { JASON_IS }, false, false, false, t < 5000));
        assert_eq!(r, [(true, 0, 1900), (false, 5000, 5000 + AWAITED + 1800)]);
        // A dark screen later on has no effect.
        assert_eq!(shown(60_000, |t| (JASON_IS, false, false, within(t, &[(3000, 9000)]), true)), [(false, 0, 1900)]);
    }

    /// The script did not run while the game was loading: the time counts from its next run.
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
        // The wait is limited, whatever the game reports.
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
        assert_eq!(run(&[20, 0, 150]), 0, "the player died");
    }

    #[test]
    fn one_recovers_from_the_last_damage_on() {
        let mut all = Recovers::NEW;
        let mut is = |health: i32| all.step(health, 150);
        // Hurt, the first increase, then enough of it; damage again, and an increase from there.
        assert_eq!([150, 40, 20, 20, 22, 24, 25, 30].map(&mut is), [false, false, false, false, false, false, true, true]);
        assert_eq!([28, 29, 32, 33].map(&mut is), [false, false, false, true]);
        let mut none = Recovers::NEW;
        assert!(!none.step(10, 0));
    }

    #[test]
    fn weak_under_the_limit_and_a_little_over_it() {
        assert!(!weak(75, 150, 30, false) && !weak(45, 150, 30, false) && weak(44, 150, 30, false));
        assert!(weak(50, 150, 30, true) && !weak(53, 150, 30, true), "until 35%");
        assert!(!weak(0, 150, 30, true) && !weak(10, 0, 30, false));
    }
}
