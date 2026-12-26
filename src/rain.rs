//! How hard it rains on the player, for the rain that is felt (haptics/rain.rs). The title says how hard it rains in
//! two ways: a number that is asked for, by a script or by a mod that makes it rain (as Dynamic Weather & Seasons
//! does), or else what the weathers on screen have. Only read here, and as that mod reads it. Build 1.0.2.1.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::cover::Cover;
use crate::haptics::{How, On};
use crate::loader::peek;
use crate::top::{Seat, Top};
use crate::vh::Api;

/// Three numbers: how hard it is to rain (0 to 1; below 0: as the weather has it), another one, and how much of it
/// falls as snow (0 to 1).
const ASKED: usize = 0x9E6_FFD0;
/// The weathers' records: how many, and where.
const COUNT: usize = 0xAB4_5E80;
const RECORDS: usize = 0xAB4_5EB8;
/// The two weathers on screen, by their place among those, and how far it is from the one to the other (0 to 1).
const SHOWN: usize = 0xAB4_6190;
/// The one that comes in over them (-1: none), for how long that takes, and how much of that is left.
const OVER: usize = 0xAB4_61B0;
/// A record's length, where it has its numbers, and where among them it is how hard it rains.
const RECORD: usize = 0x38;
const NUMBERS: usize = 0x28;
const RAIN: usize = 0x18;

/// What lays snow on the ground: the title has it, and a mod turns it on (as Dynamic Weather & Seasons does). In it: how
/// (2: it lies), whether all of the ground has it, and whether it is made by now.
const GROUND: usize = 0x92E_32C8;
const LAID: usize = 0x220;
const WHITE: usize = 0x810;
const MADE: usize = 0x218;

/// Each is 1 inside a building; two of them are enough.
const INSIDE: [usize; 4] = [0x76D_57B2, 0x926_E83C, 0x92D_EF65, 0x99A_AE18];

/// Up to here all only gets wet: no drops are seen yet.
const DROPS: f32 = 0.15;
/// How often it is looked at, and told in the log at most (ms).
const EVERY: u64 = 100;
const TELLS: u64 = 5000;

/// GET_ENTITY_COORDS (entity, bool) -> vector.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
/// With so little of the sky visible, the player is considered to be under a roof.
const UNDER: f32 = 0.1;

/// What our sound thread is told: how hard (`f32` bits), and in the lowest byte of the other half where it falls.
static NOW: AtomicU64 = AtomicU64::new(0);
/// Snow intensity, and the share of rain and snow that reaches the player past any cover, 0 to 1 (`f32` bits).
static SNOW: AtomicU64 = AtomicU64::new(0);

/// How much of the lying snow is under the player's feet, 0 to 1 (`f32` bits): none under a roof or indoors.
static LIES: AtomicU32 = AtomicU32::new(0);

pub(crate) fn lies() -> f32 {
    f32::from_bits(LIES.load(Relaxed))
}

/// Whether snow lies outside, by three numbers of the title's; and those.
fn white(base: usize) -> (bool, [u32; 3]) {
    let at = peek::<usize>(base + GROUND).unwrap_or(0);
    let number = |of: usize| if at == 0 { None } else { peek::<u32>(at + of) };
    let is = [number(LAID), number(WHITE).map(|w| w & 0xFF), number(MADE)].map(|n| n.unwrap_or(0));
    (is[0] == 2 && is[1] == 1 && is[2] != 0, is)
}

fn tell([rain, snow]: [f32; 2], on: On, open: f32) {
    NOW.store(u64::from(rain.to_bits()) << 32 | on as u64, Relaxed);
    SNOW.store(u64::from(snow.to_bits()) << 32 | u64::from(open.to_bits()), Relaxed);
}

/// The rain as our sound thread is to make it: none while the script stands still (the pause menu, the map, a load).
pub(crate) fn how() -> How {
    let now = NOW.load(Relaxed);
    let open = f32::from_bits(SNOW.load(Relaxed) as u32);
    let on = [On::Nothing, On::Him, On::Open, On::Roof][(now & 3) as usize];
    How { hard: f32::from_bits((now >> 32) as u32), on: if crate::paused() { On::Nothing } else { on }, strength: open * crate::settings::haptics_rain() }
}

/// The snow.
pub(crate) fn snow() -> How {
    let snow = SNOW.load(Relaxed);
    let strength = f32::from_bits(snow as u32) * crate::settings::haptics_snow();
    How { hard: f32::from_bits((snow >> 32) as u32), strength, ..how() }
}

/// What the title says of it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Says {
    /// How hard rain and snow fall, by the number that is asked for or by the weather; and how much of it is snow.
    falls: f32,
    asked: bool,
    snow: f32,
}

impl Says {
    /// How hard it rains and how hard it snows; below [`DROPS`] neither is told of.
    fn each(self) -> [f32; 2] {
        [1.0 - self.snow, self.snow].map(|part| ((self.falls * part - DROPS) / (1.0 - DROPS)).max(0.0))
    }
}

/// How hard it rains in the weather in this place among the records.
fn of(records: usize, count: u32, i: i32) -> Option<f32> {
    let i = u32::try_from(i).ok().filter(|&i| i < count)?;
    match peek::<usize>(records + i as usize * RECORD + NUMBERS)? {
        0 => Some(0.0),
        numbers => peek::<f32>(numbers + RAIN).filter(|r| r.is_finite()).map(|r| r.max(0.0)),
    }
}

/// None: it cannot be read, or not now.
fn says(base: usize) -> Option<Says> {
    let part = |x: f32| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let [asked, _, snow] = peek::<[f32; 3]>(base + ASKED)?;
    if asked.is_finite() && asked >= 0.0 {
        return Some(Says { falls: part(asked), asked: true, snow: part(snow) });
    }
    let (count, records) = (peek::<u32>(base + COUNT)?, peek::<usize>(base + RECORDS)?);
    if !(18..=512).contains(&count) {
        return None;
    }
    let [first, next, way] = peek::<[u32; 3]>(base + SHOWN)?;
    let [over, lasts, left] = peek::<[u32; 3]>(base + OVER)?;
    let mut falls = of(records, count, first as i32)?;
    for (i, way) in [(next as i32, f32::from_bits(way)), (over as i32, 1.0 - f32::from_bits(left) / f32::from_bits(lasts))] {
        if i >= 0 {
            falls += (of(records, count, i)? - falls) * part(way);
        }
    }
    Some(Says { falls: part(falls), asked: false, snow: part(snow) })
}

/// The resulting state for the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Is {
    Unknown,
    Dry,
    /// Wet, but no drops yet.
    Wet,
    Falls(On),
    Inside,
    Roof,
    /// Disabled in the options for a car of this kind, or disabled while it is moving.
    Unwanted,
    Drives,
    Under,
    /// The game is loading, or is transferring the player to another place.
    Away,
}

impl Is {
    fn name(self) -> &'static str {
        match self {
            Is::Unknown => "not told by the game",
            Is::Dry => "none",
            Is::Wet => "too light to be felt",
            Is::Falls(On::Him) => "on him",
            Is::Falls(On::Open) => "on him, in an open vehicle",
            Is::Falls(On::Roof) => "on the roof",
            Is::Falls(On::Nothing) => "nowhere",
            Is::Inside => "none, indoors",
            Is::Roof => "none, under a roof",
            Is::Unwanted => "none, off in this car",
            Is::Drives => "none, he drives",
            Is::Under => "none, under water",
            Is::Away => "none, the game loads",
        }
    }
}

/// The rain intensity, the resulting state, and how many of [`INSIDE`] report the player as indoors. No more
/// queries than necessary are made. `sits`: in a vehicle; the cover above the player is then determined later.
fn look(api: &Api, base: usize, sits: bool) -> (Option<Says>, Is, usize) {
    let says = says(base);
    let is = match says {
        None => Is::Unknown,
        Some(s) if s.falls < 0.02 => Is::Dry,
        Some(s) if s.each() == [0.0; 2] => Is::Wet,
        Some(_) => Is::Falls(On::Him),
    };
    let inside = INSIDE.iter().filter(|&&at| peek::<u8>(base + at) == Some(1)).count();
    if is != Is::Falls(On::Him) {
        return (says, is, inside);
    }
    let is = if crate::watch::taken(api) {
        Is::Away
    } else if inside >= 2 {
        Is::Inside
    } else if sits {
        Is::Falls(On::Roof)
    } else if api.has(PLAYER_PED_ID) && crate::watch::under(api, api.ask(PLAYER_PED_ID, &[])) {
        Is::Under
    } else {
        is
    };
    (says, is, inside)
}

/// What was last told in the log.
struct Told {
    last: Option<(u64, Is, f32)>,
    lines: u32,
}

impl Told {
    /// Whether this is news: something else than before, and not right after it.
    fn step(&mut self, at: u64, is: Is, falls: f32) -> bool {
        let news = self.last.is_none_or(|(then, was, fell)| at.saturating_sub(then) >= TELLS && (is != was || (falls - fell).abs() >= 0.25));
        if !news || self.lines >= 300 {
            return false;
        }
        (self.last, self.lines) = (Some((at, is, falls)), self.lines + 1);
        true
    }

    /// Whether one more line may be told, that is no news.
    fn more(&mut self) -> bool {
        self.lines += 1;
        self.lines <= 300
    }
}

/// The last observed state, and the cover above the player.
struct Now {
    looked: u64,
    frame: u64,
    says: Option<Says>,
    is: Is,
    inside: usize,
    cover: Cover,
    open: f32,
    /// The player's seat, what the vehicle has above the player, and whether the last ray was cast for that.
    seat: Option<Seat>,
    top: Top,
    turn: bool,
    /// When the cover above the player was last reported in the log.
    over: u64,
    /// Whether the player's vehicle is moving, and since when it has been stationary (ms).
    drives: bool,
    stood: u64,
    /// Whether snow lies outside; and what the log was told of that.
    white: bool,
    told_white: Option<bool>,
}

impl Now {
    const NEW: Self =
        Self { looked: 0, frame: 0, says: None, is: Is::Unknown, inside: 0, cover: Cover::NEW, open: 1.0, seat: None, top: Top::NEW, turn: false, over: 0, drives: false, stood: 0, white: false, told_white: None };

    /// One frame at this time (ms): what is told in the log of it.
    fn step(&mut self, api: &Api, base: usize, at: u64, told: &mut Told) -> Option<String> {
        if at.saturating_sub(self.looked) >= EVERY {
            self.looked = at;
            self.seat = crate::top::seat(api);
            (self.says, self.is, self.inside) = look(api, base, self.seat.is_some());
            match self.seat {
                // Only while it falls, and would be felt.
                Some(seat) if matches!(self.is, Is::Falls(_)) && wanted(self.says) != [false; 2] => self.top.look(api, seat),
                _ => self.top.rest(),
            }
            let (white, numbers) = white(base);
            self.white = white;
            if self.told_white.replace(white) != Some(white) {
                tracing::info!("haptics: {} snow on the ground ({numbers:?})", if white { "there is" } else { "no" });
            }
        }
        let dt = at.saturating_sub(std::mem::replace(&mut self.frame, at)) as f32 / 1000.0;
        let s = self.says.unwrap_or(Says { falls: 0.0, asked: false, snow: 0.0 });
        // Snow under the player's feet: as much lies there as could fall there.
        let walks = self.white && self.inside < 2 && self.seat.is_none() && crate::settings::haptics_crunch() > 0.0;
        let [rains, snows] = if matches!(self.is, Is::Falls(_)) { wanted(self.says) } else { [false; 2] };
        // Only where any of it would be felt, and not under a parachute: its canopy would stop the ray.
        let who = if (walks || rains || snows) && !crate::chute::now().0 { who(api, self.seat) } else { None };
        if let Some(seat) = self.seat && matches!(self.is, Is::Falls(_)) {
            // One ray per frame: they alternate, or all check the vehicle's top while the cover above it is not needed.
            let above = rains || snows && self.top.open();
            self.turn = Top::unsure(&seat) && (rains || snows) && !(self.turn && above);
            self.top.step(api, who.filter(|_| self.turn).map(|w| w.0), dt);
            self.is = Is::Falls(if self.top.open() || !Top::unsure(&seat) { On::Open } else { On::Roof });
            if let Some(line) = self.top.news() {
                tracing::info!("haptics: {line}");
            }
        } else {
            self.turn = false;
        }
        let mutes = self.mutes(at);
        let (on, each) = if let (Is::Falls(on), None) = (self.is, mutes) { (on, s.each()) } else { (On::Nothing, [0.0; 2]) };
        // Snow on a roof is not felt.
        let who = who.filter(|_| walks || mutes.is_none() && (rains || snows && on != On::Roof));
        self.open = match who {
            Some((middle, through)) => {
                let round = if self.seat.is_some() { 1.0 } else { 0.5 };
                self.cover.step(api, middle, through, (!self.turn).then_some(round), dt)
            }
            None => {
                self.cover = Cover::NEW;
                1.0
            }
        };
        tell(each, on, self.open);
        LIES.store(if walks { self.open } else { 0.0 }.to_bits(), Relaxed);
        let is = if on != On::Nothing && self.open < UNDER { Is::Roof } else { mutes.unwrap_or(self.is) };
        // Also every half minute, so that the cover above the player can be determined from the log.
        if !told.step(at, is, s.falls) && (who.is_none() || on == On::Nothing && !walks || at.saturating_sub(self.over) < 30_000 || !told.more()) {
            return None;
        }
        self.over = at;
        let mut over = who.map_or(String::new(), |(middle, through)| format!("; {}", self.cover.tells(api, middle, through)));
        if on != On::Nothing {
            over += &Some(self.top.tells()).filter(|t| !t.is_empty()).map_or(String::new(), |t| format!("; {t}"));
        }
        Some(self.line(s, is.name(), &over))
    }

    /// Why falling rain or snow is not felt in the player's car, if so: as configured for closed and for open cars.
    /// A boat, a helicopter or a plane counts as closed if it has a cabin, and is handled as on foot without one.
    fn mutes(&mut self, at: u64) -> Option<Is> {
        // It drives from 1.5 m/s on, and stands once it was slower than 0.7 for a second: not on and off in a jam.
        let speed = crate::ride::speed().unwrap_or(0.0);
        if speed > 0.7 {
            self.stood = at;
        }
        self.drives = speed > 1.5 || self.drives && at.saturating_sub(self.stood) < 1000;
        let (Some(seat), Is::Falls(on)) = (self.seat, self.is) else { return None };
        if on != On::Roof && seat.kind != crate::ride::Kind::Other {
            return None;
        }
        use crate::settings::InACar::*;
        match crate::settings::haptics_in_a_car(on != On::Roof) {
            Off => Some(Is::Unwanted),
            Standing if self.drives => Some(Is::Drives),
            _ => None,
        }
    }

    fn line(&self, s: Says, is: &str, over: &str) -> String {
        let by = if s.asked { "asked for" } else { "by the weather" };
        format!("haptics: rain {:.2}, {is} ({by}; snow {:.2}; inside {} of 4{over})", s.falls, s.snow, self.inside)
    }
}

/// Whether rain and snow would be felt, as they currently fall and with the configured options.
fn wanted(says: Option<Says>) -> [bool; 2] {
    let [rain, snow] = says.map_or([0.0; 2], Says::each);
    [rain > 0.0 && crate::settings::haptics_rain() > 0.0, snow > 0.0 && crate::settings::haptics_snow() > 0.0]
}

/// The position of the player's centre, and what a ray from there must pass through: the vehicle or the player.
fn who(api: &Api, seat: Option<Seat>) -> Option<([f32; 3], [u64; 2])> {
    if !crate::cover::there(api) || ![PLAYER_PED_ID, COORDS].iter().all(|&id| api.has(id)) {
        return None;
    }
    let me = Some(api.ask(PLAYER_PED_ID, &[])).filter(|me| *me != [0; 2])?;
    // A vector is x and y in the first cell, z in the second.
    let [xy, z] = api.ask(COORDS, &[me[0], me[1], 1]);
    let through = seat.map(|s| s.vehicle).filter(|v| *v != [0; 2]).unwrap_or(me);
    Some(([xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits), through))
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api) {
    static NOW: Mutex<Now> = Mutex::new(Now::NEW);
    static TOLD: Mutex<Told> = Mutex::new(Told { last: None, lines: 0 });
    if !crate::haptics::plays() || crate::settings::haptics_rain() == 0.0 && crate::settings::haptics_snow() == 0.0 && crate::settings::haptics_crunch() == 0.0 {
        LIES.store(0, Relaxed);
        return tell([0.0; 2], On::Nothing, 1.0);
    }
    let _timed = crate::cost::Timed::start(crate::cost::Site::Rain);
    // SAFETY: only reads the clock.
    let at = unsafe { GetTickCount64() };
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(line) = now.step(api, crate::title::base(), at, &mut told) {
        tracing::info!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    /// The title's numbers for it, in an image of nothing else.
    struct Image {
        base: usize,
        records: Box<[[usize; RECORD / 8]; 20]>,
        _numbers: Vec<Box<[f32; 8]>>,
    }

    impl Image {
        /// Weathers 17, 18 and 19 rain this hard, 3 has none of these numbers.
        fn new(rains: [f32; 3]) -> Self {
            // SAFETY: memory of our own.
            let base = unsafe { VirtualAlloc(std::ptr::null(), 0xAB5_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
            assert_ne!(base, 0);
            let numbers: Vec<_> = [0.0].into_iter().chain(rains).map(|r| Box::new(std::array::from_fn(|i| if i * 4 == RAIN { r } else { 9.0 }))).collect();
            let mut records = Box::new([[0; RECORD / 8]; 20]);
            for (i, r) in records.iter_mut().enumerate().filter(|r| r.0 != 3) {
                r[NUMBERS / 8] = numbers[i.saturating_sub(16)].as_ptr() as usize;
            }
            let image = Image { base, records, _numbers: numbers };
            image.put(COUNT, 20u32);
            image.put(RECORDS, image.records.as_ptr() as usize);
            image.put(ASKED, [-1.0f32, 0.0, -1.0]);
            image.weather(0, -1, 0.0, (-1, 0.0, 0.0));
            image
        }

        fn put<T>(&self, at: usize, is: T) {
            // SAFETY: the memory above; plain numbers.
            unsafe { ((self.base + at) as *mut T).write_unaligned(is) };
        }

        fn weather(&self, first: i32, next: i32, way: f32, over: (i32, f32, f32)) {
            self.put(SHOWN, [first as u32, next as u32, way.to_bits()]);
            self.put(OVER, [over.0 as u32, over.1.to_bits(), over.2.to_bits()]);
        }

        fn falls(&self) -> Option<f32> {
            says(self.base).map(|s| s.falls)
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            // SAFETY: ours, and nothing leads to it any more.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    const NONE: (i32, f32, f32) = (-1, 0.0, 0.0);

    #[test]
    fn it_rains_as_the_weathers_on_screen_have_it() {
        let image = Image::new([0.8, 0.4, 1.6]);
        let now = |first, next, way, over| {
            image.weather(first, next, way, over);
            image.falls().map(|f| (f * 1000.0).round() / 1000.0)
        };
        assert_eq!(now(0, -1, 0.0, NONE), Some(0.0));
        assert_eq!(now(17, -1, 0.7, NONE), Some(0.8), "no other comes");
        assert_eq!((now(17, 18, 0.25, NONE), now(0, 17, 0.5, NONE), now(17, 0, 1.0, NONE)), (Some(0.7), Some(0.4), Some(0.0)));
        assert_eq!((now(17, 18, f32::NAN, NONE), now(17, 0, 7.0, NONE)), (Some(0.8), Some(0.0)));
        // One over them: a quarter of its way is done; and it is there.
        assert_eq!((now(0, -1, 0.0, (17, 4000.0, 3000.0)), now(18, 0, 0.5, (17, 4000.0, 0.0))), (Some(0.2), Some(0.8)));
        assert_eq!((now(19, -1, 0.0, NONE), now(3, -1, 0.0, NONE)), (Some(1.0), Some(0.0)), "no more than all, and a weather without numbers");
        // What is no weather, or a table that is just made: not known.
        assert_eq!((now(20, -1, 0.0, NONE), now(-1, -1, 0.0, NONE), now(17, 99, 0.5, NONE)), (None, None, None));
        image.weather(17, -1, 0.0, NONE);
        for count in [0u32, 17, 513] {
            image.put(COUNT, count);
            assert_eq!(image.falls(), None);
        }
        image.put(COUNT, 20u32);
        for wrong in [0usize, 0x10, 0x7FFF_0000_0000] {
            image.put(RECORDS, wrong);
            assert_eq!(image.falls(), None);
        }
    }

    #[test]
    fn what_is_asked_for_counts_before_the_weather() {
        let image = Image::new([0.8, 0.4, 1.0]);
        image.weather(17, -1, 0.0, NONE);
        for (asked, falls) in [(0.3, 0.3), (0.0, 0.0), (1.3, 1.0), (-1.0, 0.8), (f32::NAN, 0.8)] {
            image.put(ASKED, [asked, 5.0, -1.0]);
            assert_eq!((image.falls(), says(image.base).unwrap().snow), (Some(falls), 0.0), "{asked}");
        }
    }

    /// The whole of it, with a game that answers.
    #[test]
    fn it_falls_where_he_is() {
        static UNDER: AtomicU64 = AtomicU64::new(0);
        static LOADS: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, _| match id {
            PLAYER_PED_ID => Some([7, 1]),
            0xAC66_D0CB_3FDB_7965 => Some([UNDER.load(Relaxed), 0]),
            0x6F9A_64F3_8E2B_40A7 => Some([LOADS.load(Relaxed), 0]),
            _ => None,
        }));
        let image = Image::new([0.8, 0.1, 1.0]);
        let now = |sits: bool| look(&api, image.base, sits).1;
        assert_eq!(now(false), Is::Dry);
        image.weather(18, -1, 0.0, NONE);
        assert_eq!(now(false), Is::Wet);
        image.weather(17, -1, 0.0, NONE);
        assert_eq!(now(false), Is::Falls(On::Him));
        // One of the four is not enough.
        image.put(INSIDE[1], 1u8);
        assert_eq!(now(false), Is::Falls(On::Him));
        image.put(INSIDE[3], 1u8);
        assert_eq!(now(false), Is::Inside);
        INSIDE.iter().for_each(|&at| image.put(at, 0u8));
        UNDER.store(1, Relaxed);
        assert_eq!(now(false), Is::Under);
        assert_eq!(now(true), Is::Falls(On::Roof));
        LOADS.store(1, Relaxed);
        assert_eq!(now(false), Is::Away);
        LOADS.store(0, Relaxed);
        // The weather mod's snow is rain that falls as snow.
        image.put(ASKED, [0.7f32, 0.0, 1.0]);
        assert_eq!(now(true), Is::Falls(On::Roof));
        let each = |falls: f32, snow: f32| Says { falls, asked: true, snow }.each().map(|x| (x * 100.0).round());
        assert_eq!([each(0.59, 1.0), each(0.84, 1.0), each(0.59, 0.0), each(0.1, 1.0), each(1.0, 0.5)], [[0.0, 52.0], [0.0, 81.0], [52.0, 0.0], [0.0, 0.0], [41.0, 41.0]]);
        image.put(COUNT, 0u32);
        image.put(ASKED, [-1.0f32, 0.0, -1.0]);
        assert_eq!(now(false), Is::Unknown);
    }

    #[test]
    fn the_sound_thread_gets_what_was_told() {
        let [rain, snows] = [crate::settings::haptics_rain(), crate::settings::haptics_snow()];
        for on in [On::Him, On::Open, On::Roof, On::Nothing] {
            tell([0.625, 0.25], on, 1.0);
            assert_eq!([how(), snow()].map(|h| (h.hard, h.on, h.strength)), [(0.625, on, rain), (0.25, on, snows)]);
        }
        // Half under a roof.
        tell([0.625, 0.25], On::Him, 0.5);
        assert_eq!([how().strength, snow().strength], [rain / 2.0, snows / 2.0]);
        tell([0.0; 2], On::Nothing, 1.0);
    }

    /// In from the open under a canopy, by car under a bridge, then snow: what the sound thread and the log hear of it.
    #[test]
    fn it_ends_under_a_roof_and_comes_back_after_it() {
        use crate::cover::tests::{ROOF, title};
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            crate::ride::VEHICLE_USING => Some([9, 1]),
            COORDS => Some([u64::from(0f32.to_bits()), u64::from(5f32.to_bits())]),
            _ => crate::top::tests::title(id, cells).or_else(|| title(id, cells)),
        }));
        // Another test's parachute is open for a moment longer.
        while crate::chute::now().0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let image = Image::new([0.8, 0.1, 1.0]);
        image.weather(17, -1, 0.0, NONE);
        let (mut now, mut told, mut at) = (Now::NEW, Told { last: None, lines: 0 }, 100_000u64);
        let mut plays = |roof: f32, drives: bool, seconds: f32| {
            crate::title::as_if(drives, (0, 0), [None; 2]);
            *ROOF.lock().unwrap() = (-9.0, 9.0, 5.0 + 1.1 + roof, if roof > 0.0 { 1 } else { 0 });
            let mut lines = vec![];
            for _ in 0..(seconds * 30.0) as usize {
                at += 33;
                lines.extend(now.step(&api, image.base, at, &mut told));
            }
            (how().strength / crate::settings::haptics_rain(), how().on, snow().hard > 0.0, lines)
        };
        let (strength, on, snows, lines) = plays(0.0, false, 6.0);
        assert_eq!((strength, on, snows, &lines[0][..]), (1.0, On::Him, false, "haptics: rain 0.80, on him (by the weather; snow 0.00; inside 0 of 4; over him 0.0 0.0 0.0 0.0 0.0 m, with leaves 0.0)"));
        let (strength, on, _, lines) = plays(3.0, false, 0.6);
        assert_eq!((strength, on, lines.len()), (0.0, On::Him, 1), "{lines:?}");
        assert!(lines[0].contains("none, under a roof") && lines[0].contains("over him 3.0 3.0 3.0 3.0 3.0 m"), "{lines:?}");
        assert_eq!(plays(0.0, false, 0.6).0, 1.0);
        // By car: on its roof, and none of it under the bridge. What is told once more each half minute.
        assert!(matches!(plays(0.0, true, 1.0), (1.0, On::Roof | On::Open, ..)));
        assert_eq!(plays(6.0, true, 1.0).0, 0.0);
        assert!((3..=5).contains(&plays(6.0, true, 100.0).3.len()));
        // Snow is told of as such, and also ends under a roof.
        image.put(ASKED, [0.84f32, 0.0, 1.0]);
        assert!(matches!(plays(0.0, false, 2.0), (1.0, On::Him, true, _)) && how().hard == 0.0 && snow().strength == crate::settings::haptics_snow());
        plays(3.0, false, 1.0);
        assert_eq!(snow().strength, 0.0);
        // Snowfall has stopped and the snow lies: underfoot outdoors, not under a roof, in a car or in a building.
        assert_eq!(lies(), 0.0);
        let ground = vec![0u32; 0x300].into_boxed_slice();
        image.put(ASKED, [0.0f32, 0.0, 0.0]);
        image.put(GROUND, ground.as_ptr() as usize);
        let put = |of: usize, is: u32| unsafe { (ground.as_ptr().byte_add(of) as *mut u32).write_volatile(is) };
        put(LAID, 2);
        put(MADE, 7);
        plays(0.0, false, 1.0);
        assert_eq!(lies(), 0.0, "not all of the ground");
        put(WHITE, 1);
        let is = plays(0.0, false, 1.0);
        assert_eq!((lies(), is.1, how().hard, snow().hard), (1.0, On::Nothing, 0.0, 0.0));
        assert!(is.3.iter().all(|l| l.contains(", none (")), "{:?}", is.3);
        plays(3.0, false, 1.0);
        assert_eq!(lies(), 0.0);
        plays(0.0, false, 1.0);
        assert_eq!(lies(), 1.0);
        plays(0.0, true, 0.3);
        assert_eq!(lies(), 0.0);
        INSIDE[..2].iter().for_each(|&at| image.put(at, 1u8));
        plays(0.0, false, 0.5);
        assert_eq!(lies(), 0.0);
        INSIDE.iter().for_each(|&at| image.put(at, 0u8));
        put(LAID, 0);
        plays(0.0, false, 0.5);
        assert_eq!(lies(), 0.0, "it has melted");
        tell([0.0; 2], On::Nothing, 1.0);
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// Rain and snow in every vehicle the player can sit in: the values that the sound thread receives.
    #[test]
    fn it_falls_on_him_where_nothing_is_over_him() {
        use crate::cover::tests::{ROOF, title};
        use crate::top::tests::{OVER, SAYS, Thing};
        static MODEL: AtomicU64 = AtomicU64::new(0);
        static SAT: AtomicU64 = AtomicU64::new(0);
        static RAYS: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            crate::ride::VEHICLE_USING => Some([SAT.load(Relaxed) * 9, SAT.load(Relaxed)]),
            0x6DEF_2C9A_2589_560C => Some([MODEL.load(Relaxed), 0]),
            COORDS => Some([0, u64::from(5f32.to_bits())]),
            0x5CE1_AA79_C886_F927 => {
                RAYS.fetch_add(1, Relaxed);
                title(id, cells)
            }
            _ => crate::top::tests::title(id, cells).or_else(|| title(id, cells)),
        }));
        while crate::chute::now().0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
        let image = Image::new([0.8, 0.1, 1.0]);
        let (mut now, mut told, mut at) = (Now::NEW, Told { last: None, lines: 0 }, 100_000u64);
        let last = std::cell::RefCell::new(String::new());
        // Rain and snow in turn, so many seconds of each: where it falls, and how much of it.
        let mut falls = |snow: bool, seconds: f32| {
            image.put(ASKED, [0.9f32, 0.0, if snow { 1.0 } else { 0.0 }]);
            let mut most = 0;
            for _ in 0..(seconds * 30.0) as usize {
                at += 33;
                let rays = RAYS.load(Relaxed);
                match now.step(&api, image.base, at, &mut told) {
                    Some(line) => *last.borrow_mut() = line,
                    None => most = most.max(RAYS.load(Relaxed) - rays),
                }
            }
            assert!(most <= 1, "{most} rays in a frame");
            let (is, lies) = (if snow { super::snow() } else { how() }, now.open);
            assert_eq!(is.hard > 0.0, true);
            (is.on, lies)
        };
        // The title's values (has a roof, roof folds, roof state), what is above the player, and how high a bridge is.
        let car = |says: [u32; 3], over: &[Thing], bridge: bool| {
            SAYS[2..].iter().zip(says).for_each(|(to, is)| to.store(is, Relaxed));
            *OVER.lock().unwrap() = over.to_vec();
            *ROOF.lock().unwrap() = (-9.0, 9.0, 12.0, u32::from(bridge));
        };
        let sits = |id: u64, drives: bool| {
            (SAT.store(1, Relaxed), MODEL.store(id, Relaxed), SAYS[0].store(1, Relaxed));
            SAYS[1].store(drives.into(), Relaxed);
        };
        let other = |list: &[u64]| *list.iter().find(|id| !crate::models::JETSKIS.contains(id)).unwrap();
        let top: Thing = ([-0.8, 0.8], [-1.0, 1.0], 6.0);
        // On foot.
        car([0; 3], &[], false);
        assert_eq!((falls(false, 1.0), falls(true, 1.0)), ((On::Him, 1.0), (On::Him, 1.0)));
        // A closed car: rain on its roof, no snow, not even briefly while the player gets in.
        sits(1, true);
        car([1, 1, 0], &[top], false);
        assert_eq!((falls(true, 0.2), falls(true, 3.0), falls(false, 3.0)), ((On::Roof, 1.0), (On::Roof, 1.0), (On::Roof, 1.0)));
        // Its top goes down on the way.
        car([1, 1, 1], &[], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 0.2).0), (On::Roof, On::Roof));
        car([1, 1, 2], &[], false);
        assert_eq!((falls(false, 0.2), falls(true, 3.0)), ((On::Open, 1.0), (On::Open, 1.0)));
        // Under a bridge with it, and out again.
        car([1, 1, 2], &[], true);
        assert_eq!((falls(false, 2.0), falls(true, 1.0)), ((On::Open, 0.0), (On::Open, 0.0)));
        car([1, 1, 2], &[], false);
        assert_eq!(falls(true, 2.0), (On::Open, 1.0));
        // A buggy with bars; a motorcycle; helicopters without a cabin and with one; a pickup's bed.
        car([0; 3], &[([-0.8, 0.8], [0.1, 0.18], 6.0)], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Open, On::Open));
        sits(crate::models::MOTORCYCLES[0], true);
        car([1, 0, 0], &[], false);
        assert_eq!((falls(false, 0.2).0, falls(true, 0.2).0), (On::Open, On::Open));
        sits(other(&crate::models::HELICOPTERS), true);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Open, On::Open));
        car([1, 0, 0], &[top], false);
        assert_eq!((falls(false, 3.0).0, falls(true, 3.0).0), (On::Roof, On::Roof));
        sits(1, false);
        car([1, 0, 0], &[], false);
        assert_eq!((falls(false, 0.2).0, falls(true, 3.0).0), (On::Roof, On::Open));
        sits(1, true);
        assert_eq!(falls(true, 3.0).0, On::Roof, "he drives, and the title has a roof there");
        // The log hears what each of the two says.
        falls(false, 40.0);
        let line = last.borrow().clone();
        assert!(["on the roof", "top: rays open (0 of 5 covered", "by the title a roof, they do not agree"].iter().all(|part| line.contains(part)), "{line}");
        // Out of it.
        SAT.store(0, Relaxed);
        SAYS.iter().for_each(|s| s.store(0, Relaxed));
        assert_eq!(falls(false, 1.0), (On::Him, 1.0));
        car([0; 3], &[], false);
        tell([0.0; 2], On::Nothing, 1.0);
    }

    /// Options for a closed and an open car: off, until it drives off, always; motorcycles and boats unaffected.
    #[test]
    fn a_car_has_the_rain_he_chose() {
        use crate::ride::Kind;
        use crate::settings::{self, HAPTICS_CLOSED, HAPTICS_OPEN};
        let mut now = Now::NEW;
        let seat = |kind| Some(crate::top::Seat { me: [7, 1], vehicle: [9, 1], kind, drives: true });
        let mut at = 10_000;
        // As it goes on for so long at this speed.
        let mut goes = |now: &mut Now, kind, on, speed: f32, ms: u64| {
            crate::ride::as_if_at(speed);
            (now.seat, now.is) = (seat(kind), Is::Falls(on));
            (0..=ms / 33).map(|_| { at += 33; now.mutes(at) }).last().unwrap()
        };
        settings::to_default(HAPTICS_CLOSED);
        settings::to_default(HAPTICS_OPEN);
        // As at first: closed, only while it stands; not on and off as it creeps in a jam; open, always.
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 0.0, 100), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 1.0, 100), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 12.0, 100), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 1.0, 5000), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, -0.2, 500), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 0.0, 700), None);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 30.0, 100), None);
        settings::step(HAPTICS_OPEN, -1);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 30.0, 100), Some(Is::Drives));
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 0.0, 1500), None);
        settings::step(HAPTICS_OPEN, -1);
        assert_eq!(goes(&mut now, Kind::Other, On::Open, 0.0, 1500), Some(Is::Unwanted));
        settings::step(HAPTICS_CLOSED, 1);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, 30.0, 100), None);
        // Not these; and a speed that is not known is none.
        for kind in [Kind::Motorcycle, Kind::Boat, Kind::Helicopter] {
            assert_eq!(goes(&mut now, kind, On::Open, 30.0, 100), None);
        }
        settings::to_default(HAPTICS_CLOSED);
        settings::to_default(HAPTICS_OPEN);
        assert_eq!(goes(&mut now, Kind::Other, On::Roof, f32::NAN, 1500), None);
        // On foot.
        (now.seat, now.is) = (None, Is::Falls(On::Him));
        assert_eq!(now.mutes(at), None);
    }

    #[test]
    fn the_log_hears_of_it_at_times() {
        let mut told = Told { last: None, lines: 0 };
        let him = Is::Falls(On::Him);
        let steps = [(1000, Is::Dry, 0.0), (2000, him, 0.3), (6000, him, 0.3), (12_000, him, 0.5), (13_000, him, 0.6), (14_000, Is::Inside, 0.6), (17_000, him, 0.6), (18_000, Is::Inside, 0.6)];
        assert_eq!(steps.map(|(at, is, falls)| told.step(at, is, falls)), [true, false, true, false, true, false, false, true]);
        assert!((0..1000).filter(|&i| told.step(30_000 + i * 6000, if i % 2 == 0 { him } else { Is::Dry }, 0.6)).count() < 300);
    }
}
