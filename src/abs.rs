//! The pedal under ABS: L2 pulses while a car or a motorcycle brakes so hard that a wheel is
//! about to lock.
//! The title tells nothing of that, so the wheels do: one that turns much slower than the car
//! goes. They hang on one of the vehicle's components (its lookup, the count and the list are
//! from VISE's notes on build 1.0.2.1, docs/re-deep/vehicle-physics-controls), and how fast
//! each turns and its radius are where Kerosene reads them (drivetrain_wheelread.h, MIT; see
//! THIRD-PARTY.txt). Only reads, and a wheel is believed only once it was seen to roll as fast
//! as the car goes. A car that slows by 1 g is at its tyres' limit too, whatever its wheels
//! say: that is what YFTX04's YF04 fork goes by, and all there is where they are not read.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::telemetry::{ACCESSOR, CHECK, component, read, valid};
use crate::vh::Api;

/// The lookup of a vehicle's wheels, alike the engine's.
const WHEELS: usize = 0x515_D910;
/// In what it finds: how many there are, and the list of them.
const COUNT: usize = 0x94;
const LIST: usize = 0x98;
/// In a wheel: what of it moves, and its radius (m).
const STATE: usize = 0x1188;
const RADIUS: usize = 0x1290;
/// In that: how fast it turns (radians a second), and what the brake took off that in the
/// title's last step. The second only for the log: whether the title eases a full brake
/// itself, as an ABS of its own would, in cars and on motorcycles.
const TURNS: usize = 0x14;
const TAKES: usize = 0x10;
/// More than this no vehicle has.
const MOST: usize = 12;

/// IS_VEHICLE_HANDBRAKE_ON (vehicle as two cells) -> bool, by its name in VISE's list: it
/// locks the back wheels, and no ABS keeps it from that.
const HANDBRAKE: u64 = 0x2BDA_CD95_9D42_23F0;

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Wheel {
    state: usize,
    radius: f32,
}

/// The vehicle's wheels, looked for again once a second, and how fast each goes at its tread
/// (m/s), read every frame.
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
/// The title, once its bytes are the ones expected (0: not read here).
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Whether the wheels' lookup is there.
pub(crate) fn install(base: usize) -> bool {
    let there = read::<[u8; 13]>(base + CHECK).is_some_and(|b| b.as_slice() == &ACCESSOR[..13]) && read::<[u8; 16]>(base + WHEELS) == Some(ACCESSOR);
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

/// The wheels of what the lookup found; none where one of them makes no sense.
fn wheels(found: usize) -> Option<Vec<Wheel>> {
    let n = read::<u32>(found + COUNT).filter(|&n| (2..=MOST as u32).contains(&n))? as usize;
    let list = |at: usize| (0..n).map(|i| wheel(read::<usize>(at + 8 * i)?)).collect::<Option<Vec<_>>>();
    // A list of its own; or, as the notes can be read too, right there.
    read::<usize>(found + LIST).filter(|&p| valid(p)).and_then(list).or_else(|| list(found + LIST))
}

/// Whether the ABS is enabled for the type of vehicle being driven: car or motorcycle.
pub(crate) fn asked() -> bool {
    use crate::ride::Kind;
    let o = crate::settings::options();
    match crate::ride::kind() {
        Some(Kind::Motorcycle) => o.bike_abs > 0 && !crate::ride::jetski(),
        None | Some(Kind::Other) => o.abs > 0,
        _ => false,
    }
}

/// From the title's vehicle part, each frame, on its thread.
pub(crate) fn poll(vehicle: usize) {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let now = ticks();
    let mut rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    if rig.vehicle != vehicle || now.saturating_sub(rig.found_at) >= 1000 {
        // The title's own check: a handle of another kind is no vehicle.
        let found = read::<u32>(vehicle + 0x9C).filter(|&e| e != 0 && component(base, CHECK, e) == 0).map(|e| component(base, WHEELS, e)).filter(|&p| valid(p));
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

/// Not in a vehicle, or not asked for.
pub(crate) fn clear() {
    let mut rig = RIG.lock().unwrap_or_else(|e| e.into_inner());
    if rig.vehicle != 0 {
        (rig.vehicle, rig.wheels, rig.speeds, rig.takes) = (0, Vec::new(), Vec::new(), Vec::new());
    }
    ON.store(false, Relaxed);
}

/// One look at the car.
#[derive(Clone, Copy, Debug)]
struct Look<'a> {
    ms: u64,
    l2: u8,
    /// How fast it goes along itself (m/s, either way), and each wheel at its tread.
    along: f32,
    wheels: &'a [f32],
    takes: &'a [f32],
    hand: bool,
}

/// The brakes at work.
#[derive(Default)]
struct Brakes {
    /// How often each wheel was seen to roll with the car, up to [`KNOWN`].
    rolls: [u8; MOST],
    /// The car's speed over the last fifth of a second.
    past: Vec<(u64, f32)>,
    on: bool,
    /// When a wheel was last slow enough, or the car slowed hard enough.
    hard_at: u64,
    /// This braking, for the log.
    now: Option<Braking>,
}

/// One braking event, written to the log as a reference for further tuning.
#[derive(Clone, Debug, Default)]
struct Braking {
    since: u64,
    from: f32,
    l2: u8,
    /// The most it slowed (m/s²), and the most each wheel was slower than the car (percent).
    slowed: f32,
    slips: [f32; MOST],
    /// With L2 at its end, all that each turning wheel's brake took off it in a step.
    takes: [Vec<f32>; MOST],
    count: usize,
    pulsed: u64,
    seen: u64,
    /// What began the pulse: a wheel, or how fast it slowed.
    by: &'static str,
}

/// Seen to roll with the car this often, a wheel is believed.
const KNOWN: u8 = 40;
const BELIEVED: u8 = 15;
/// A wheel this much slower than the car is about to lock; it is over under the second.
const SLIP: [f32; 2] = [0.20, 0.08];
/// The car slows this hard (m/s²): 1 g, all that its tyres hold. A wall stops it harder.
const SLOWS: [f32; 2] = [10.0, 6.0];
const CRASH: f32 = 25.0;
/// It pulses above the first of these speeds (m/s; 18 km/h), and down to the second.
const FAST: [f32; 2] = [5.0, 2.0];
/// L2 pressed this far, for a wheel and for how fast it slows; let go under the second.
const PRESSED: [u8; 2] = [90, 200];
const LET_GO: u8 = 60;
/// It goes on this long after the last hard moment: the wheel is let go and caught again.
const HOLDS: u64 = 300;

impl Brakes {
    /// How fast the car slows (m/s²), over a tenth of a second and more.
    fn slows(&mut self, ms: u64, along: f32) -> f32 {
        self.past.retain(|p| ms.saturating_sub(p.0) <= 250);
        let old = self.past.iter().rev().find(|p| ms.saturating_sub(p.0) >= 100).copied();
        if self.past.last().is_none_or(|p| ms > p.0) {
            self.past.push((ms, along));
        }
        old.map_or(0.0, |(t, was)| (was - along) * 1000.0 / ms.saturating_sub(t) as f32)
    }

    /// Whether the pedal pulses now.
    fn step(&mut self, look: Look) -> bool {
        let Look { ms, l2, along, wheels, hand, .. } = look;
        let slows = self.slows(ms, along);
        // Without the brakes each wheel rolls as fast as the car (a driven one may spin): one
        // that does not is broken off, or not what is read here.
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
        let braked = |i: usize| (SLOWS[i]..=CRASH).contains(&slows) && l2 >= PRESSED[1];
        let was = self.on;
        let mut by = "";
        if hand || along < FAST[1] || l2 < LET_GO {
            self.on = false;
        } else if was {
            if slip >= SLIP[1] || braked(1) {
                self.hard_at = ms;
            }
            self.on = ms.saturating_sub(self.hard_at) < HOLDS;
        } else if along >= FAST[0] && l2 >= PRESSED[0] && (slip >= SLIP[0] || braked(0)) {
            (self.on, self.hard_at) = (true, ms);
            by = if slip >= SLIP[0] { "a wheel" } else { "how fast it slowed" };
        }
        self.write_down(look, slows, &slips, by);
        self.on
    }

    /// For the log: a line for each braking, once it is over.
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

    /// Another car: its wheels are to show themselves again, but where a car's were read right
    /// the next one's are too.
    fn another(&mut self) {
        let known = self.rolls.iter().any(|&r| r >= BELIEVED);
        *self = Brakes { rolls: [if known { BELIEVED } else { 0 }; MOST], ..Brakes::default() };
    }
}

static BRAKES: Mutex<Option<(u64, Brakes)>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);
static STEPPED_AT: AtomicU64 = AtomicU64::new(0);

/// Whether L2 pulses now. Not by an old look: the script stands still in the pause menu.
pub(crate) fn on() -> bool {
    ON.load(Relaxed) && ticks().saturating_sub(STEPPED_AT.load(Relaxed)) < 250
}

/// From the script, each frame in a vehicle: `along` is how fast it goes forward (m/s).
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
    ON.store(brakes.step(Look { ms, l2, along: along.abs(), wheels: &wheels, takes: &takes, hand }), Relaxed);
    STEPPED_AT.store(ms, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drive, 16 ms a frame: `car` gives how fast it goes, the wheels, L2 and the handbrake.
    /// When it pulsed.
    fn drive(b: &mut Brakes, from: u64, to: u64, car: impl Fn(f32) -> (f32, [f32; 4], u8, bool)) -> Vec<u64> {
        (from..to).step_by(16).filter(|&ms| {
            let (along, wheels, l2, hand) = car((ms - from) as f32 / 1000.0);
            b.step(Look { ms, l2, along, wheels: &wheels, takes: &wheels, hand })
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
        // Gently: the wheels keep up.
        assert!(drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 4.0 * t; (v, [v * 0.97; 4], 120, false) }).is_empty());
        // Hard: the front ones slow down first; it goes on until the car is slow.
        let r = drive(&mut b, 3000, 5400, |t| { let v = (21.0 - 9.0 * t).max(0.0); (v, [v * 0.6, v * 0.65, v * 0.9, v * 0.95], 255, false) });
        assert!(r[0] <= 3016 && r.windows(2).all(|w| w[1] - w[0] == 16), "{r:?}");
        let end = 21.0 - 9.0 * (r[r.len() - 1] - 3000) as f32 / 1000.0;
        assert!((1.8..2.4).contains(&end), "down to 7 km/h: {end}");
        // L2 let go: over at once.
        cruise(&mut b, 6000);
        assert!(!drive(&mut b, 7000, 7100, |_| (20.0, [10.0; 4], 200, false)).is_empty());
        assert!(drive(&mut b, 7100, 7200, |_| (20.0, [10.0; 4], 40, false)).is_empty());
    }

    #[test]
    fn the_pulse_goes_on_while_a_wheel_is_let_go_and_caught_again() {
        let mut b = Brakes::default();
        cruise(&mut b, 1000);
        // The title's own ABS, if it has one: ten times a second.
        let r = drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 7.0 * t; (v, [v * if (t * 20.0) as u32 % 2 == 0 { 0.7 } else { 0.98 }; 4], 255, false) });
        assert!(r.len() >= 60 && r.windows(2).all(|w| w[1] - w[0] == 16), "{r:?}");
        // They keep up again: over within a third of a second.
        let r = drive(&mut b, 3000, 4000, |t| { let v = 18.0 - 3.0 * t; (v, [v * 0.98; 4], 255, false) });
        assert!(r.last().is_none_or(|&ms| ms < 3320), "{r:?}");
    }

    #[test]
    fn how_fast_it_slows_tells_too() {
        // No wheels read.
        let run = |by: f32, l2: u8| {
            let mut b = Brakes::default();
            (1000..3000).step_by(16).filter(|&ms| {
                let v = (30.0 - by * (ms - 1000) as f32 / 1000.0).max(0.0);
                b.step(Look { ms, l2, along: v, wheels: &[], takes: &[], hand: false })
            }).count()
        };
        assert!(run(11.0, 255) > 60 && run(8.0, 255) == 0, "1 g, not less");
        assert_eq!(run(11.0, 120), 0, "by a slope or a bump, not by the pedal");
        assert_eq!(run(80.0, 255), 0, "a wall");
    }

    #[test]
    fn a_wheel_that_never_rolled_with_the_car_is_not_believed() {
        let mut b = Brakes::default();
        // The last one is gone, or not a wheel at all.
        assert!(drive(&mut b, 1000, 2000, |_| (25.0, [25.0, 25.0, 25.0, 0.0], 0, false)).is_empty());
        assert_eq!((b.rolls[0], b.rolls[3]), (KNOWN, 0));
        assert!(drive(&mut b, 2000, 3000, |t| { let v = 25.0 - 4.0 * t; (v, [v, v, v, 0.0], 200, false) }).is_empty());
        // Wheels that spin with the gas are still wheels.
        assert!(drive(&mut b, 3000, 4000, |_| (15.0, [15.0, 15.0, 30.0, 30.0], 0, false)).is_empty());
        assert_eq!(b.rolls[2], KNOWN);
        // The next car's are believed from the first; nothing was ever read right: none are.
        b.another();
        assert!(b.rolls.iter().all(|&r| r == BELIEVED));
        let mut b = Brakes::default();
        b.another();
        assert!(b.rolls.iter().all(|&r| r == 0));
    }

    #[test]
    fn neither_the_handbrake_nor_a_slow_car_pulses() {
        let mut b = Brakes::default();
        cruise(&mut b, 1000);
        assert!(drive(&mut b, 2000, 3000, |_| (20.0, [20.0, 20.0, 0.0, 0.0], 255, true)).is_empty(), "the handbrake");
        assert!(drive(&mut b, 3000, 4000, |_| (4.0, [0.0; 4], 255, false)).is_empty(), "parking");
        assert!(drive(&mut b, 4000, 5000, |_| (20.0, [0.0; 4], 60, false)).is_empty(), "L2 hardly pressed");
    }

    /// The wheels where the notes have them: through a list, or right in the component.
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
