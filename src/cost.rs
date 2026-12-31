//! Measures the processing time of the mod by place, for reports of low performance: every 30 s, a line in the log with
//! the number of calls, the total time and the longest call.

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use crate::haptics::measure::ON;

#[derive(Clone, Copy)]
pub(crate) enum Site {
    /// The title applies its trigger effects to the controller.
    Apply,
    /// The title's vehicle update, in which the gear is read.
    Vehicle,
    /// The title queries the weapon in the player's hand.
    Weapon,
    /// A write to a file (this includes the reports to the controller).
    Write,
    /// A read from a file (this includes the controller's input reports).
    Read,
    /// The script of the mod, once per frame.
    Script,
    /// The title's own vehicle update, before the mod's part (for comparison).
    GameVehicle,
    /// Parts of the script: the menu, the ammunition, the vehicle, the gym, fishing.
    Menu,
    Ammo,
    Ride,
    Gym,
    Fishing,
    /// A query to Windows whether memory is readable.
    Check,
    /// The title's lookup of a vehicle's handling data, for its gear.
    GearLookup,
    /// The title's controls (whether the gas is disabled).
    Controls,
    /// The menu of the petrol station.
    Shop,
    /// The natives for the vehicle, in the script.
    Natives,
    /// The haptics: a frame taken from the title's mixer on its thread, and the processing on the audio thread.
    Mixer,
    Haptics,
    /// Tracking of the player's feet, in the script.
    Steps,
    /// The rain, and the cover above the player.
    Rain,
    /// The vehicles near the player.
    Passing,
    /// The plants around the player.
    Grass,
    /// The controls, lids and windows of the player's vehicle.
    Fittings,
}

const N: usize = 24;
const NAMES: [&str; N] = [
    "effects", "vehicle", "weapon", "write", "read", "script", "game's vehicle", "menu", "ammo", "ride", "gym", "fishing",
    "memory check", "gear lookup", "controls", "station menu", "vehicle natives", "mixer", "haptics", "steps", "rain", "passing", "grass", "fittings",
];

static CALLS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static TOTAL_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static MAX_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
/// Number of memory checks (one query to Windows each).
pub(crate) static CHECKS: AtomicU64 = AtomicU64::new(0);
/// Number of calls of the title's natives. Counted in diagnostic builds only.
pub(crate) static NATIVES: AtomicU64 = AtomicU64::new(0);

fn origin() -> Instant {
    static AT: OnceLock<Instant> = OnceLock::new();
    *AT.get_or_init(Instant::now)
}

/// Measures the time until it is dropped.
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

/// The part of the script that took longest since the last line, and its time (ns), to identify the cause of a single
/// slow frame.
static SLOWEST: Mutex<(u64, &str)> = Mutex::new((0, ""));

/// Diagnostic builds: for each part of the script, how often it ran, its time (ns), its calls of natives, and the memory checks in that
/// time.
static PARTS: Mutex<Vec<(&str, [u64; 4])>> = Mutex::new(Vec::new());

/// Runs a part of the script and measures it under this name.
pub(crate) fn part(name: &'static str, does: impl FnOnce()) {
    let counts = || [&NATIVES, &CHECKS].map(|n| n.load(Relaxed));
    let (since, before) = (Instant::now(), ON.then(counts));
    does();
    let ns = since.elapsed().as_nanos() as u64;
    if let Some(before) = before {
        let ([natives, checks], mut parts) = (counts(), PARTS.lock().unwrap_or_else(|e| e.into_inner()));
        let new = [1, ns, natives - before[0], checks - before[1]];
        match parts.iter_mut().find(|p| p.0 == name) {
            Some((_, sums)) => sums.iter_mut().zip(new).for_each(|(sum, n)| *sum += n),
            None => parts.push((name, new)),
        }
    }
    let mut slowest = SLOWEST.lock().unwrap_or_else(|e| e.into_inner());
    // A part that is slow because of one within it leaves the name of that one.
    if ns > slowest.0 + slowest.0 / 5 {
        *slowest = (ns, name);
    }
}

/// Diagnostic builds: the parts of the script since the last line, the one with the most time first, with the averages of each call.
/// None: none ran.
pub(crate) fn parts() -> Option<String> {
    let mut parts = std::mem::take(&mut *PARTS.lock().unwrap_or_else(|e| e.into_inner()));
    parts.sort_unstable_by_key(|p| std::cmp::Reverse(p.1[1]));
    let each: Vec<String> = parts
        .iter()
        .map(|(name, [n, ns, natives, checks])| {
            let mean = |sum: &u64| *sum as f64 / (*n).max(1) as f64;
            format!("{name} {:.1} us, {:.1} natives, {:.1} checks", mean(ns) / 1e3, mean(natives), mean(checks))
        })
        .collect();
    (!each.is_empty()).then(|| each.join("; "))
}

/// The line for the time since the last one, which it resets. None: nothing ran.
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
    let (ns, name) = std::mem::replace(&mut *SLOWEST.lock().unwrap_or_else(|e| e.into_inner()), (0, ""));
    let slowest = if ns > 0 { format!("; the script's slowest: {name}, {:.0} us", ns as f64 / 1e3) } else { String::new() };
    (!parts.is_empty()).then(|| format!("time in the mod: {}{slowest}; {checks} memory checks", parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_tells_each_site_and_starts_again() {
        // Clears what other tests have measured.
        let _ = line();
        drop(Timed::start(Site::Vehicle));
        drop(Timed::start(Site::Vehicle));
        CHECKS.fetch_add(3, Relaxed);
        let text = line().unwrap();
        assert!(text.contains("vehicle 2x") && text.ends_with("3 memory checks") && !text.contains("slowest"), "{text}");
        assert!(line().is_none());
        // The slowest part of the script is reported.
        for (name, ms) in [("rain", 0), ("hits", 5), ("steps", 1)] {
            part("small", || part(name, || std::thread::sleep(std::time::Duration::from_millis(ms))));
        }
        drop(Timed::start(Site::Script));
        let text = line().unwrap();
        assert!(text.contains("the script's slowest: hits, "), "{text}");
        assert!(line().is_none());
    }
}
