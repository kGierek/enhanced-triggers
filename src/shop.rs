//! Purchases in the vehicle workshop, for the effect in haptics/shop.rs.
//!
//! The title's script plays one sound per purchase. src/phone.rs reads the title's list of the sounds that scripts play and passes
//! each new one to [`played`]; its name states the kind of part.
//!
//! Which part was fitted or removed is known from the script's calls of two natives, reported by ViceHook ([`called`]). The
//! slot of a part specifies its kind where the sound does not, and a purchase that only removes a part is recognized as such.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::measure::ON;
use crate::haptics::shop::{Part, bought, in_slot, part, wanted};
use crate::vh::Api;

/// _ADD_MOD_ITEM_TO_VEHICLE and _REMOVE_MOD_ITEM_FROM_VEHICLE (vehicle, item).
const FIT: u64 = 0xF8D9_720A_B963_3C40;
const REMOVE: u64 = 0xBAF4_5734_DD93_7C4E;
/// _GET_VEHICLE_MOD_ITEM_SLOT (item) -> hash of its slot, -1 for an unknown item.
const SLOT: u64 = 0xAC7E_989C_A030_3B7A;

/// Parts fitted to a vehicle and parts removed from it since the last purchase. A part that is fitted and removed again, as for
/// a preview, is in neither list.
#[derive(Default, Debug, PartialEq)]
struct Changes {
    vehicle: [u64; 2],
    fitted: Vec<u32>,
    removed: Vec<u32>,
}

/// Maximum length of these lists.
const MOST: usize = 64;

impl Changes {
    const NONE: Self = Self { vehicle: [0; 2], fitted: Vec::new(), removed: Vec::new() };

    fn step(&mut self, vehicle: [u64; 2], item: u32, fits: bool) {
        if vehicle != self.vehicle {
            *self = Self { vehicle, ..Self::NONE };
        }
        let (to, other) = if fits { (&mut self.fitted, &mut self.removed) } else { (&mut self.removed, &mut self.fitted) };
        if let Some(i) = other.iter().position(|x| *x == item) {
            other.swap_remove(i);
        } else if to.len() < MOST && !to.contains(&item) {
            to.push(item);
        }
    }

    /// The changes so far; the next ones count from here on.
    fn take(&mut self) -> Self {
        let vehicle = self.vehicle;
        std::mem::replace(self, Self { vehicle, ..Self::NONE })
    }

    /// Whether a part was removed and none was fitted.
    fn only_removed(&self) -> bool {
        self.fitted.is_empty() && !self.removed.is_empty()
    }
}

static CHANGES: Mutex<Changes> = Mutex::new(Changes::NONE);

/// Called by ViceHook just after a script of the title has called one of the two natives, on the thread of that script.
unsafe extern "C" fn called(id: u64, cells: *const u64, many: i32, _: *const u64) {
    if cells.is_null() || many < 3 || !matches!(id, FIT | REMOVE) {
        return;
    }
    // SAFETY: that many cells, by contract.
    let [a, b, item] = std::array::from_fn(|i| unsafe { *cells.add(i) });
    if let Ok(mut changes) = CHANGES.try_lock() {
        changes.step([a, b], item as u32, id == FIT);
    }
}

/// The slot of a part; None: unknown.
fn slot(api: &Api, item: u32) -> Option<u32> {
    let slot = if api.has(SLOT) { api.ask(SLOT, &[item.into()])[0] as u32 } else { 0 };
    (slot != 0 && slot != u32::MAX).then_some(slot)
}

/// A script has started the sound `name` of the set or bank `of`. Returns whether it is that of a purchase in the workshop.
pub(crate) fn played(api: &Api, name: u32, of: u32) -> bool {
    let Some(sound) = part(name, of) else { return false };
    if wanted() {
        let changes = CHANGES.lock().unwrap_or_else(|e| e.into_inner()).take();
        let removed = changes.only_removed();
        let items = if removed { &changes.removed } else { &changes.fitted };
        // The first slot that states another kind, or no effect; otherwise the kind of the sound.
        let is = items.iter().filter_map(|item| slot(api, *item)).map(|slot| in_slot(sound, slot)).find(|is| *is != Some(sound)).unwrap_or(Some(sound));
        if let Some(is) = is {
            bought(name, is, removed);
        }
        if ON {
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Last { name, sound, is, changes, at: Instant::now() });
        }
    }
    true
}

/// Registers for the calls that fit and remove parts. Also called in the script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let watched = [FIT, REMOVE].map(|id| api.has(id) && api.watch(id, called));
    if ON && !TOLD.swap(true, Relaxed) {
        tracing::info!("workshop: calls that fit and remove parts are reported: {watched:?}");
    }
}

/// Called by the script once per frame while the effect is enabled.
pub(crate) fn poll(api: &Api) {
    /// When the observers were registered last (ms): a reload drops them.
    static ASKED: AtomicU64 = AtomicU64::new(0);
    // SAFETY: a plain query.
    let at = unsafe { GetTickCount64() };
    if at.saturating_sub(ASKED.load(Relaxed)) >= 10_000 {
        ASKED.store(at, Relaxed);
        listen(api);
    }
    if ON {
        tell(api);
    }
}

/// Diagnostic builds: the last purchase, written to the log once the changes that follow it are known.
struct Last {
    name: u32,
    sound: Part,
    is: Option<Part>,
    changes: Changes,
    at: Instant,
}
static LAST: Mutex<Option<Last>> = Mutex::new(None);
const FOLLOWS: Duration = Duration::from_millis(400);

fn tell(api: &Api) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    let Some(last) = LAST.lock().unwrap_or_else(|e| e.into_inner()).take_if(|last| last.at.elapsed() >= FOLLOWS) else { return };
    if LINES.fetch_add(1, Relaxed) >= 200 {
        return;
    }
    let list = |changes: &Changes| {
        let of = |items: &[u32], sign: char| -> Vec<String> { items.iter().map(|item| format!("{sign}{item:08X} in slot {:08X}", slot(api, *item).unwrap_or(0))).collect() };
        let all = [of(&changes.fitted, '+'), of(&changes.removed, '-')].concat();
        if all.is_empty() { "nothing".into() } else { all.join(", ") }
    };
    // Not taken: these changes also belong to the next purchase.
    let after = CHANGES.lock().map_or_else(|_| String::new(), |changes| list(&changes));
    tracing::info!("workshop: {:08X} ({:?}): changed before it: {}; within {} ms after it: {after}; effect: {:?}", last.name, last.sound, list(&last.changes), FOLLOWS.as_millis(), last.is);
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR: [u64; 2] = [0x11, 0x22];

    #[test]
    fn previews_cancel_out() {
        let mut changes = Changes::NONE;
        for (item, fits) in [(7, false), (1, true), (1, false), (2, true), (2, false), (3, true)] {
            changes.step(CAR, item, fits);
        }
        assert!(changes.fitted == [3] && changes.removed == [7] && !changes.only_removed(), "{changes:?}");
        let taken = changes.take();
        assert!(taken.fitted == [3] && changes == Changes { vehicle: CAR, ..Changes::NONE });
        // The standard part has no item: the last one is only removed.
        changes.step(CAR, 3, false);
        assert!(changes.only_removed());
        // Another vehicle: its own changes.
        changes.step([5, 6], 9, true);
        assert_eq!(changes, Changes { vehicle: [5, 6], fitted: vec![9], removed: vec![] });
    }

    #[test]
    fn calls_of_the_script_are_recorded_and_slots_are_asked_for() {
        let item = 0xDEAD_BEEFu32;
        let calls = |id, cells: &[u64]| unsafe { called(id, cells.as_ptr(), cells.len() as i32, std::ptr::null()) };
        *CHANGES.lock().unwrap() = Changes::NONE;
        calls(FIT, &[CAR[0], CAR[1], u64::from(item) | 0xFFFF_FFFF_0000_0000]);
        calls(REMOVE, &[CAR[0], CAR[1], 4]);
        calls(FIT, &[CAR[0], CAR[1]]);
        calls(SLOT, &[CAR[0], CAR[1], 5]);
        unsafe { called(FIT, std::ptr::null(), 3, std::ptr::null()) };
        assert_eq!(CHANGES.lock().unwrap().take(), Changes { vehicle: CAR, fitted: vec![item], removed: vec![4] });
        let api = crate::vh::fake::game(Box::new(move |id, cells| (id == SLOT).then(|| [if cells == [u64::from(item)] { 0xE6DE_018F } else { u64::MAX }, 0])));
        assert_eq!((slot(&api, item), slot(&api, 4)), (Some(0xE6DE_018F), None));
        assert!(!played(&api, 1, 0x1234) && played(&api, 0xBEA9_036D, 0));
    }
}
