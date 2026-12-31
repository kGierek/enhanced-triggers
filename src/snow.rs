//! Snow on the ground, and how much of it lies at the player's position. The title has snow of its own, which a mod
//! enables (as Dynamic Weather & Seasons does): either all of the ground is white, or none of it. It is drawn without
//! regard to shelter, so snow lies under canopies, under bridges and in tunnels as in the open. Only rooms have none:
//! this module therefore checks for rooms and not, as rain.rs does for precipitation, for how much of the sky is
//! visible.
//!
//! More is known if that weather mod shares its own data through a memory page named `Local\SnowDepth.<pid>`: values
//! for the whole world, and a snapshot of the 30 m by 30 m around the player with the tracks of tyres and shoes and the
//! bare areas. The weather mod creates the page and is the only one to write to it; the layout is agreed between the
//! two mods. It may load after this mod, or unload. Without it, and for everything it does not provide, the title's
//! state applies.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::*, fence};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::feet::{Ground, Step};
use crate::loader::peek;
use crate::vh::Api;

/// Pointer to the title's object that draws the snow, and the offsets in it: the state (2: snow lies), whether all of
/// the ground is covered (lowest byte 1), and whether it has been generated yet (0: no).
const GROUND: usize = 0x92E_32C8;
const LAID: usize = 0x220;
const WHITE: usize = 0x810;
const MADE: usize = 0x218;

/// GET_INTERIOR_FROM_ENTITY (entity) -> number of the title's interior that contains the entity, 0: none;
/// GET_ROOM_KEY_FROM_ENTITY (entity) -> key of the room in it. Both identified in the title's code (build 1.0.2.1),
/// which makes the same check before it treats a footstep as one in snow.
const INTERIOR: u64 = 0xA89B_909E_4BE8_9767;
const ROOM: u64 = 0x14AD_5039_F891_B91F;

/// Amount of snow at the player's position, on foot or in a vehicle, 0 to 1 (`f32` bits); whether any lies outside; and
/// whether a roof is above the player.
static LIES: AtomicU32 = AtomicU32::new(0);
static OUTSIDE: AtomicBool = AtomicBool::new(false);
static ROOF: AtomicBool = AtomicBool::new(false);
/// Snow under the player on foot, 0: none. The low byte is the depth in 255ths of [`Step::deep`] (haptics/feet.rs); bit
/// 8 is set if the snow is trodden.
static HERE: AtomicU32 = AtomicU32::new(0);

pub(crate) fn lies() -> f32 {
    f32::from_bits(LIES.load(Relaxed))
}

/// Resets the state while no enabled effect uses it.
pub(crate) fn rest() {
    LIES.store(0, Relaxed);
    HERE.store(0, Relaxed);
    OUTSIDE.store(false, Relaxed);
}

/// The snow under the player: its depth and whether it is trodden, as in [`Step`], and its wetness (0 to 1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Under {
    pub deep: f32,
    pub trodden: bool,
    pub wet: f32,
}

/// The snow that the player would land in at present (haptics/body.rs). None: no snow below, or the player is in a
/// vehicle. Callable from any thread.
pub(crate) fn here() -> Option<Under> {
    let is = HERE.load(Relaxed);
    (is != 0).then(|| Under { deep: (is & 0xFF) as f32 / 255.0, trodden: is >> 8 != 0, wet: wet() })
}

/// Whether [`here`] has any snow.
#[cfg(test)]
pub(crate) fn lies_here() -> bool {
    HERE.load(Relaxed) != 0
}

/// Whether snow lies outside, from three values of the title; and those values, for the log output.
fn white(base: usize) -> (bool, [u32; 3]) {
    let at = peek::<usize>(base + GROUND).unwrap_or(0);
    let number = |of: usize| if at == 0 { None } else { peek::<u32>(at + of) };
    let is = [number(LAID), number(WHITE).map(|w| w & 0xFF), number(MADE)].map(|n| n.unwrap_or(0));
    (is[0] == 2 && is[1] == 1 && is[2] != 0, is)
}

/// Header of the page: the magic number at offset 0, written after everything else; the layout version at 4; the size
/// in bytes at 8.
const MAGIC: u32 = 0x314F_4E53;
const VERSION: u32 = 1;
const SIZE: usize = 0x4_B000;
/// Bit mask of the world values that the weather mod provides; and the low 32 bits of the tick count (ms) at its last
/// update, 0 once it has unloaded. It also updates in the pause menu. Without an update for `STILL` ms, the mod counts
/// as inactive.
const KNOWS: usize = 0x0C;
const ALIVE: usize = 0x10;
const STILL: u32 = 2000;
/// Number of the newest complete snapshot (0: none at present), and the words that hold the offsets of the
/// even-numbered and of the odd-numbered snapshot.
const TURN: usize = 0x14;
const HALVES: [usize; 2] = [0x18, 0x1C];
/// Interval between searches for the page (ms).
const EVERY: u64 = 2000;

/// Offsets of the world values, by bit number. Their meaning is documented at the functions that read them.
const VALUES: [usize; 11] = [0x20, 0x24, 0x28, 0x2C, 0x30, 0x34, 0x38, 0x3C, 0x40, 0x48, 0x50];

/// Layout of a snapshot: its number at offset 0 (0 while it is being written); the time of writing (as [`ALIVE`]); its
/// west and north edges (m); the size of a point (m); the number of points per row, and per row of a block. Then the
/// points, two bytes each, row by row from the north, and the blocks, four bytes each.
const WHEN: usize = 0x04;
const EDGES: [usize; 2] = [0x08, 0x0C];
const WIDE: usize = 0x10;
const SIDE: usize = 0x14;
const BLOCK: usize = 0x18;
const POINTS: usize = 0x40;
/// Maximum age of a snapshot (ms).
const OLD: u32 = 400;
/// A snapshot applies to positions within this height (m) of the ground that it describes, and not to a bridge above
/// it.
const NEAR: f32 = 1.5;

/// Address of the mapped page (0: none yet). It stays mapped permanently, even after the weather mod has unloaded.
static PAGE: AtomicUsize = AtomicUsize::new(0);

fn word(page: usize, at: usize) -> u32 {
    // SAFETY: within the page, which stays mapped, and aligned. A relaxed load of this size is permitted on read-only
    // memory.
    unsafe { AtomicU32::from_ptr((page + at) as *mut u32) }.load(Relaxed)
}

fn byte(page: usize, at: usize) -> u8 {
    // SAFETY: as above.
    unsafe { AtomicU8::from_ptr((page + at) as *mut u8) }.load(Relaxed)
}

/// Time elapsed since `then`, the low 32 bits of a tick count (ms).
fn ago(then: u32) -> u32 {
    // SAFETY: only reads the clock.
    (unsafe { GetTickCount64() } as u32).wrapping_sub(then)
}

/// Whether the mod behind `page` is active and uses the layout known here.
fn works(page: usize) -> bool {
    if page == 0 || word(page, 0) != MAGIC {
        return false;
    }
    fence(Acquire);
    let alive = word(page, ALIVE);
    word(page, 4) == VERSION && word(page, 8) as usize >= SIZE && alive != 0 && ago(alive) < STILL
}

fn name() -> Vec<u16> {
    // SAFETY: a plain query.
    format!("Local\\SnowDepth.{}\0", unsafe { GetCurrentProcessId() }).encode_utf16().collect()
}

/// The page that currently has this name, if its mod is active.
fn find() -> Option<usize> {
    // SAFETY: plain calls; the address of a rejected view is stored nowhere before the view is unmapped.
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ, 0, name().as_ptr());
        if map.is_null() {
            return None;
        }
        let at = MapViewOfFile(map, FILE_MAP_READ, 0, 0, SIZE);
        CloseHandle(map);
        let page = at.Value as usize;
        if works(page) {
            return Some(page);
        }
        if page != 0 {
            UnmapViewOfFile(at);
        }
        None
    }
}

/// When the page was last searched for (ms), and whether its presence has been written to the log.
struct Looks {
    last: u64,
    there: bool,
}

impl Looks {
    fn step(&mut self, ms: u64) {
        let mut works = works(PAGE.load(Acquire));
        if !works && ms.saturating_sub(self.last) >= EVERY {
            self.last = ms;
            if let Some(page) = find() {
                PAGE.store(page, Release);
                works = true;
            }
        }
        if std::mem::replace(&mut self.there, works) != works {
            if works {
                tracing::info!("haptics: the weather mod reports its snow cover (values provided: {:x})", word(PAGE.load(Acquire), KNOWS));
            } else {
                tracing::info!("haptics: the weather mod no longer reports its snow cover");
            }
        }
    }
}

/// Called by the script every frame: the weather mod may load after this mod.
pub(crate) fn poll(ms: u64) {
    static LOOKS: Mutex<Looks> = Mutex::new(Looks { last: 0, there: false });
    LOOKS.lock().unwrap_or_else(|e| e.into_inner()).step(ms);
}

/// The world value with this bit number, and the word that follows it. None: the weather mod does not provide it, or is
/// not active.
fn world(bit: usize) -> Option<[u32; 2]> {
    let page = PAGE.load(Acquire);
    (works(page) && word(page, KNOWS) >> bit & 1 != 0).then(|| [0, 4].map(|on| word(page, VALUES[bit] + on)))
}

fn number(bit: usize) -> Option<f32> {
    world(bit).map(|w| f32::from_bits(w[0])).filter(|x| x.is_finite())
}

/// Share of the complete snow cover that lies in the open and is drawn, 0 to 1.
fn drawn() -> Option<f32> {
    number(0).map(|x| x.clamp(0.0, 1.0))
}

/// Type of precipitation (0 none, 1 rain, 2 snow, 3 sleet, 4 hail), and its intensity from 0 to 1 (0.2 light snow, 0.5
/// heavy snow, 1 blizzard).
pub(crate) fn falls() -> Option<(u32, f32)> {
    Some((world(5)?[0], number(6)?.clamp(0.0, 1.0)))
}

/// Wind speed (m/s).
pub(crate) fn wind() -> Option<f32> {
    let [east, north] = world(8)?.map(f32::from_bits);
    Some(east.hypot(north)).filter(|x| x.is_finite())
}

/// Depth of untouched snow in the open (cm).
fn depth() -> Option<f32> {
    number(1).map(|cm| cm.max(0.0))
}

/// Wetness of the snow, 0 dry to 1 slush. If the weather mod does not provide it: `RAINED` while it rains, otherwise
/// dry. Called on the audio thread.
pub(crate) fn wet() -> f32 {
    number(2).map_or_else(|| if crate::rain::how().hard > 0.0 { RAINED } else { 0.0 }, |wet| wet.clamp(0.0, 1.0))
}
const RAINED: f32 = 0.6;

/// Whether roads and trodden snow are icy.
fn ices() -> bool {
    number(3).is_some_and(|ice| ice > 0.5)
}

/// Amount of snow drawn on the vehicle that the player stands on, 0 to 1. None: the player does not stand on one, or it
/// is not known.
fn on_it() -> Option<f32> {
    let [on, much] = world(9)?;
    Some(f32::from_bits(much)).filter(|much| on == 1 && much.is_finite()).map(|much| much.clamp(0.0, 1.0))
}

/// Surfaces on which snow is drawn, one bit each: the ground in the open; the ground under canopies and bridges and in
/// tunnels; the floors of rooms. `GUESSED` is assumed where the weather mod does not report it.
const OPEN: u32 = 1;
const ROOFED: u32 = 2;
const ROOMS: u32 = 4;
const GUESSED: u32 = OPEN | ROOFED;

fn drawn_on(what: u32) -> bool {
    let [white, sure] = world(10).unwrap_or([0; 2]);
    (if sure & what != 0 { white } else { GUESSED }) & what != 0
}

/// The snow at one position.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Lies {
    /// Amount: 0 bare, 1 complete.
    pub cover: f32,
    /// 1 as fallen, 0 pressed flat.
    pub press: f32,
}

/// The snow at this world position (m) at present. None: no snapshot covers the position, and only [`lies`] is known. A
/// snapshot contains the wheels' own tracks: for the snow in front of a wheel, query a position ahead of it.
#[allow(dead_code)]
pub(crate) fn at(x: f32, y: f32, z: f32) -> Option<Lies> {
    place([x, y, z], false).map(|is| is.0)
}

/// As [`at`], and the factor for the amount of snow if a roof is above the position. `before`: from the previous
/// snapshot, 0.1 to 0.2 s old.
fn place(at: [f32; 3], before: bool) -> Option<(Lies, f32)> {
    let page = PAGE.load(Acquire);
    if !works(page) {
        return None;
    }
    let half = |turn: u32| word(page, HALVES[turn as usize & 1]) as usize;
    let whole = |turn: u32| turn != 0 && half(turn) % 4 == 0 && half(turn) + POINTS <= SIZE && word(page, half(turn)) == turn;
    // Each snapshot overwrites the one before the previous one. If that happens during the read, the read is repeated.
    for _ in 0..3 {
        let newest = word(page, TURN);
        if newest == 0 {
            return None;
        }
        fence(Acquire);
        // While the older snapshot is being overwritten, the newer one is old enough.
        let turn = if before && whole(newest - 1) { newest - 1 } else { newest };
        if !whole(turn) {
            continue;
        }
        fence(Acquire);
        let is = point(page, half(turn), at);
        fence(Acquire);
        if whole(turn) {
            return is;
        }
    }
    None
}

/// Reads this position from the snapshot at `half`.
fn point(page: usize, half: usize, [x, y, z]: [f32; 3]) -> Option<(Lies, f32)> {
    let number = |at: usize| f32::from_bits(word(page, half + at));
    let [side, block] = [SIDE, BLOCK].map(|at| word(page, half + at) as usize);
    let wide = number(WIDE);
    // The dimensions are those stated in the snapshot, provided that it fits into the page.
    let fits = (1..=1024).contains(&side) && (1..=side).contains(&block) && half + POINTS + 2 * side * side + 4 * (side / block) * (side / block) <= SIZE;
    if !fits || ago(word(page, half + WHEN)) > OLD {
        return None;
    }
    let place = [(x - number(EDGES[0])) / wide, (number(EDGES[1]) - y) / wide];
    if !place.iter().all(|p| (0.0..side as f32).contains(p)) {
        return None;
    }
    let [column, row] = place.map(|p| p as usize);
    let points = half + POINTS;
    let own = points + 2 * (row * side + column);
    let blocks = points + 2 * side * side + 4 * ((row / block).min(side / block - 1) * (side / block) + (column / block).min(side / block - 1));
    let [low, high, sheltered, known] = [0, 1, 2, 3].map(|i| byte(page, blocks + i));
    let sheltered = if sheltered == 0 { 1.0 } else { f32::from(sheltered - 1) / 254.0 };
    // In blocks without tracks, and above or below the ground that the snapshot describes, the snow counts as
    // untouched.
    if known & 1 == 0 || (f32::from(i16::from_le_bytes([low, high])) / 16.0 - z).abs() >= NEAR {
        return Some((FELL, sheltered));
    }
    let [cover, press] = [own, own + 1].map(|at| f32::from(byte(page, at)) / 255.0);
    Some((Lies { cover, press }, sheltered))
}

const FELL: Lies = Lies { cover: 1.0, press: 1.0 };
/// Below this amount of snow a position is bare; below this press value the snow is trodden.
const BARE: f32 = 60.0 / 255.0;
const TRODDEN: f32 = 0.5;
/// Depth where the weather mod does not provide it, and the depth at which the scale of [`deep`] ends (cm).
const USUAL: f32 = 10.0;
const DEEPEST: f32 = 22.5;

/// Depth on the scale of [`Step::deep`]: square root of its share of `DEEPEST`.
fn deep(cm: f32) -> f32 {
    (cm / DEEPEST).clamp(0.0, 1.0).sqrt()
}

/// The surface under a foot, or where the player lands.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Found {
    /// No snow, or hardly any.
    Bare,
    /// Trodden snow or a bare road while it is icy.
    Ice,
    /// Depth (cm), and whether the snow is trodden.
    Snow(f32, bool),
}

/// The surface at this world position (m), and the source of the information; for use while snow lies at the player's
/// position. `down`: how far below the position a vehicle is searched for (m).
fn found(api: &Api, player: [u64; 2], at: [f32; 3], down: f32) -> (Found, By) {
    let cm = depth().unwrap_or(USUAL * lies());
    let snow = |cm: f32, trodden: bool| if cm > 0.0 { Found::Snow(cm, trodden) } else { Found::Bare };
    // Snow also lies on parked vehicles, but not on the deck of a boat. How much is left on a vehicle that has been
    // driven is known only to the weather mod.
    if let Some(vehicle) = crate::cover::vehicle(api, at, down, player) {
        let boat = || crate::ride::kind_of(api, vehicle) == Some(crate::ride::Kind::Boat);
        return (snow(cm * on_it().unwrap_or_else(|| if boat() { 0.0 } else { 1.0 }), false), By::Vehicle);
    }
    // The newest snapshot may already contain the print of this step itself.
    let picture = place(at, true);
    let by = if picture.is_some() { By::Picture } else { By::All };
    let (is, sheltered) = picture.unwrap_or((FELL, 1.0));
    let (bare, trodden) = (is.cover < BARE, is.press < TRODDEN);
    let is = match (bare, trodden) {
        (true, _) | (_, true) if ices() => Found::Ice,
        (true, _) => Found::Bare,
        _ => snow(cm * is.cover * if ROOF.load(Relaxed) { sheltered } else { 1.0 }, trodden),
    };
    (is, by)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    /// The state of the whole world.
    All,
    /// The player is on a vehicle.
    Vehicle,
    /// The weather mod's snapshot covers the position.
    Picture,
}

/// Completes a step of the player at this position with the snow under the foot.
pub(crate) fn under(api: &Api, player: [u64; 2], at: [f32; 3], step: Step) -> Step {
    if !OUTSIDE.load(Relaxed) {
        return step;
    }
    let is = (lies() > 0.0).then(|| found(api, player, at, 0.5));
    TOLD.lock().unwrap_or_else(|e| e.into_inner()).count(is, step.wet);
    match is {
        Some((Found::Ice, _)) => Step { on: Ground::Ice, ..step },
        Some((Found::Snow(cm, trodden), _)) => Step { deep: deep(cm), trodden, ..step },
        _ => step,
    }
}

/// Updates [`here`]. Called by the script several times per second while the player is on foot, with the position of
/// the player's centre (m) and the player's ped. None: the position is not known, or the player is in a vehicle or a
/// room.
pub(crate) fn stands(api: &Api, player: Option<([f32; 3], [u64; 2])>) {
    let is = player.filter(|_| lies() > 0.0).map(|([x, y, z], player)| found(api, player, [x, y, z - 1.0], 2.0).0);
    let is = if let Some(Found::Snow(cm, trodden)) = is { (deep(cm) * 255.0).max(1.0) as u32 | u32::from(trodden) << 8 } else { 0 };
    HERE.store(is, Relaxed);
}

/// The player's steps since the last log line, while snow lies.
struct Told {
    all: u32,
    /// Steps without snow: in a room, on cleared ground, on ice, in water.
    room: u32,
    bare: u32,
    ice: u32,
    water: u32,
    /// Steps in snow: their number, the minimum and maximum depth (cm), and how many of them were on trodden snow, on a
    /// vehicle and under a roof. `picture` counts all steps, in snow or not, whose surface came from the weather mod's
    /// snapshot.
    snow: u32,
    cm: [f32; 2],
    trodden: u32,
    vehicle: u32,
    roof: u32,
    picture: u32,
}
static TOLD: Mutex<Told> = Mutex::new(Told::NEW);

impl Told {
    const NEW: Self = Self { all: 0, room: 0, bare: 0, ice: 0, water: 0, snow: 0, cm: [f32::MAX, 0.0], trodden: 0, vehicle: 0, roof: 0, picture: 0 };

    fn count(&mut self, is: Option<(Found, By)>, wet: bool) {
        self.all += 1;
        let Some((is, by)) = is.filter(|_| !wet) else {
            return *(if wet { &mut self.water } else { &mut self.room }) += 1;
        };
        self.picture += u32::from(by == By::Picture);
        match is {
            Found::Bare => self.bare += 1,
            Found::Ice => self.ice += 1,
            Found::Snow(cm, trodden) => {
                self.snow += 1;
                self.cm = [self.cm[0].min(cm), self.cm[1].max(cm)];
                self.trodden += u32::from(trodden);
                self.vehicle += u32::from(by == By::Vehicle);
                self.roof += u32::from(ROOF.load(Relaxed));
            }
        }
    }

    fn line(&self, crunches: bool) -> Option<String> {
        if self.all == 0 {
            return None;
        }
        let list = |of: &[(u32, &str)]| of.iter().filter(|x| x.0 > 0).map(|(n, what)| format!("{n} {what}")).collect::<Vec<_>>().join(", ");
        let how = list(&[(self.trodden, "trodden"), (self.vehicle, "on a vehicle"), (self.roof, "under a roof")]);
        let rest = list(&[(self.bare, "on bare ground"), (self.ice, "on ice"), (self.water, "in water"), (self.room, "in a room")]);
        let deep = if self.snow == 0 { String::new() } else { format!(", {:.0} to {:.0} cm deep", self.cm[0], self.cm[1]) };
        let [how, rest] = [(how, " (", ")"), (rest, "; ", "")].map(|(what, before, after)| if what.is_empty() { what } else { format!("{before}{what}{after}") });
        Some(format!(
            "steps: snow lies: {} of {} in it{deep}{how}{rest}; {} by the weather mod's picture; {}",
            self.snow, self.all, self.picture, if crunches { "they crunch" } else { "crunching is off" },
        ))
    }
}

/// For the log output: the player's steps in snow and on other surfaces since the last call. None: no steps, or no
/// snow.
pub(crate) fn line() -> Option<String> {
    std::mem::replace(&mut *TOLD.lock().unwrap_or_else(|e| e.into_inner()), Told::NEW).line(crate::settings::haptics_crunch() > 0.0)
}

/// What indicates that the player is in a room.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Room {
    /// The title has the player in one of its interiors: the interior's number and the room's key.
    Its(u32, u32),
    /// At least two of the title's flags report a building (rain.rs).
    Flags,
    /// Only a low ceiling above all positions checked by cover.rs: the flags do not cover every room.
    Low,
}

fn room(api: &Api, me: Option<[u64; 2]>, inside: usize) -> Option<Room> {
    let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells) } else { [0; 2] };
    let me = me.filter(|me| *me != [0; 2]).unwrap_or_else(|| ask(PLAYER_PED_ID, &[]));
    let number = |id: u64| if me == [0; 2] { 0 } else { ask(id, &me)[0] as u32 };
    match number(INTERIOR) {
        0 => (inside >= 2).then_some(Room::Flags),
        its => Some(Room::Its(its, number(ROOM))),
    }
}

/// State of the snow on the ground.
pub(crate) struct Lying {
    /// Amount of snow outside, 0 to 1.
    much: f32,
    room: Option<Room>,
    /// Contents of the last log line: whether snow lies, and what indicated a room; and the number of lines.
    told: Option<bool>,
    was: Option<Room>,
    lines: u32,
}

impl Lying {
    pub(crate) const NEW: Self = Self { much: 0.0, room: None, told: None, was: None, lines: 0 };

    /// Called several times per second. `me`: the player, if already known; `inside`: how many of the title's flags
    /// report the player as inside a building.
    pub(crate) fn look(&mut self, api: &Api, base: usize, me: Option<[u64; 2]>, inside: usize) {
        let (white, numbers) = white(base);
        // Even if the weather mod reports no snow, another mod may have enabled it.
        self.much = drawn().filter(|much| *much > 0.0).unwrap_or(if white { 1.0 } else { 0.0 });
        let white = self.much > 0.0;
        if self.told.replace(white) != Some(white) {
            tracing::info!("haptics: {} snow on the ground ({numbers:?})", if white { "there is" } else { "no" });
        }
        // Without snow, no native is called.
        self.room = if white { room(api, me, inside) } else { None };
    }

    /// Whether the cover above the player has to be determined: snow lies outside, and nothing indicates a room yet.
    pub(crate) fn asks(&self) -> bool {
        self.much > 0.0 && self.room.is_none()
    }

    /// Called every frame, after the rays (cover.rs): updates the amount of snow at the player's position. `low`: a low
    /// ceiling is above all positions; `roofed`: any roof.
    pub(crate) fn step(&mut self, low: bool, roofed: bool) {
        let room = self.room.or(low.then_some(Room::Low));
        let lies = drawn_on(if room.is_some() { ROOMS } else if roofed { ROOFED } else { OPEN });
        LIES.store(if lies { self.much } else { 0.0 }.to_bits(), Relaxed);
        OUTSIDE.store(self.much > 0.0, Relaxed);
        ROOF.store(roofed, Relaxed);
        // A change to another room of the same kind gives no log line.
        let sort = |room: Option<Room>| room.map(|r| std::mem::discriminant(&r));
        if self.much > 0.0 && sort(room) != sort(self.was) && self.lines < 60 {
            (self.was, self.lines) = (room, self.lines + 1);
            tracing::info!("haptics: {} here: {}", if lies { "snow lies" } else { "no snow" }, match room {
                None => "in no room".into(),
                Some(Room::Its(its, room)) => format!("in the game's interior {its:x}, room {room:08x}"),
                Some(Room::Flags) => "in a building".into(),
                Some(Room::Low) => "a low ceiling is overhead".to_string(),
            });
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::MutexGuard;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE};

    /// The title's snow object in an image at `base`: state, whether all of the ground is covered, and whether it has
    /// been generated.
    pub(crate) struct Laid(Box<[u32]>);

    impl Laid {
        pub(crate) fn new(base: usize) -> Self {
            let ground = Self(vec![0u32; 0x300].into_boxed_slice());
            // SAFETY: within the image allocated by the test.
            unsafe { ((base + GROUND) as *mut usize).write_unaligned(ground.0.as_ptr() as usize) };
            ground
        }

        pub(crate) fn put(&self, [laid, white, made]: [u32; 3]) {
            for (of, is) in [(LAID, laid), (WHITE, white), (MADE, made)] {
                // SAFETY: within the buffer of this object.
                unsafe { (self.0.as_ptr().byte_add(of) as *mut u32).write_volatile(is) };
            }
        }
    }

    /// Sets this amount of snow outside and at the player's position, without a roof above the player.
    fn as_if(much: f32) {
        LIES.store(much.to_bits(), Relaxed);
        OUTSIDE.store(much > 0.0, Relaxed);
        ROOF.store(false, Relaxed);
    }

    /// Sets fresh snow of this depth under the player.
    pub(crate) fn snow_below(deep: Option<f32>) {
        HERE.store(deep.map_or(0, |d| (d * 255.0) as u32), Relaxed);
    }

    fn now() -> u32 {
        // SAFETY: only reads the clock.
        (unsafe { GetTickCount64() } as u32).max(1)
    }

    /// While this guard is held, no weather mod is present in the tests: its precipitation would apply to all other
    /// tests as well.
    pub(crate) fn nobody() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The weather mod's side, one instance at a time: the page in the agreed layout, written in the agreed order.
    pub(crate) struct Mod {
        map: HANDLE,
        view: MEMORY_MAPPED_VIEW_ADDRESS,
        turn: u32,
        _one: MutexGuard<'static, ()>,
    }

    /// Points per row of its snapshots, the size of a point (m), and points per row of a block.
    const ROW: usize = 256;
    const STEP: f32 = 0.117_187_5;
    const FOUR: usize = 4;

    impl Mod {
        /// Creates the page and marks the mod as active.
        pub(crate) fn comes() -> Self {
            let _one = nobody();
            // SAFETY: plain calls.
            let (map, view) = unsafe {
                let map = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, name().as_ptr());
                assert!(!map.is_null());
                (map, MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE))
            };
            let is = Self { map, view, turn: 0, _one };
            [(HALVES[0], 0x1000), (HALVES[1], 0x2_6000), (4, VERSION), (8, SIZE as u32)].iter().for_each(|&(at, to)| is.put(at, to));
            is.cell(ALIVE).store(now(), Relaxed);
            is.cell(0).store(MAGIC, Release);
            is
        }

        /// As [`Mod::comes`], and the page has been found by this module.
        pub(crate) fn found() -> Self {
            let is = Self::comes();
            PAGE.store(find().unwrap(), Release);
            is
        }

        fn cell(&self, at: usize) -> &AtomicU32 {
            assert!(at % 4 == 0 && at < SIZE);
            // SAFETY: inside its page, and aligned.
            unsafe { AtomicU32::from_ptr((self.view.Value as usize + at) as *mut u32) }
        }

        fn put(&self, at: usize, to: u32) {
            self.cell(at).store(to, Relaxed);
        }

        /// Provides this world value from now on.
        pub(crate) fn tells(&self, bit: usize, [one, two]: [u32; 2]) {
            (self.put(VALUES[bit], one), self.put(VALUES[bit] + 4, two));
            self.put(KNOWS, self.cell(KNOWS).load(Relaxed) | 1 << bit);
            self.cell(ALIVE).store(now(), Relaxed);
        }

        /// Writes the next snapshot, with its north-west corner at this position. `point`: the two bytes of a point
        /// (column, row); `high`: the height of the ground there (None: nothing was touched).
        pub(crate) fn lends(&mut self, [west, north]: [f32; 2], point: impl Fn(usize, usize) -> [u8; 2], high: impl Fn(usize, usize) -> Option<f32>) {
            self.turn += 1;
            let half = self.cell(HALVES[self.turn as usize & 1]).load(Relaxed) as usize;
            self.put(half, 0);
            fence(SeqCst);
            for (at, to) in [(WHEN, now()), (EDGES[0], west.to_bits()), (EDGES[1], north.to_bits()), (WIDE, STEP.to_bits()), (SIDE, ROW as u32), (BLOCK, FOUR as u32)] {
                self.put(half + at, to);
            }
            for i in (0..ROW * ROW).step_by(2) {
                let [a, b] = [i, i + 1].map(|i| point(i % ROW, i / ROW));
                self.put(half + POINTS + 2 * i, u32::from_le_bytes([a[0], a[1], b[0], b[1]]));
            }
            for i in 0..ROW / FOUR * (ROW / FOUR) {
                let is = high(i % (ROW / FOUR) * FOUR, i / (ROW / FOUR) * FOUR).map_or(0, |z| u32::from((z * 16.0) as i16 as u16) | 1 << 24);
                self.put(half + POINTS + 2 * ROW * ROW + 4 * i, is);
            }
            self.cell(half).store(self.turn, Release);
            self.cell(TURN).store(self.turn, Release);
            self.cell(ALIVE).store(now(), Relaxed);
        }

        /// The mod unloads: the game ends, or another instance replaces it.
        pub(crate) fn leaves(self) {
            [ALIVE, TURN].iter().for_each(|&at| self.put(at, 0));
        }
    }

    impl Drop for Mod {
        fn drop(&mut self) {
            PAGE.store(0, Release);
            // SAFETY: owned by this instance and no longer used; other mappings of the page stay valid.
            unsafe {
                UnmapViewOfFile(self.view);
                CloseHandle(self.map);
            }
        }
    }

    #[test]
    fn it_is_found_when_it_comes_and_gone_once_it_leaves() {
        PAGE.store(0, Relaxed);
        let mut looks = Looks { last: 0, there: false };
        looks.step(5000);
        assert!(!looks.there && looks.last == 5000);
        let is = Mod::comes();
        looks.step(6000);
        assert!(!looks.there && world(0).is_none(), "looked just now");
        // Header not complete, an unknown version, or a smaller size.
        for (at, wrong, right) in [(0, 0, MAGIC), (4, 2, VERSION), (8, 0x1000, SIZE as u32)] {
            is.put(at, wrong);
            looks.step(looks.last + EVERY);
            assert!(!looks.there && PAGE.load(Relaxed) == 0, "{at}: {wrong}");
            is.put(at, right);
        }
        looks.step(looks.last + EVERY);
        assert!(looks.there && PAGE.load(Relaxed) != 0);
        // The updates stop and resume; the mod unloads, and another instance continues with the same page.
        let page = PAGE.load(Relaxed);
        is.put(ALIVE, now().wrapping_sub(STILL + 100).max(1));
        looks.step(looks.last + 100);
        assert!(!looks.there);
        for there in [true, false, true] {
            is.put(ALIVE, if there { now() } else { 0 });
            looks.step(looks.last + 100);
            assert_eq!((looks.there, PAGE.load(Relaxed)), (there, page));
        }
        // Only values that are marked as provided, and only finite numbers.
        assert_eq!((drawn(), falls(), wind()), (None, None, None));
        is.tells(0, [0.25f32.to_bits(), 0]);
        is.tells(5, [2, 0.5f32.to_bits()]);
        assert_eq!((drawn(), falls()), (Some(0.25), None), "how hard is not known");
        is.tells(6, [0.5f32.to_bits(), 0]);
        is.tells(8, [3f32.to_bits(), (-4f32).to_bits()]);
        assert_eq!((drawn(), falls(), wind()), (Some(0.25), Some((2, 0.5)), Some(5.0)));
        is.tells(0, [f32::NAN.to_bits(), 0]);
        assert_eq!((drawn(), number(9)), (None, None));
        // Surfaces with snow: the assumption made here, except where the weather mod reports it.
        assert_eq!([OPEN, ROOFED, ROOMS].map(drawn_on), [true, true, false]);
        is.tells(10, [OPEN | ROOMS, ROOFED | ROOMS]);
        assert_eq!([OPEN, ROOFED, ROOMS].map(drawn_on), [true, false, true]);
        is.leaves();
        assert_eq!((drawn(), falls(), drawn_on(ROOFED)), (None, None, true));
    }

    fn before(at: [f32; 3]) -> Option<Lies> {
        place(at, true).map(|is| is.0)
    }

    #[test]
    fn a_place_has_what_the_picture_has() {
        let mut is = Mod::found();
        assert_eq!(at(0.0, 0.0, 0.0), None, "there is no picture yet");
        // A print at some distance from the corner, on ground at a height of 6.2 m; everything else is untouched snow.
        let (corner, print) = ([-1210.0f32, 3050.0], [40usize, 87]);
        let middle = |i: usize| (print[i] as f32 + 0.5) * STEP;
        let (x, y, z) = (corner[0] + middle(0), corner[1] - middle(1), 6.2);
        is.lends(corner, |c, r| if [c, r] == print { [102, 51] } else { [255, 255] }, |c, r| ([c, r] == [40, 84]).then_some(z));
        let fell = Some(FELL);
        assert_eq!(at(x, y, z + 0.09), Some(Lies { cover: 0.4, press: 0.2 }));
        assert_eq!([at(x + STEP, y, z), at(x, y + STEP, z), at(x - 0.3, y, z), at(x + 20.0, y, z)], [fell; 4], "beside it");
        assert_eq!([at(x, y, z + 6.0), at(x, y, z - 4.0)], [fell; 2], "on the bridge over it, and on the road under it");
        for (x, y, z) in [(corner[0] - 0.01, y, z), (corner[0] + 30.01, y, z), (x, corner[1] + 0.01, z), (x, corner[1] - 30.01, z), (f32::NAN, y, z), (x, f32::INFINITY, z)] {
            assert_eq!(at(x, y, z), None, "{x} {y} is not in it");
        }
        // The second snapshot no longer contains the print; the previous one is still available on request.
        is.lends(corner, |_, _| [255, 0], |_, _| Some(z));
        assert_eq!((at(x, y, z), before([x, y, z])), (Some(Lies { cover: 1.0, press: 0.0 }), Some(Lies { cover: 0.4, press: 0.2 })));
        // While the older snapshot is being written, the newer one is returned; a snapshot that is too old is not used.
        let [older, newer] = [HALVES[1], HALVES[0]].map(|h| is.cell(h).load(Relaxed) as usize);
        is.put(older, 0);
        assert_eq!(before([x, y, z]), at(x, y, z));
        is.put(newer + WHEN, now().wrapping_sub(OLD + 50));
        assert_eq!((at(x, y, z), before([x, y, z])), (None, None));
        is.put(newer + WHEN, now());
        assert!(at(x, y, z).is_some());
        // Whatever the header contains, nothing outside the page is read.
        for (what, to) in [(SIDE, 0), (SIDE, 4000), (SIDE, u32::MAX), (BLOCK, 0), (BLOCK, 1000), (WIDE, 0), (WIDE, f32::NAN.to_bits()), (EDGES[0], f32::NAN.to_bits())] {
            let was = is.cell(newer + what).swap(to, Relaxed);
            assert_eq!(at(x, y, z), None, "{what:x} is {to:x}");
            is.put(newer + what, was);
        }
        for to in [0, 3, SIZE as u32, u32::MAX - 3] {
            let was = is.cell(HALVES[0]).swap(to, Relaxed);
            assert_eq!(at(x, y, z), None, "{to:x}");
            is.put(HALVES[0], was);
        }
        assert!(at(x, y, z).is_some());
        // Other dimensions than those in use at present.
        is.put(newer + SIDE, 128);
        is.put(newer + BLOCK, 8);
        let block = newer + POINTS + 2 * 128 * 128 + 4 * (87 / 8 * 16 + 40 / 8);
        is.put(block, u32::from((z * 16.0) as u16) | 1 << 24);
        is.put(newer + POINTS + 2 * (87 * 128 + 40), 0x3366);
        assert_eq!(at(x, y, z), Some(Lies { cover: 0.4, press: 0.2 }));
        // No snapshot at present: no snow, or no world loaded.
        is.put(TURN, 0);
        assert_eq!((at(x, y, z), before([x, y, z])), (None, None));
        is.leaves();
    }

    /// The snow under a step: untouched snow, a track, a cleared road, the roof of a car and the deck of a boat.
    #[test]
    fn each_step_knows_the_snow_under_it() {
        /// Model of the vehicle that the player stands on (0: none).
        static ON: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            0x5CE1_AA79_C886_F927 => {
                // The ray goes down and passes through the player; only vehicles stop it.
                assert_eq!((cells[4], &cells[5..7]), (2, &[7, 1][..]));
                assert!(f32::from_bits(cells[3] as u32) < f32::from_bits(cells[1] as u32));
                Some([1, 0])
            }
            0xAEF7_04E2_1217_5383 => {
                let on = ON.load(Relaxed) != 0;
                // SAFETY: writes the results as the title does.
                unsafe {
                    (cells[1] as *mut u32).write(on.into());
                    (cells[4] as *mut [u64; 2]).write(if on { [9, 1] } else { [0; 2] });
                }
                Some([2, 0])
            }
            0x6DEF_2C9A_2589_560C => {
                assert_eq!(cells, [9, 1]);
                Some([ON.load(Relaxed), 0])
            }
            _ => None,
        }));
        PAGE.store(0, Relaxed);
        let step = Step { right: true, gait: crate::haptics::feet::Gait::Walk, hard: 0.1, after: 0.0, wet: false, on: Ground::Wood, stair: Default::default(), deep: 0.0, trodden: false };
        let at = |x: f32| {
            let is = under(&api, [7, 1], [x, -5.0, 0.1], step);
            (((is.deep * is.deep * DEEPEST * 10.0).round() / 10.0), is.trodden, is.on)
        };
        as_if(0.0);
        assert_eq!(at(5.0), (0.0, false, Ground::Wood), "none lies");
        // Without the weather mod: the usual depth, reduced in proportion to the amount of snow.
        as_if(1.0);
        assert_eq!(at(5.0), (10.0, false, Ground::Wood));
        assert!(under(&api, [7, 1], [0.0; 3], step).deep > 0.66);
        as_if(0.3);
        assert_eq!(at(5.0), (3.0, false, Ground::Wood));
        as_if(1.0);
        // Snow also lies on a car, but not on a boat.
        ON.store(1, Relaxed);
        assert_eq!(at(5.0).0, 10.0);
        ON.store(crate::models::BOATS[0], Relaxed);
        assert_eq!(at(5.0).0, 0.0);
        ON.store(0, Relaxed);
        // The weather mod's snapshot: untouched up to 10 m, then a track, then bare ground.
        let mut weather = Mod::found();
        let ground = |c: usize, _: usize| match c as f32 * STEP { ..10.0 => [255, 255], ..20.0 => [107, 20], _ => [40, 255] };
        weather.lends([0.0, 0.0], ground, |_, _| Some(0.0));
        assert_eq!([5.0, 15.0, 25.0, 50.0].map(at), [(10.0, false), (4.2, true), (0.0, false), (10.0, false)].map(|(deep, trodden)| (deep, trodden, Ground::Wood)));
        weather.tells(1, [30f32.to_bits(), 0]);
        assert_eq!([5.0, 15.0].map(|x| at(x).0), [22.5, 12.6], "deeper snow, and no deeper than can be told");
        weather.tells(1, [4f32.to_bits(), 0]);
        // A print that is only in the newest snapshot comes from this step itself.
        weather.lends([0.0, 0.0], |_, _| [107, 0], |_, _| Some(0.0));
        assert_eq!(at(5.0), (4.0, false, Ground::Wood));
        weather.lends([0.0, 0.0], |_, _| [107, 0], |_, _| Some(0.0));
        assert_eq!(at(5.0), (1.7, true, Ground::Wood));
        // While it is icy, trodden snow and cleared roads are ice; fresh snow is not.
        weather.tells(3, [1f32.to_bits(), 0]);
        assert_eq!(at(5.0), (0.0, false, Ground::Ice));
        weather.lends([0.0, 0.0], ground, |_, _| Some(0.0));
        weather.lends([0.0, 0.0], ground, |_, _| Some(0.0));
        assert_eq!([5.0, 15.0, 25.0].map(|x| at(x).2), [Ground::Wood, Ground::Ice, Ground::Ice]);
        weather.tells(3, [0; 2]);
        // The weather mod reports how much snow is left on the car under the player. If it does not have the player on
        // a vehicle, the previous assumption applies.
        ON.store(1, Relaxed);
        weather.tells(9, [1, 0.25f32.to_bits()]);
        assert_eq!(at(15.0), (1.0, false, Ground::Wood));
        weather.tells(9, [1, 0]);
        assert_eq!(at(15.0).0, 0.0);
        weather.tells(9, [0, 0]);
        assert_eq!(at(15.0).0, 4.0);
        ON.store(0, Relaxed);
        // Under a roof the amount may be smaller.
        let halves = HALVES.map(|h| weather.cell(h).load(Relaxed) as usize);
        for half in halves {
            (0..ROW / FOUR * (ROW / FOUR)).for_each(|i| { weather.cell(half + POINTS + 2 * ROW * ROW + 4 * i).fetch_or(128 << 16, Relaxed); });
        }
        assert_eq!(at(5.0).0, 4.0);
        ROOF.store(true, Relaxed);
        assert_eq!(at(5.0).0, 2.0);
        ROOF.store(false, Relaxed);
        weather.leaves();
        as_if(0.0);
    }

    /// The snow that the player would land in: from high above it counts as untouched, from nearby the snapshot
    /// applies.
    #[test]
    fn the_ground_below_the_player_is_known() {
        let _one = crate::haptics::feet::tests::one();
        let api = crate::vh::fake::game(Box::new(|_, _| None));
        let mut weather = Mod::found();
        let trodden = |c: usize, _: usize| if (c as f32 * STEP) < 10.0 { [255, 10] } else { [0, 255] };
        weather.lends([0.0, 0.0], trodden, |_, _| Some(3.0));
        as_if(1.0);
        let at = |x: f32, high: f32| {
            stands(&api, Some(([x, -5.0, 4.0 + high], [7, 1])));
            here().map(|is| ((is.deep * 100.0).round(), is.trodden, is.wet))
        };
        assert_eq!([at(5.0, 0.0), at(5.0, 1.0), at(5.0, 6.0), at(15.0, 0.2), at(50.0, 0.0)], [Some((67.0, true, 0.0)), Some((67.0, true, 0.0)), Some((67.0, false, 0.0)), None, Some((67.0, false, 0.0))]);
        weather.tells(2, [0.75f32.to_bits(), 0]);
        assert_eq!((at(50.0, 0.0), lies_here()), (Some((67.0, false, 0.75)), true));
        // The position is not known; no snow lies there; and finally the state is reset.
        stands(&api, None);
        assert_eq!((here(), lies_here()), (None, false));
        at(50.0, 0.0);
        as_if(0.0);
        assert_eq!(at(50.0, 0.0), None);
        as_if(1.0);
        at(50.0, 0.0);
        // A position that is not a number is not looked up; the state of the whole world applies.
        assert_eq!(at(f32::NAN, 0.0), Some((67.0, false, 0.75)));
        rest();
        assert!(here().is_none() && lies() == 0.0 && !OUTSIDE.load(Relaxed));
        weather.leaves();
    }

    #[test]
    fn the_log_lists_the_ground_of_the_steps() {
        let mut told = Told::NEW;
        assert_eq!(told.line(true), None);
        told.count(None, false);
        assert_eq!(told.line(true).as_deref(), Some("steps: snow lies: 0 of 1 in it; 1 in a room; 0 by the weather mod's picture; they crunch"));
        ROOF.store(false, Relaxed);
        for (is, by, n) in [(Found::Snow(10.0, false), By::All, 3), (Found::Snow(4.2, true), By::Picture, 2), (Found::Snow(7.0, false), By::Vehicle, 1), (Found::Bare, By::Picture, 4), (Found::Ice, By::Picture, 1)] {
            (0..n).for_each(|_| told.count(Some((is, by)), false));
        }
        told.count(Some((Found::Snow(30.0, false), By::All)), true);
        assert_eq!(told.line(false).as_deref(), Some("steps: snow lies: 6 of 13 in it, 4 to 10 cm deep (2 trodden, 1 on a vehicle); 4 on bare ground, 1 on ice, 1 in water, 1 in a room; 7 by the weather mod's picture; crunching is off"));
    }

    /// Snapshots are written as fast as possible, far faster than in use: every read must return a single complete one,
    /// identified by its number.
    #[test]
    fn nothing_is_read_half_written() {
        let mut is = Mod::found();
        let done = std::sync::atomic::AtomicBool::new(false);
        let near = |c: usize, r: usize| c < 8 && r < 8 || c >= ROW - 8 && r >= ROW - 8;
        let (read, none) = std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let (mut read, mut none) = (0u32, 0u32);
                while !done.load(Relaxed) {
                    for (x, before) in [(0.1, false), (29.9, true), (0.1, true), (29.9, false)] {
                        match place([x, -x, 0.0], before) {
                            Some((is, _)) => {
                                assert_eq!(is.cover, is.press);
                                read += 1;
                            }
                            None => none += 1,
                        }
                    }
                }
                (read, none)
            });
            let until = std::time::Instant::now() + std::time::Duration::from_millis(1200);
            while std::time::Instant::now() < until {
                let n = is.turn as u8;
                is.lends([0.0, 0.0], |c, r| if near(c, r) { [n, n] } else { [0, 255] }, |_, _| Some(0.0));
            }
            done.store(true, Relaxed);
            reader.join().unwrap()
        });
        println!("{} pictures, read {read} times, {none} times nothing", is.turn);
        assert!(is.turn > 100 && read > 100_000 && none < read / 10);
        is.leaves();
    }
}
