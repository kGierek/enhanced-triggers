//! ABS on the brake trigger: L2 pulses while a car or a motorcycle brakes so hard that a wheel is about to lock.
//!
//! The title does not report this, so it is derived from the wheels: a wheel that turns much slower than the vehicle
//! moves is about to lock. The wheels belong to one of the vehicle's components (its lookup, the count and the list are
//! from VISE's notes on build 1.0.2.1, docs/re-deep/vehicle-physics-controls). Rotation speed and radius are read at
//! the offsets that Kerosene uses (drivetrain_wheelread.h, MIT; see THIRD-PARTY.txt). Memory is only read, never
//! written, and a wheel is used only once it has been seen to roll at the vehicle's speed.
//!
//! A deceleration of 1 g also counts as the tyres' limit, whatever the wheels report. This is the criterion of YFTX04's
//! YF04 fork, and the only one where the wheels cannot be read.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::telemetry::{component, looks_up, read, valid};
use crate::vh::Api;

/// RVA of the title's lookup of a vehicle's wheels, an accessor of the same kind as the engine's (telemetry.rs).
const WHEELS: usize = 0x515_D910;
/// Offsets in the component that it returns: the number of wheels, and the list of them.
const COUNT: usize = 0x94;
const LIST: usize = 0x98;
/// Offsets in a wheel: the pointer to its rotation state, and its radius (m).
const STATE: usize = 0x1188;
const RADIUS: usize = 0x1290;
/// Offsets in that state: the angular velocity (rad/s), and by how much the brake reduced it in the title's last
/// simulation step. The second one is only written to the log: it shows whether the title itself reduces the brake
/// force at full braking, as an ABS would.
const TURNS: usize = 0x14;
const TAKES: usize = 0x10;
/// Maximum number of wheels of a vehicle.
const MOST: usize = 12;

/// IS_VEHICLE_HANDBRAKE_ON (vehicle as two cells) -> bool, identified by name in VISE's list. The handbrake locks the
/// rear wheels, which an ABS does not prevent.
pub(crate) const HANDBRAKE: u64 = 0x2BDA_CD95_9D42_23F0;

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Wheel {
    state: usize,
    radius: f32,
}

/// The vehicle's wheels, looked up again once per second, and the speed of each at its tread (m/s), read every frame.
struct Rig {
    vehicle: usize,
    found_at: u64,
    read_at: u64,
    wheels: Vec<Wheel>,
    speeds: Vec<f32>,
    takes: Vec<f32>,
    told: u32,
}

static RIG: Mutex<Rig> = Mutex::new(Rig { vehicle: 0, found_at: 0, read_at: 0, wheels: Vec::new(), speeds: Vec::new(), takes: Vec::new(), told: 0 });
/// Base address of the title, set once the expected bytes were found (0: the wheels are not read).
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Whether the lookup of the wheels has the expected bytes; only then the wheels are read.
pub(crate) fn install(base: usize) -> bool {
    let there = looks_up(base + WHEELS);
    if there {
        BASE.store(base, Relaxed);
    }
    there
}

fn wheel(at: usize) -> Option<Wheel> {
    let state = read::<usize>(Some(at).filter(|&p| valid(p))? + STATE).filter(|&p| valid(p))?;
    let radius = read::<f32>(at + RADIUS).filter(|r| (0.1..=1.6).contains(r))?;
    read::<f32>(state + TURNS).filter(|t| t.abs() < 2000.0)?;
    Some(Wheel { state, radius })
}

/// The wheels of the component at `found`; None if one of them has implausible values.
fn wheels(found: usize) -> Option<Vec<Wheel>> {
    let n = read::<u32>(found + COUNT).filter(|&n| (2..=MOST as u32).contains(&n))? as usize;
    let list = |at: usize| (0..n).map(|i| wheel(read::<usize>(at + 8 * i)?)).collect::<Option<Vec<_>>>();
    // VISE's notes allow two readings: a pointer to a separate list, or the list in the component itself.
    read::<usize>(found + LIST).filter(|&p| valid(p)).and_then(list).or_else(|| list(found + LIST))
}

/// Whether the ABS effect is enabled for the type of vehicle being driven (car or motorcycle): on L2, in the haptic
/// actuators (haptics/road.rs), or on the light bar.
pub(crate) fn asked() -> bool {
    use crate::ride::Kind;
    let (o, hands) = (crate::settings::options(), crate::haptics::wheels::brakes() || crate::settings::abs_light());
    match crate::ride::kind() {
        Some(Kind::Motorcycle) => (o.bike_abs > 0 || hands) && !crate::ride::jetski(),
        None | Some(Kind::Other) => o.abs > 0 || hands,
        _ => false,
    }
}

/// Called every frame by the hook in the title's vehicle code (title.rs), on the title's thread.
pub(crate) fn poll(vehicle: usize) {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let now = ticks();
    let mut rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    if rig.vehicle != vehicle || now.saturating_sub(rig.found_at) >= 1000 {
        // For an entity that is not a vehicle, the lookup itself returns 0.
        let found = read::<u32>(vehicle + 0x9C).filter(|&e| e != 0).map(|e| component(base, WHEELS, e)).filter(|&p| valid(p));
        let list = found.and_then(wheels);
        if rig.vehicle != vehicle && rig.told < 40 {
            rig.told += 1;
            match &list {
                Some(w) => tracing::info!("brakes: {} wheels, radius {:.2?} m", w.len(), w.iter().map(|w| w.radius).collect::<Vec<_>>()),
                None => {
                    let raw = found.map(|p| (read::<u32>(p + COUNT), read::<[u64; 2]>(p + LIST)));
                    tracing::info!("brakes: the wheels are not read here ({raw:x?}), only how fast it slows");
                }
            }
        }
        (rig.vehicle, rig.found_at, rig.wheels) = (vehicle, now, list.unwrap_or_default());
    }
    let all = |what: usize| rig.wheels.iter().map(|w| read::<f32>(w.state + what).filter(|t| t.abs() < 2000.0).map_or(f32::NAN, |t| t.abs() * w.radius)).collect();
    (rig.speeds, rig.takes, rig.read_at) = (all(TURNS), all(TAKES), now);
}

/// Tread speed of the fastest wheel (m/s); None if the wheels are not read, or were not read within the last 100 ms.
pub(crate) fn fastest() -> Option<f32> {
    let rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    let there = ticks().saturating_sub(rig.read_at) < 100;
    rig.speeds.iter().copied().filter(|v| there && v.is_finite()).max_by(f32::total_cmp)
}

/// Tread speed of each wheel (m/s, absolute), in the order of the title's list; NaN if it is not read, or was not read
/// within the last 100 ms.
pub(crate) fn treads<const N: usize>() -> [f32; N] {
    let rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    let there = ticks().saturating_sub(rig.read_at) < 100;
    std::array::from_fn(|i| rig.speeds.get(i).copied().filter(|_| there).unwrap_or(f32::NAN))
}

/// Rotation speed of each wheel (rotations per second, absolute), in the same order; NaN as above.
pub(crate) fn turns<const N: usize>() -> [f32; N] {
    let treads = treads::<N>();
    let rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    std::array::from_fn(|i| rig.wheels.get(i).map_or(f32::NAN, |w| treads[i] / (std::f32::consts::TAU * w.radius)))
}

/// Drops the readings: the player is not in a vehicle, or the wheels are not needed.
pub(crate) fn clear() {
    let mut rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    if rig.vehicle != 0 {
        (rig.vehicle, rig.wheels, rig.speeds, rig.takes) = (0, Vec::new(), Vec::new(), Vec::new());
    }
    ON.store(false, Relaxed);
}

/// One sample of the vehicle's state.
#[derive(Clone, Copy, Debug)]
struct Look<'a> {
    ms: u64,
    l2: u8,
    /// Longitudinal speed of the vehicle (m/s, absolute), and the tread speed of each wheel.
    along: f32,
    wheels: &'a [f32],
    takes: &'a [f32],
    hand: bool,
    /// The brake trigger already marks the point where the wheels lock (pedals.rs). At that point the vehicle
    /// decelerates as hard as it can while the wheels still roll, so only the wheels count then, not the deceleration.
    told: bool,
}

/// State of the detection.
#[derive(Default)]
struct Brakes {
    /// Confidence in each wheel: raised while it rolls at the vehicle's speed without the brakes, up to [`KNOWN`],
    /// lowered while it is slower.
    rolls: [u8; MOST],
    /// The vehicle's speed over the last 250 ms, with the time of each sample.
    past: Vec<(u64, f32)>,
    on: bool,
    /// Speed at which L2 was pressed for the present braking (m/s; 0: not pressed), since when a wheel has been slow enough, and
    /// when it last was: it may be released in between, for less than [`GAP`] ms.
    from: f32,
    slips_since: Option<[u64; 2]>,
    /// When a wheel was last slow enough, or the vehicle last decelerated hard enough.
    hard_at: u64,
    /// The current braking event, for the log line that is written at its end.
    now: Option<Braking>,
}

/// Key figures of one braking event.
#[derive(Clone, Debug, Default)]
struct Braking {
    since: u64,
    from: f32,
    l2: u8,
    /// Maximum deceleration (m/s²), and maximum slip of each wheel (0 to 1, as a share of the vehicle's speed).
    slowed: f32,
    slips: [f32; MOST],
    /// With L2 fully pulled: by how much the brake reduced the tread speed of each turning wheel per step of the title
    /// (m/s).
    takes: [Vec<f32>; MOST],
    count: usize,
    pulsed: u64,
    seen: u64,
    /// What started the pulse: a wheel, or the deceleration.
    by: &'static str,
}

/// Upper limit of [`Brakes::rolls`], and the value from which on a wheel is used for the detection.
const KNOWN: u8 = 40;
const BELIEVED: u8 = 15;
/// Slip from which on a wheel is about to lock; below the second value it no longer is.
const SLIP: [f32; 2] = [0.20, 0.08];
/// Deceleration (m/s²) that counts as the tyres' limit, about 1 g; below the second value it no longer does. Anything
/// above `CRASH` is a collision, not braking.
const SLOWS: [f32; 2] = [10.0, 6.0];
const CRASH: f32 = 25.0;
/// Speeds (m/s): a braking event is evaluated only above the first one (18 km/h); wheels are not evaluated below the second.
const FAST: [f32; 2] = [5.0, 2.0];
/// Emergency braking, the only one with a pulse: the speed at its start (m/s, 50 km/h), the position of L2, the time for
/// which a wheel has to be about to lock (ms), and the speed below which the pulse ends (m/s). In the title the wheels of
/// most cars reach their limit in every ordinary stop.
const HARD: (f32, u8, u64, f32) = (13.9, 230, 220, 5.0);
const GAP: u64 = 100;
/// L2 position required for the wheel criterion and for the deceleration criterion; below `LET_GO` the brake counts as
/// released.
const PRESSED: [u8; 2] = [90, 200];
const LET_GO: u8 = 60;
const EASES: u8 = 190;
/// How long the pulse continues after the last sample that met a criterion (ms). This bridges the moments in which a
/// wheel is released between two lock-ups.
const HOLDS: u64 = 300;

impl Brakes {
    /// The vehicle's deceleration (m/s²), measured over at least 100 ms.
    fn slows(&mut self, ms: u64, along: f32) -> f32 {
        self.past.retain(|p| ms.saturating_sub(p.0) <= 250);
        let old = self.past.iter().rev().find(|p| ms.saturating_sub(p.0) >= 100).copied();
        if self.past.last().is_none_or(|p| ms > p.0) {
            self.past.push((ms, along));
        }
        old.map_or(0.0, |(t, was)| (was - along) * 1000.0 / ms.saturating_sub(t) as f32)
    }

    /// Processes one sample; returns whether L2 pulses now.
    fn step(&mut self, look: Look) -> bool {
        let Look { ms, l2, along, wheels, hand, told, .. } = look;
        let slows = self.slows(ms, along);
        // Without the brakes every wheel rolls at the vehicle's speed (a driven one may spin faster). A slower one has
        // come off, or the value read does not belong to a wheel.
        if l2 < 20 && !hand && along > FAST[0] {
            for (seen, v) in self.rolls.iter_mut().zip(wheels) {
                *seen = match v / along {
                    r if (0.75..=1.3).contains(&r) => (*seen + 1).min(KNOWN),
                    r if r > 1.3 => *seen,
                    _ => seen.saturating_sub(2),
                };
            }
        }
        let mut slips = [0f32; MOST];
        if along >= FAST[1] {
            for ((slip, v), _) in slips.iter_mut().zip(wheels).zip(self.rolls).filter(|(_, seen)| *seen >= BELIEVED) {
                *slip = (1.0 - v / along).max(0.0);
            }
        }
        let slip = slips.iter().fold(0f32, |m, s| m.max(*s));
        let braked = |i: usize| (SLOWS[i]..=CRASH).contains(&slows) && l2 >= PRESSED[1] && !told;
        let was = self.on;
        let mut by = "";
        self.from = if l2 < LET_GO { 0.0 } else { self.from.max(along) };
        let slow = slip >= SLIP[0] || braked(0);
        let hard = !hand && self.from >= HARD.0 && l2 >= HARD.1;
        self.slips_since = match self.slips_since.filter(|_| hard) {
            Some([since, _]) if slow => Some([since, ms]),
            Some(still) if ms.saturating_sub(still[1]) < GAP => Some(still),
            _ => (hard && slow).then_some([ms; 2]),
        };
        if hand || along < HARD.3 || l2 < EASES {
            self.on = false;
        } else if was {
            if slip >= SLIP[1] || braked(1) {
                self.hard_at = ms;
            }
            self.on = ms.saturating_sub(self.hard_at) < HOLDS;
        } else if slow && self.slips_since.is_some_and(|[since, _]| ms.saturating_sub(since) >= HARD.2) {
            (self.on, self.hard_at) = (true, ms);
            by = if slip >= SLIP[0] { "a wheel" } else { "how fast it slowed" };
        }
        self.write_down(look, slows, &slips, by);
        self.on
    }

    /// Collects the key figures of a braking event, and logs them in one line when it is over.
    fn write_down(&mut self, look: Look, slows: f32, slips: &[f32; MOST], by: &'static str) {
        let Look { ms, l2, along, wheels, takes, .. } = look;
        if self.now.is_none() && l2 >= PRESSED[0] && along >= FAST[0] {
            self.now = Some(Braking { since: ms, from: along, count: wheels.len().min(MOST), seen: ms, ..Braking::default() });
        }
        let Some(b) = self.now.as_mut() else { return };
        b.l2 = b.l2.max(l2);
        if slows <= CRASH {
            b.slowed = b.slowed.max(slows);
        }
        for (most, s) in b.slips.iter_mut().zip(slips) {
            *most = most.max(*s);
        }
        if l2 >= 230 && along >= FAST[0] {
            for ((all, &v), _) in b.takes.iter_mut().zip(takes).zip(slips).filter(|((all, v), slip)| all.len() < 400 && v.is_finite() && **slip < 0.9) {
                all.push(v);
            }
        }
        if self.on {
            b.pulsed += ms.saturating_sub(b.seen);
        }
        if !by.is_empty() && b.by.is_empty() {
            b.by = by;
        }
        b.seen = ms;
        if l2 < LET_GO || along < 1.0 {
            let mut b = self.now.take().unwrap_or_default();
            static LINES: AtomicU32 = AtomicU32::new(0);
            if ms.saturating_sub(b.since) >= 200 && LINES.fetch_add(1, Relaxed) < 200 {
                let slips: Vec<_> = b.slips[..b.count].iter().map(|s| (s * 100.0).round() as i32).collect();
                tracing::info!(
                    "brakes: from {:.0} to {:.0} km/h in {:.1} s, L2 {}, slowed {:.1} m/s2 at most, the wheels up to {slips:?}% slower than the car; pulsed {:.1} s{}{}",
                    b.from * 3.6, along * 3.6, ms.saturating_sub(b.since) as f32 / 1000.0, b.l2, b.slowed, b.pulsed as f32 / 1000.0,
                    if b.by.is_empty() { "" } else { ", begun by " }, b.by
                );
                if b.takes[0].len() >= 20 {
                    let of = |all: &mut Vec<f32>| {
                        all.sort_by(f32::total_cmp);
                        [0, 10, 50, 90, 100].map(|p| all.get((all.len().saturating_sub(1)) * p / 100).copied().unwrap_or(f32::NAN))
                    };
                    let takes: Vec<_> = b.takes[..b.count].iter_mut().map(of).collect();
                    tracing::info!("brakes: with L2 at its end each wheel's own took (m/s a step; least, 10%, half, 90%, most of the looks) {takes:.2?}");
                }
            }
        }
    }

    /// Another vehicle: its wheels have to be confirmed again. If the wheels were read correctly in a vehicle before,
    /// those of the next one are used from the first sample on.
    fn another(&mut self) {
        let known = self.rolls.iter().any(|&r| r >= BELIEVED);
        *self = Brakes { rolls: [if known { BELIEVED } else { 0 }; MOST], ..Brakes::default() };
    }
}

static BRAKES: Mutex<Option<(u64, Brakes)>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);
static STEPPED_AT: AtomicU64 = AtomicU64::new(0);

/// Whether L2 pulses now. Samples older than 250 ms do not count: the script does not run in the pause menu.
pub(crate) fn on() -> bool {
    ON.load(Relaxed) && ticks().saturating_sub(STEPPED_AT.load(Relaxed)) < 250
}

/// Called by the script every frame in a vehicle. `along`: forward speed (m/s); `fresh`: another vehicle than in the
/// last frame.
pub(crate) fn step(api: &Api, vehicle: [u64; 2], along: f32, fresh: bool) {
    if !along.is_finite() {
        ON.store(false, Relaxed);
        return;
    }
    let ms = ticks();
    let hand = api.has(HANDBRAKE) && api.ask(HANDBRAKE, &vehicle)[0] & 0xFF != 0;
    let (wheels, takes) = {
        let rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
        if ms.saturating_sub(rig.read_at) < 100 { (rig.speeds.clone(), rig.takes.clone()) } else { Default::default() }
    };
    let l2 = crate::pad::for_triggers().1[0];
    let mut slot = BRAKES.lock().unwrap_or_else(|e| e.into_inner());
    let (_, brakes) = slot.get_or_insert_with(|| (ms, Brakes::default()));
    if fresh {
        brakes.another();
    }
    ON.store(brakes.step(Look { ms, l2, along: along.abs(), wheels: &wheels, takes: &takes, hand, told: crate::pedals::tells_the_brake() }), Relaxed);
    STEPPED_AT.store(ms, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates a drive at 16 ms per frame. `car` returns the speed, the wheels, L2 and the handbrake for a time in
    /// seconds. Returns the times at which L2 pulsed.
    fn drive(b: &mut Brakes, from: u64, to: u64, car: impl Fn(f32) -> (f32, [f32; 4], u8, bool)) -> Vec<u64> {
        (from..to).step_by(16).filter(|&ms| {
            let (along, wheels, l2, hand) = car((ms - from) as f32 / 1000.0);
            b.step(Look { ms, l2, along, wheels: &wheels, takes: &wheels, hand, told: false })
        }).collect()
    }

    fn cruise(b: &mut Brakes, from: u64) {
        assert!(drive(b, from, from + 1000, |_| (25.0, [25.2, 24.8, 26.0, 25.9], 0, false)).is_empty());
        assert!(b.rolls[..4].iter().all(|&r| r == KNOWN) && b.rolls[4] == 0);
    }

    #[test]
    fn it_pulses_while_a_wheel_is_about_to_lock() {
        let mut b = Brakes::default();
        cruise(&mut b, 1000);
        // Light braking: the wheels keep up with the vehicle.
        assert!(drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 4.0 * t; (v, [v * 0.97; 4], 120, false) }).is_empty());
        // Hard braking: the front wheels slow down first; the pulse continues until the vehicle is slow.
        let r = drive(&mut b, 3000, 5400, |t| { let v = (21.0 - 9.0 * t).max(0.0); (v, [v * 0.6, v * 0.65, v * 0.9, v * 0.95], 255, false) });
        assert!((3210..3260).contains(&r[0]) && r.windows(2).all(|w| w[1] - w[0] == 16), "{r:?}");
        let end = 21.0 - 9.0 * (r[r.len() - 1] - 3000) as f32 / 1000.0;
        assert!((4.8..5.4).contains(&end), "down to 18 km/h: {end}");
        // L2 released: the pulse ends at once.
        cruise(&mut b, 6000);
        assert!(!drive(&mut b, 7000, 7300, |_| (20.0, [10.0; 4], 255, false)).is_empty());
        assert!(drive(&mut b, 7300, 7400, |_| (20.0, [10.0; 4], 40, false)).is_empty());
    }

    #[test]
    fn the_pulse_goes_on_while_a_wheel_is_let_go_and_caught_again() {
        let mut b = Brakes::default();
        cruise(&mut b, 1000);
        // An ABS of the title's own, if there is one: ten cycles per second.
        let r = drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 7.0 * t; (v, [v * if (t * 20.0) as u32 % 2 == 0 { 0.7 } else { 0.98 }; 4], 255, false) });
        assert!(r.len() >= 45 && r.windows(2).all(|w| w[1] - w[0] == 16), "{r:?}");
        // The wheels keep up again: the pulse ends within a third of a second.
        let r = drive(&mut b, 3000, 4000, |t| { let v = 18.0 - 3.0 * t; (v, [v * 0.98; 4], 255, false) });
        assert!(r.last().is_none_or(|&ms| ms < 3320), "{r:?}");
    }

    #[test]
    fn how_fast_it_slows_tells_too() {
        // The wheels are not read.
        let run = |by: f32, l2: u8| {
            let mut b = Brakes::default();
            (1000..3000).step_by(16).filter(|&ms| {
                let v = (30.0 - by * (ms - 1000) as f32 / 1000.0).max(0.0);
                b.step(Look { ms, l2, along: v, wheels: &[], takes: &[], hand: false, told: false })
            }).count()
        };
        assert!(run(11.0, 255) > 60 && run(8.0, 255) == 0, "1 g, not less");
        assert_eq!(run(11.0, 120), 0, "by a slope or a bump, not by the pedal");
        assert_eq!(run(80.0, 255), 0, "a wall");
        // With the grip limit marked on L2, the player brakes at 1.4 g while the wheels still roll: L2 pulses only once
        // they no longer do.
        let leans = |told: bool, slower: f32| {
            let mut b = Brakes::default();
            cruise(&mut b, 0);
            (1000..2500).step_by(16).filter(|&ms| {
                let v = 25.0 - 14.0 * (ms - 1000) as f32 / 1000.0;
                b.step(Look { ms, l2: 250, along: v, wheels: &[v * slower; 4], takes: &[], hand: false, told })
            }).count()
        };
        assert!(leans(false, 0.9) > 60 && leans(true, 0.9) == 0 && leans(true, 0.6) > 60);
    }

    #[test]
    fn a_wheel_that_never_rolled_with_the_car_is_not_believed() {
        let mut b = Brakes::default();
        // The last wheel has come off, or is not a wheel at all.
        assert!(drive(&mut b, 1000, 2000, |_| (25.0, [25.0, 25.0, 25.0, 0.0], 0, false)).is_empty());
        assert_eq!((b.rolls[0], b.rolls[3]), (KNOWN, 0));
        assert!(drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 4.0 * t; (v, [v, v, v, 0.0], 200, false) }).is_empty());
        // Wheels that spin under throttle still count as wheels.
        assert!(drive(&mut b, 3000, 4000, |_| (15.0, [15.0, 15.0, 30.0, 30.0], 0, false)).is_empty());
        assert_eq!(b.rolls[2], KNOWN);
        // The wheels of the next vehicle are used from the first sample on; if none was ever read correctly, none is
        // used.
        b.another();
        assert!(b.rolls.iter().all(|&r| r == BELIEVED));
        let mut b = Brakes::default();
        b.another();
        assert!(b.rolls.iter().all(|&r| r == 0));
    }

    /// An ordinary stop from 45 km/h with a wheel at its limit, L2 not fully pressed, and a short lock-up: no pulse.
    #[test]
    fn only_emergency_braking_pulses() {
        for (from, l2, long) in [(12.5, 255, 2.0), (25.0, 200, 2.0), (25.0, 255, 0.15)] {
            let mut b = Brakes::default();
            cruise(&mut b, 1000);
            drive(&mut b, 2000, 3000, |_| (from, [from; 4], 0, false));
            let felt = drive(&mut b, 3000, 5000, |t| { let v = (from - 7.0 * t).max(0.0); (v, [v * if t < long { 0.6 } else { 0.99 }; 4], l2, false) });
            assert!(felt.is_empty(), "{from} {l2} {long}: {felt:?}");
        }
    }

    #[test]
    fn neither_the_handbrake_nor_a_slow_car_pulses() {
        let mut b = Brakes::default();
        cruise(&mut b, 1000);
        assert!(drive(&mut b, 2000, 3000, |_| (20.0, [20.0, 20.0, 0.0, 0.0], 255, true)).is_empty(), "the handbrake");
        assert!(drive(&mut b, 3000, 4000, |_| (4.0, [0.0; 4], 255, false)).is_empty(), "parking");
        assert!(drive(&mut b, 4000, 5000, |_| (20.0, [0.0; 4], 60, false)).is_empty(), "L2 hardly pressed");
    }

    /// Both layouts that VISE's notes allow: a separate list, or the list in the component itself.
    #[test]
    fn the_wheels_are_read_where_they_lie() {
        let states = [vec![0u64; 8], vec![0u64; 8]];
        let wheels_at: Vec<Vec<u64>> = states.iter().enumerate().map(|(i, s)| {
            let mut w = vec![0u64; 0x1300 / 8];
            w[STATE / 8] = s.as_ptr() as u64;
            // SAFETY: inside the buffers above, at aligned places.
            unsafe {
                ((w.as_mut_ptr() as *mut u8).add(RADIUS) as *mut f32).write(0.3 + 0.05 * i as f32);
                ((s.as_ptr() as *mut u8).add(TURNS) as *mut f32).write(-50.0);
            }
            w
        }).collect();
        let list: Vec<u64> = wheels_at.iter().map(|w| w.as_ptr() as u64).collect();
        let mut found = vec![0u64; 0x100 / 8];
        // SAFETY: as above.
        unsafe { ((found.as_mut_ptr() as *mut u8).add(COUNT) as *mut u32).write(2) };
        found[LIST / 8] = list.as_ptr() as u64;
        let at = |i: usize| Wheel { state: states[i].as_ptr() as usize, radius: 0.3 + 0.05 * i as f32 };
        assert_eq!(wheels(found.as_ptr() as usize), Some(vec![at(0), at(1)]), "a list");
        found[LIST / 8..LIST / 8 + 2].copy_from_slice(&list);
        assert_eq!(wheels(found.as_ptr() as usize), Some(vec![at(0), at(1)]), "right there");
        found[LIST / 8 + 1] = 0;
        assert_eq!(wheels(found.as_ptr() as usize), None, "one that is no wheel");
        // SAFETY: as above.
        unsafe { ((found.as_mut_ptr() as *mut u8).add(COUNT) as *mut u32).write(200) };
        assert_eq!(wheels(found.as_ptr() as usize), None, "no count of wheels");
    }
}
