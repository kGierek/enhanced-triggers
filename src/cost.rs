//! How long the mod spends where in the game, for a report of slowness: a line in
//! the log every 30 s with the calls, the time all together and the longest one.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) enum Site {
    /// The title hands its trigger effects to the pad.
    Apply,
    /// The title's vehicle update (the gear is read there).
    Vehicle,
    /// The title asks for the weapon in hand.
    Weapon,
    /// A file written (the reports to the pad pass here).
    Write,
    /// A file read (the pad's input reports pass here).
    Read,
    /// The mod's own script, once a frame.
    Script,
    /// The title's own vehicle update, which the mod's comes after (for comparison).
    GameVehicle,
    /// The script's parts: the menu, the rounds, the vehicle, the gym, fishing.
    Menu,
    Ammo,
    Ride,
    Gym,
    Fishing,
    /// One question to Windows whether memory can be read.
    Check,
    /// The title's lookup of a vehicle's handling, for its gear.
    GearLookup,
    /// The title's controls read (whether the gas is disabled).
    Controls,
    /// The petrol station's menu read.
    Shop,
    /// The vehicle's natives in the script.
    Natives,
    /// The haptics: a frame taken from the title's mixer, on its thread, and what the pad plays made
    /// of it, on ours.
    Mixer,
    Haptics,
    /// Tracking of the player's feet, in the script.
    Steps,
    /// The rain, and what is above the player's head.
    Rain,
}

const N: usize = 21;
const NAMES: [&str; N] = [
    "effects", "vehicle", "weapon", "write", "read", "script", "game's vehicle", "menu", "ammo", "ride", "gym", "fishing",
    "memory check", "gear lookup", "controls", "station menu", "vehicle natives", "mixer", "haptics", "steps", "rain",
];

static CALLS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static TOTAL_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static MAX_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
/// How often memory was checked before it was read (one query to Windows each).
pub(crate) static CHECKS: AtomicU64 = AtomicU64::new(0);

fn origin() -> Instant {
    static AT: OnceLock<Instant> = OnceLock::new();
    *AT.get_or_init(Instant::now)
}

/// Times its site until it is dropped.
pub(crate) struct Timed(Site, u64);

impl Timed {
    pub(crate) fn start(site: Site) -> Self {
        Self(site, origin().elapsed().as_nanos() as u64)
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        let ns = (origin().elapsed().as_nanos() as u64).saturating_sub(self.1);
        let i = self.0 as usize;
        CALLS[i].fetch_add(1, Relaxed);
        TOTAL_NS[i].fetch_add(ns, Relaxed);
        MAX_NS[i].fetch_max(ns, Relaxed);
    }
}

/// The line for the last while, and starts the next one (None: nothing ran).
pub(crate) fn line() -> Option<String> {
    let parts: Vec<String> = (0..NAMES.len())
        .filter_map(|i| {
            let calls = CALLS[i].swap(0, Relaxed);
            let total = TOTAL_NS[i].swap(0, Relaxed);
            let max = MAX_NS[i].swap(0, Relaxed);
            (calls > 0).then(|| format!("{} {calls}x {:.1} ms, longest {:.0} us", NAMES[i], total as f64 / 1e6, max as f64 / 1e3))
        })
        .collect();
    let checks = CHECKS.swap(0, Relaxed);
    (!parts.is_empty()).then(|| format!("time in the mod: {}; {checks} memory checks", parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_tells_each_site_and_starts_again() {
        // What other tests looked up before is none of this one's.
        let _ = line();
        drop(Timed::start(Site::Vehicle));
        drop(Timed::start(Site::Vehicle));
        CHECKS.fetch_add(3, Relaxed);
        let text = line().unwrap();
        assert!(text.contains("vehicle 2x") && text.ends_with("3 memory checks"), "{text}");
        assert!(line().is_none());
    }
}
