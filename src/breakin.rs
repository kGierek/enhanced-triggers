//! Breaking in, read from the title once per frame: when the lock of a vehicle, of a door or of a safe opens.
//! haptics/breakin.rs generates the contact.
//!
//! - A vehicle has a lock status. It changes to "unlocked" when the player opens the lock with a tool or through a
//!   broken window.
//! - The doors of buildings have a flag "locked", read by building_doors.rs. Scripts also lock and unlock doors where
//!   nothing touches the lock, so a change counts only close to the player and with a tool in the player's hand.
//! - A script reports a safe that has been unlocked to the title's robbery system. The call is observed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::breakin::{Does, does};
use crate::haptics::measure::ON;
use crate::vh::Api;

/// GET_VEHICLE_PED_IS_ENTERING (ped, false) -> vehicle; GET_VEHICLE_DOOR_LOCK_STATUS (vehicle) -> int.
const ENTERING: u64 = 0x27C8_5A03_06D9_6E51;
const LOCKS: u64 = 0xB0DB_962C_3798_02EB;
/// The status from which on a vehicle is locked; below it are "none" and "unlocked".
const LOCKED: i32 = 2;
/// _TRIGGER_ROBBERY_ITEM_EVENT_WITH_ENTITY (site, kind, index, entity, ped, event); the kind of a safe, and the event
/// "unlocksafe".
const ROBBERY: u64 = 0xDE5C_317E_1F24_2342;
const SAFE: u32 = 1;
const UNLOCKS: u32 = 0x5900_E392;

/// The vehicle that the player is entering, and its lock status.
#[derive(Clone, Copy)]
struct Vehicle {
    of: [u64; 2],
    status: i32,
}

impl Vehicle {
    /// One frame. Whether the lock has opened since the last one.
    fn step(&mut self, of: [u64; 2], status: i32) -> bool {
        let was = std::mem::replace(self, Self { of, status });
        of != [0; 2] && of == was.of && was.status >= LOCKED && status < LOCKED
    }
}

/// Flags of a door: locked; off its hinges, unless the third flag is set, too.
const SHUT: u32 = 1;
const BROKEN: [u32; 2] = [0x8_0000, 0x20_0000];
/// Largest distance of a door whose lock the player opens (m).
const REACH: f32 = 1.6;

/// The doors near the player, by their handles, and whether each is locked.
struct Doors([(u32, bool); 8], usize);

impl Doors {
    const NEW: Self = Self([(0, false); 8], 0);

    /// One frame of one door. Whether its lock has opened since the last one.
    fn step(&mut self, door: u32, flags: u32) -> bool {
        let locked = flags & SHUT != 0 && flags & (BROKEN[0] | BROKEN[1]) != BROKEN[0];
        match self.0.iter_mut().find(|d| d.0 == door) {
            Some(known) => std::mem::replace(&mut known.1, locked) && !locked,
            None => {
                self.0[self.1 % 8] = (door, locked);
                self.1 += 1;
                false
            }
        }
    }
}

/// Unlocked safes, and the ped that unlocked the last one.
static SAFES: AtomicU32 = AtomicU32::new(0);
static BY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Observer of [`ROBBERY`], on the threads of the game's scripts.
unsafe extern "C" fn robbery(_: u64, cells: *const u64, many: i32, _: *const u64) {
    if many < 8 || cells.is_null() {
        return;
    }
    trace::robbery(cells, many);
    // An entity takes two cells. SAFETY: that many cells, by contract.
    let cell = |i: usize| unsafe { *cells.add(i) };
    if cell(1) as u32 == SAFE && cell(7) as u32 == UNLOCKS {
        BY.iter().zip([cell(5), cell(6)]).for_each(|(to, by)| to.store(by, Relaxed));
        SAFES.fetch_add(1, Release);
    }
}

/// Whether the locks are read: the effect is enabled and has an output.
static READS: AtomicBool = AtomicBool::new(false);

/// Registers for the events of a robbery. Also called in the script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) {
    let _ = api.has(ROBBERY) && api.watch(ROBBERY, robbery);
    trace::watch(api);
}

/// From small.rs, each frame while the effect is enabled.
pub(crate) fn poll(api: &Api, ped: [u64; 2]) {
    static VEHICLE: Mutex<Vehicle> = Mutex::new(Vehicle { of: [0; 2], status: 0 });
    /// When the observers were registered last (ms): a reload drops them. And the number of safes that have been
    /// handled.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    static OPENED: AtomicU32 = AtomicU32::new(0);
    READS.store(true, Relaxed);
    // SAFETY: a plain query.
    let at = unsafe { GetTickCount64() };
    if at.saturating_sub(ASKED.load(Relaxed)) >= 10_000 {
        ASKED.store(at, Relaxed);
        listen(api);
    }
    let holds = crate::title::tool();
    if !crate::title::driving() && api.has(ENTERING) && api.has(LOCKS) {
        let of = api.ask(ENTERING, &[ped[0], ped[1], 0]);
        if of != [0; 2] {
            crate::haptics::seat::enters();
        }
        let status = if of == [0; 2] { 0 } else { api.ask(LOCKS, &of)[0] as i32 };
        let mut vehicle = VEHICLE.lock().unwrap_or_else(|e| e.into_inner());
        let was = *vehicle;
        if vehicle.step(of, status) {
            does(Does::Opens);
        }
        if (was.of, was.status) != (of, status) && was.status.max(status) >= LOCKED {
            tell(format_args!("vehicle {:X}: lock status {} after {} of {:X}, tool {holds}", of[0], status, was.status, was.of[0]));
            trace::listens(1);
        }
    }
    let safes = SAFES.load(Acquire);
    if OPENED.swap(safes, Relaxed) != safes && BY.each_ref().map(|b| b.load(Relaxed)) == ped {
        does(Does::Opens);
    }
    trace::tell(api, at);
}

/// From building_doors.rs, each frame for each door near the player: its handle, its flags and its distance (m).
pub(crate) fn door(door: u32, flags: u32, far: f32) {
    static DOORS: Mutex<Doors> = Mutex::new(Doors::NEW);
    if !READS.load(Relaxed) || !DOORS.lock().unwrap_or_else(|e| e.into_inner()).step(door, flags) {
        return;
    }
    let holds = crate::title::tool();
    let felt = far < REACH && holds;
    tell(format_args!("door {door:X} is unlocked, {far:.1} m away, {:08X} in the hand, tool {holds}{}", crate::title::gun().0, if felt { "" } else { ": no contact" }));
    trace::listens(2);
    if felt {
        does(Does::Opens);
    }
}

/// Diagnostic output, limited to 900 lines.
fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if ON && LINES.fetch_add(1, Relaxed) < 900 {
        tracing::info!("breakin: {what}");
    }
}

/// Diagnostic builds: what the title and its scripts do while a lock, a safe, a keypad or a meter that fills is in use,
/// to identify the signals of the scenes that have no contacts yet. Calls are recorded on the threads of the game's
/// scripts and reported from the frame; haptics/probe.rs lists the sounds of the same time.
mod trace {
    use super::*;
    use crate::trigger::HOTWIRE;

    /// What is reported of a call: its arguments, for some natives with the sounds after it; or the value of a meter,
    /// from its result or from the argument with this index.
    #[derive(Clone, Copy)]
    enum Tells {
        Given,
        Heard,
        Gave,
        Meter(usize),
    }
    use Tells::*;

    const NATIVES: [(&str, u64, Tells); 20] = [
        ("SET_CONTROL_SHAKE", 0xECA7_2F2A_B74C_7793, Given),
        ("STOP_CONTROL_SHAKE", 0xA173_2372_C73E_95CF, Given),
        ("_SET_PAD_TRIGGER_EFFECT", 0x5E0E_983A_5EDC_26DE, Heard),
        ("_CLEAR_PAD_TRIGGER_EFFECT", 0x3C57_127C_15FA_D15A, Given),
        ("_SET_ROBBERY_SAFE_STATE", 0xCC83_D880_123F_409D, Heard),
        ("_TRIGGER_ROBBERY_ITEM_EVENT", 0x1FC7_0F32_9BB6_F5B9, Heard),
        ("_TRIGGER_ROBBERY_ITEM_EVENT_WITH_ENTITY", ROBBERY, Heard),
        ("_GET_LOCK_CODE_INFO", 0x0D3B_02C0_A1B2_C9A8, Heard),
        ("_SET_DOOR_LOCK_STATE", 0x1DE8_79FD_25AF_2169, Given),
        ("_UNLATCH_OBJECT_JOINT", 0xF957_6EEE_796A_546A, Given),
        ("SET_VEHICLE_NEEDS_TO_BE_HOTWIRED", 0xE645_C633_8528_5F13, Given),
        ("_TRIGGER_PED_VEHICLE_LOCK_ACTION", 0x45CA_593B_9138_1B6F, Heard),
        ("_BREACH_DOOR", 0x5141_0BD0_4F41_FE3C, Heard),
        ("_REGISTER_PAGE_CALLBACK", 0x6798_EC4C_B000_A1CB, Heard),
        ("_SET_PLAYER_ACTION_PROMPT_KEY_MASH_PARAMS", 0xD5BE_0FA9_96E3_E704, Heard),
        ("_SET_PLAYER_ACTION_PROMPT_KEY_RHYTHM_PARAMS", 0x8858_FA4D_ABAF_01CF, Heard),
        ("_GET_PLAYER_HOLD_PROGRESS", 0xBF38_FE57_EEE3_BFBE, Gave),
        ("_GET_MINIGAME_INTERACTION_PROGRESS", 0x1B7E_4CAC_5E23_FB0F, Gave),
        ("_SET_PLAYER_ACTION_PROMPT_PROGRESS", 0x45D6_8581_4FA0_2FEC, Meter(1)),
        ("_AUDIO_SOUNDBANK_SOUND_SET_VARIABLE_FLOAT", 0xEF0D_ACEE_0FEC_2E10, Meter(2)),
    ];
    /// SCRIPT_THREAD_ITERATOR_RESET (); SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID () -> int, 0 at the end;
    /// GET_NAME_OF_SCRIPT_WITH_THIS_ID (thread) -> hash.
    const RESET: u64 = 0x2327_97B2_C6C7_D147;
    const NEXT: u64 = 0x817C_8283_C31C_04E9;
    const NAME: u64 = 0xCA4D_7C2F_8DB3_4762;

    /// A call: which native, its first arguments, and its result.
    #[derive(Clone, Copy)]
    struct Call(usize, [u64; 8], u64);
    static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

    /// Reports per combination of a native and its first two arguments, and combinations per native.
    const EACH: u32 = 3;
    const MANY: usize = 30;
    /// Reports per meter, meters, and reports of all of them.
    const OF_METER: u32 = 20;
    const METERS: usize = 200;
    const OF_ALL: u32 = 300;
    /// Smallest change of a meter that is reported.
    const MOVES: f32 = 0.1;

    unsafe extern "C" fn called(id: u64, cells: *const u64, many: i32, gave: *const u64) {
        let Some(which) = NATIVES.iter().position(|n| n.1 == id) else { return };
        // SAFETY: that many cells and one result, by contract.
        let given = std::array::from_fn(|i| if !cells.is_null() && (i as i32) < many { unsafe { *cells.add(i) } } else { 0 });
        let gave = if gave.is_null() { 0 } else { unsafe { *gave } };
        if let Ok(mut calls) = CALLS.try_lock()
            && calls.len() < 256
        {
            calls.push(Call(which, given, gave));
        }
    }

    pub(super) fn watch(api: &Api) {
        if ON && !crate::vh::slow() {
            // The observer of a robbery passes its calls on itself.
            for (_, id, _) in NATIVES.iter().filter(|n| n.1 != ROBBERY && api.has(n.1)) {
                let _ = api.watch(*id, called);
            }
        }
    }

    /// Number of events, and the kind of the last one: the sounds after it are listed.
    static SCENES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
    pub(super) fn listens(to: u32) {
        SCENES[1].store(to, Relaxed);
        SCENES[0].fetch_add(1, Relaxed);
    }

    pub(super) fn robbery(cells: *const u64, many: i32) {
        if ON {
            // SAFETY: as called.
            unsafe { called(ROBBERY, cells, many, std::ptr::null()) };
        }
    }

    struct Seen {
        calls: Vec<([u32; 3], u32)>,
        meters: Vec<([u32; 3], f32, u32)>,
        moves: u32,
        /// Whether the title has the effect for connecting the wires.
        wires: bool,
        scripts: Vec<u32>,
        read: u64,
    }

    pub(super) fn tell(api: &Api, at: u64) {
        static SEEN: Mutex<Seen> = Mutex::new(Seen { calls: Vec::new(), meters: Vec::new(), moves: 0, wires: false, scripts: Vec::new(), read: 0 });
        if !ON {
            return;
        }
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let calls = std::mem::take(&mut *CALLS.lock().unwrap_or_else(|e| e.into_inner()));
        calls.into_iter().for_each(|call| seen.call(call));
        let wires = crate::title::effects()[1] == Some(HOTWIRE);
        if wires && !seen.wires {
            listens(3);
        }
        seen.wires = wires;
        if at.saturating_sub(seen.read) >= 1000 && [RESET, NEXT, NAME].iter().all(|id| api.has(*id)) {
            seen.read = at;
            seen.scripts(api);
        }
        crate::haptics::probe::breakin(SCENES.each_ref().map(|s| s.load(Relaxed)));
    }

    impl Seen {
        fn call(&mut self, Call(which, given, gave): Call) {
            let (name, _, tells) = NATIVES[which];
            let (key, value) = match tells {
                Given | Heard => {
                    let key = [which as u32, given[0] as u32, given[1] as u32];
                    let place = self.calls.iter().position(|c| c.0 == key).unwrap_or(self.calls.len());
                    if place == self.calls.len() {
                        if self.calls.iter().filter(|c| c.0[0] == key[0]).count() >= MANY {
                            return;
                        }
                        self.calls.push((key, 0));
                    }
                    self.calls[place].1 += 1;
                    let n = self.calls[place].1;
                    if n <= EACH {
                        let given: Vec<String> = given.iter().map(|g| format!("{g:X}")).collect();
                        super::tell(format_args!("{name} ({}) -> {gave:X}", given.join(" ")));
                    }
                    if n == 1 && matches!(tells, Heard) {
                        listens(4);
                    }
                    return;
                }
                Gave => ([which as u32, given[0] as u32, 0], gave),
                Meter(i) => ([which as u32, given[0] as u32, if i > 1 { given[1] as u32 } else { 0 }], given[i]),
            };
            let value = f32::from_bits(value as u32);
            let place = self.meters.iter().position(|m| m.0 == key).unwrap_or(self.meters.len());
            if place == self.meters.len() {
                if place == METERS {
                    return;
                }
                self.meters.push((key, 0.0, 0));
            }
            let meter = &mut self.meters[place];
            if !value.is_finite() || (value - meter.1).abs() < MOVES || meter.2 >= OF_METER || self.moves >= OF_ALL {
                return;
            }
            (meter.1, meter.2, self.moves) = (value, meter.2 + 1, self.moves + 1);
            super::tell(format_args!("{name} {:X} {:X}: {value:.2}", key[1], key[2]));
        }

        /// The scripts that have started or ended since the last time.
        fn scripts(&mut self, api: &Api) {
            let mut now = Vec::new();
            api.ask(RESET, &[]);
            for _ in 0..1024 {
                let id = api.ask(NEXT, &[])[0] as u32;
                if id == 0 {
                    break;
                }
                now.push(api.ask(NAME, &[u64::from(id)])[0] as u32);
            }
            now.sort_unstable();
            now.dedup();
            if !self.scripts.is_empty() {
                let of = |a: &[u32], b: &[u32]| a.iter().filter(|s| !b.contains(s)).map(|s| format!("{s:08X}")).collect::<Vec<_>>().join(" ");
                let (began, ended) = (of(&now, &self.scripts), of(&self.scripts, &now));
                if !(began.is_empty() && ended.is_empty()) {
                    super::tell(format_args!("scripts: started {began}; ended {ended}"));
                }
            }
            self.scripts = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_of_the_entered_vehicle_opens_once() {
        let mut vehicle = Vehicle { of: [0; 2], status: 0 };
        let mut all = |of: &[(u64, i32)]| of.iter().map(|&(of, status)| vehicle.step([of, u64::from(of != 0)], status)).collect::<Vec<_>>();
        // A locked vehicle is opened; an unlocked one; one that is locked meanwhile; and another vehicle.
        assert_eq!(all(&[(0, 0), (5, 7), (5, 7), (5, 1), (5, 1), (0, 0)]), [false, false, false, true, false, false]);
        assert_eq!(all(&[(6, 1), (6, 2), (6, 0), (7, 2), (8, 1), (0, 0), (7, 1)]), [false, false, true, false, false, false, false]);
    }

    #[test]
    fn the_lock_of_a_door_opens_once() {
        let mut doors = Doors::NEW;
        let mut all = |of: &[(u32, u32)]| of.iter().map(|&(door, flags)| doors.step(door, flags)).collect::<Vec<_>>();
        assert_eq!(all(&[(1, 0x41), (2, 0), (1, 0x41), (1, 0x40), (1, 0x40), (2, 0), (1, 0x41)]), [false, false, false, true, false, false, false]);
        // Off its hinges is not locked, whatever the flag says. The oldest of more than eight doors is forgotten.
        assert_eq!(all(&[(3, 0x8_0001), (3, 0)]), [false; 2]);
        assert_eq!(all(&[(4, 1), (5, 1), (6, 1), (7, 1), (8, 1), (9, 1), (1, 0), (9, 0)]), [false, false, false, false, false, false, false, true]);
    }

    #[test]
    fn a_safe_counts_for_the_ped_that_opens_it() {
        let before = SAFES.load(Relaxed);
        let call = |cells: &[u64]| {
            // SAFETY: as many cells as it is told.
            unsafe { robbery(ROBBERY, cells.as_ptr(), cells.len() as i32, std::ptr::null()) };
            SAFES.load(Relaxed) - before
        };
        // Site, kind, index, entity, ped, event.
        assert_eq!(call(&[1, 2, 0, 7, 7, 11, 12, u64::from(UNLOCKS)]), 0, "no safe");
        assert_eq!(call(&[1, 1, 0, 7, 7, 11, 12, 5]), 0, "another event");
        assert_eq!((call(&[1, 1, 0, 7, 7, 11, 12, u64::from(UNLOCKS)]), BY[0].load(Relaxed), BY[1].load(Relaxed)), (1, 11, 12));
    }
}
