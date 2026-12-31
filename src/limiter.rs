//! The notch of the speed limiter. On the PS5, R2 has one light notch at 70% of its travel in a car: a finger that rests on it keeps the speed that
//! suits the road, and with R2 pressed past it the car accelerates freely. The speed is the matter of a layer that has the limiter; this mod has the
//! notch, on its own pedals and together with all of its other effects.
//!
//! - A layer with the limiter requests the notch as an effect of the title for as long as it applies: not away from the roads. The mod's notch is then
//!   present at the same times. The limit of the layer ends at 70%. If the notch is configured to be elsewhere, the title and the layer receive R2
//!   shifted ([`told`]), so that the limit ends at the notch. Where the controller's reports do not pass through this mod, the notch is at 70%.
//! - The notch gives hardly more force than a finger applies to the pedal. If the pedal lets go for a moment, as in a gear change, the finger rushes
//!   on and past the limit, also from halfway before the notch. From the first pressure until the finger has passed the notch ([`rests`]), the
//!   effects of a moment are therefore left out (a gear change, the engine, the wheels, a crash). The pedal under the notch does not fade, and the
//!   power of the trigger motors follows R2 alone while the brake is not pressed (out.rs).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::feel::{Bytes, Now};
use crate::ride::Kind;
use crate::trigger::{self as t, Options, Trigger};

/// Position from which on L2 counts as pressed (of 255).
pub(crate) const PRESSED: u8 = 10;

/// The notches on the pedals: strength and zone of that on L2, which drives a car backwards, and of that on R2. None: there is none, or the trigger has
/// another purpose now (the start of an engine, a gun, the brake).
pub(crate) fn notches(now: &Now, o: &Options) -> [Option<(u8, u8)>; 2] {
    let Some((level, zone)) = configured(now, o) else { return [None; 2] };
    let bike = now.kind == Kind::Motorcycle;
    // The driver of a motorcycle fires with the bumpers: R2 remains the throttle.
    let pedal = |slot: usize| match now.titles[slot] {
        Some(t::STARTING) => false,
        _ if bike => true,
        Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }) => false,
        Some(e @ Trigger::MultiFeedback(_)) => slot == 1 && t::is_throttle_notch(e),
        _ => true,
    };
    let on = |slot: usize, level: u8, zone: u8| (level > 0 && pedal(slot)).then_some((level, zone.clamp(3, 9)));
    // The limiter of the layer: while it does not apply, the title has no effect on R2.
    let applies = !now.notched || now.titles[1].is_some_and(|e| e != Trigger::Off);
    let zone = if now.notched && !now.shifts { t::NOTCH_AT } else { zone };
    [if o.reverse && !bike { on(0, o.reverse_notch, o.notch_zone) } else { None }, on(1, level, zone).filter(|_| applies)]
}

/// The configured strength and zone of the notch on R2 of this vehicle. None: it has none.
fn configured(now: &Now, o: &Options) -> Option<(u8, u8)> {
    match now.kind {
        _ if !now.in_vehicle => None,
        Kind::Other => Some((o.notch, o.notch_zone)),
        Kind::Motorcycle => Some((o.bike_notch, o.notch_zone)),
        _ => None,
    }
}

/// The zone of the notch for which the title receives R2 shifted (0: it receives R2 as it is): as last requested by [`shifts`], with the time until
/// which this applies (ms), and as in use.
static WANTED: AtomicU64 = AtomicU64::new(0);
static ZONE: AtomicU8 = AtomicU8::new(0);
/// The effects thread requests it at least this often (ms).
const STALE: u64 = 300;

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Whether the title and the layer receive R2 through this mod.
pub(crate) fn can_shift() -> bool {
    crate::pad::layer_reads(500) && crate::sear::is_heard()
}

/// Called every few ms by the thread that sends to the controller; `works`: this mod has its notch now.
pub(crate) fn shifts(now: &Now, o: &Options, works: bool) {
    let zone = configured(now, o).filter(|(level, _)| works && *level > 0 && now.notched && now.shifts && !now.paused).map_or(0, |(_, zone)| zone.clamp(3, 9));
    WANTED.store((ticks() + STALE) << 8 | u64::from(zone), Relaxed);
}

/// Called with R2 from each report of the controller. Returns the position for the title and the layer. A shift begins, or changes, only while R2 is
/// released: otherwise the throttle would jump.
pub(crate) fn told(r2: u8) -> u8 {
    let wanted = WANTED.load(Relaxed);
    let wanted = if wanted as u8 != 0 && ticks() < wanted >> 8 { wanted as u8 } else { 0 };
    let zone = if wanted == 0 || r2 < PRESSED { wanted } else { ZONE.load(Relaxed) };
    ZONE.store(zone, Relaxed);
    shifted(r2, zone)
}

/// R2 for the title with the notch in `zone`: the notch is where the title has it at 70%, and as wide; what is before and behind it is stretched to
/// match.
fn shifted(r2: u8, zone: u8) -> u8 {
    if zone == 0 || zone == t::NOTCH_AT {
        return r2;
    }
    let [at, its] = [zone, t::NOTCH_AT].map(|zone| 25.5 * f32::from(zone));
    // The notch in the last zone ends just before the end of the travel.
    let (r2, wide) = (f32::from(r2), (250.0 - at).min(25.5));
    let to = match r2 - at {
        past if past <= 0.0 => r2 * its / at,
        past if past <= wide => its + past,
        past => its + wide + (past - wide) * (255.0 - its - wide) / (255.0 - at - wide),
    };
    to.round() as u8
}

/// The zone of the notch on R2, if there is one. As long as the brake is not pressed, R2 then determines the power of the trigger motors.
pub(crate) fn zone(now: &Now, o: &Options) -> Option<u8> {
    notches(now, o)[1].map(|(_, zone)| zone)
}

/// Position (of 255) from which on a finger presses a pedal with a notch.
const HELD: u8 = 25;

/// Whether the notch in `zone` holds a finger with the trigger at `pull`: from the first pressure on until it has passed the notch.
pub(crate) fn rests(pull: u8, zone: u8) -> bool {
    pull >= HELD && !crate::feel::past(u32::from(pull) * 100 / 255, zone)
}

/// Diagnostic builds: a line when the title's notch disappears and when it returns; and every 30 s how long the notch held R2, and how often its effect or
/// the power of its motor (`r2`) changed meanwhile.
pub(crate) fn note(now: &Now, zone: Option<u8>, r2: (Option<Bytes>, u8)) {
    struct Told {
        there: Option<(bool, Instant)>,
        lines: u32,
        since: Instant,
        last: Instant,
        held: f32,
        was: Option<(Option<Bytes>, u8)>,
        changes: u32,
    }
    static TOLD: Mutex<Option<Told>> = Mutex::new(None);
    const LINES: u32 = 80;
    if !crate::haptics::measure::ON {
        return;
    }
    let at = Instant::now();
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    let told = told.get_or_insert(Told { there: None, lines: 0, since: at, last: at, held: 0.0, was: None, changes: 0 });
    let there = now.titles[1].is_some_and(t::is_throttle_notch);
    if !now.in_vehicle {
        told.there = None;
    } else if told.there.is_none_or(|(was, _)| was != there) {
        if let Some((_, since)) = told.there.replace((there, at)).filter(|_| told.lines < LINES) {
            told.lines += 1;
            let (speed, gear) = (crate::ride::speed().unwrap_or(-1.0), crate::telemetry::engine().map(|e| e.gear));
            let is = match now.titles[1] {
                _ if there => "is back".to_owned(),
                Some(Trigger::Off) | None => "is gone".to_owned(),
                Some(e) => format!("gives way to {e:?}"),
            };
            tracing::info!("TEST limiter: the title's notch {is} after {:.2} s; {speed:.1} m/s, gear {gear:?}, pulls {:?}, {:?}, L2 {:?}", at.duration_since(since).as_secs_f32(), now.pulls, now.rolls, now.titles[0]);
        }
    }
    let took = at.duration_since(std::mem::replace(&mut told.last, at)).as_secs_f32().min(0.1);
    if zone.is_some_and(|zone| rests(now.pulls[1], zone)) {
        told.held += took;
        told.changes += u32::from(told.was.replace(r2).is_some_and(|was| was != r2));
    } else {
        told.was = None;
    }
    if at.duration_since(told.since).as_secs() >= 30 {
        if told.held > 0.0 {
            tracing::info!("TEST limiter: 30 s: the notch held R2 for {:.1} s, its effect or power changed {}x meanwhile", told.held, told.changes);
        }
        (told.since, told.held, told.changes) = (at, 0.0, 0);
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::ride::Rolls;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
    const NOTCH: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    const OFF: Option<Trigger> = Some(Trigger::Off);

    fn car() -> Now {
        Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() }
    }

    fn motorcycle() -> Now {
        Now { kind: Kind::Motorcycle, ..car() }
    }

    fn all() -> Options {
        Options { notch: 1, notch_zone: 5, bike_notch: 2, reverse_notch: 4, ..Options::default() }
    }

    /// On R2 of a car or a motorcycle, and on L2 where it drives a car backwards.
    #[test]
    fn where_there_is_a_notch() {
        let back = Now { titles: [OFF; 2], rolls: Rolls::Back, ..car() };
        assert_eq!([car(), motorcycle(), back].map(|now| notches(&now, &all())), [[None, Some((1, 5))], [None, Some((2, 5))], [Some((4, 5)), Some((1, 5))]]);
        assert_eq!(notches(&back, &Options { reverse: false, ..all() }), [None, Some((1, 5))]);
        assert_eq!(notches(&back, &Options { notch_zone: 1, ..all() }), [Some((4, 3)), Some((1, 3))], "not before the third zone");
        let gun = Some(Trigger::Weapon { start: 2, end: 6, strength: 3 });
        let none = [
            Now { titles: [Some(t::STARTING); 2], ..car() }, Now { titles: [Some(BRAKE), gun], ..car() }, Now { titles: [Some(BRAKE), Some(t::HOTWIRE)], ..car() },
            Now { kind: Kind::Boat, ..car() }, Now { kind: Kind::Bicycle, ..car() }, Now { in_vehicle: false, ..car() },
        ];
        for now in none {
            assert_eq!((notches(&now, &all()), zone(&now, &all())), ([None; 2], None), "{now:?}");
        }
        assert_eq!([(car(), all()), (motorcycle(), all()), (car(), Options { notch: 0, ..all() })].map(|(now, o)| zone(&now, &o)), [Some(5), Some(5), None]);
        // The driver of a motorcycle fires with the bumpers.
        assert_eq!(notches(&Now { titles: [Some(BRAKE), gun], ..motorcycle() }, &all())[1], Some((2, 5)));
    }

    /// With a layer that has the limiter, the notch is there only while the limit applies, and at its end unless that can be moved. The effect of a wheel
    /// at an obstacle takes the place of the title's notch for a moment.
    #[test]
    fn it_follows_the_limiter_of_the_layer() {
        for zone in 3..=9 {
            let o = Options { notch_zone: zone, ..all() };
            for (now, level) in [(car(), 1), (motorcycle(), 2)] {
                let is = |r2, notched| notches(&Now { titles: [Some(BRAKE), r2], notched, ..now }, &o)[1];
                for r2 in [Some(NOTCH), Some(Trigger::Feedback { position: 0, strength: 2 })] {
                    assert_eq!([true, false].map(|notched| is(r2, notched)), [Some((level, t::NOTCH_AT)), Some((level, zone))]);
                    assert_eq!(notches(&Now { titles: [Some(BRAKE), r2], notched: true, shifts: true, ..now }, &o)[1], Some((level, zone)));
                }
                for r2 in [OFF, None] {
                    assert_eq!([true, false].map(|notched| is(r2, notched)), [None, Some((level, zone))]);
                }
            }
        }
    }

    /// The title receives the end of its limit at the notch, wherever that is: the notch has the same width there, and the whole travel remains, without a
    /// jump.
    #[test]
    fn the_limit_ends_at_the_notch() {
        for zone in 3..=9u8 {
            let to: Vec<i32> = (0..=255u8).map(|r2| i32::from(shifted(r2, zone))).collect();
            assert_eq!((to[0], to[255]), (0, 255));
            assert!(to.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] <= if zone == 9 { 12 } else { 3 }), "{zone}: {to:?}");
            let at = (51 * i32::from(zone) + 1) / 2;
            assert!((0..20).all(|past| (to[(at + past) as usize] - 179 - past).abs() <= 1), "{zone}: {to:?}");
        }
        assert!((0..=255).all(|r2| [0, t::NOTCH_AT].map(|zone| shifted(r2, zone)) == [r2; 2]));
    }

    /// It begins with the next pull, and ends at once.
    #[test]
    fn a_shift_never_moves_the_throttle_under_a_finger() {
        let now = Now { notched: true, shifts: true, ..car() };
        let o = Options { notch_zone: 3, ..all() };
        shifts(&now, &o, false);
        assert_eq!([0, 77, 255].map(told), [0, 77, 255]);
        told(120);
        shifts(&now, &o, true);
        assert_eq!([120, 77, 5, 77, 120].map(told), [120, 77, 12, 179, 210], "from the release on");
        shifts(&now, &Options { notch_zone: 5, ..o }, true);
        assert_eq!([77, 0, 128].map(told), [179, 0, 179]);
        // In the pause menu R2 zooms the map. Nor is there a shift without the limiter of a layer, without the notch, and on foot.
        for (now, o) in [(Now { paused: true, ..now }, o), (Now { notched: false, ..now }, o), (now, Options { notch: 0, ..o }), (Now { in_vehicle: false, ..now }, o)] {
            shifts(&now, &o, true);
            assert_eq!(told(77), 77);
        }
    }

    /// The notch holds the finger from the first pressure on until it has been passed, without a gap.
    #[test]
    fn where_the_notch_holds_a_finger() {
        for zone in 3..=9u8 {
            let rests: Vec<u8> = (0..=255u8).filter(|&pull| rests(pull, zone)).collect();
            assert_eq!((rests[0], rests.len()), (HELD, usize::from(rests[rests.len() - 1] - HELD) + 1), "{zone}");
            assert_eq!(u32::from(rests[rests.len() - 1]) * 100 / 255, (10 * u32::from(zone) + 12).min(96), "{zone}");
        }
        assert!(!rests(0, 3) && !rests(255, 9));
    }
}
