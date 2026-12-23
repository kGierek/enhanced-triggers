//! The colour of the car the player gets into: the light bar shows it until the engine starts.
//! In this title a car's paint is a shop item in one of its slots, and an item provides its
//! colour (VISE's docs/re-deep/vehicle-paints-cosmetics-1.0.2.1.md, MIT). Queried from the
//! title by the script; the log shows the result for each car.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::ride::Kind;
use crate::vh::Api;

/// GET_VEHICLE_PED_IS_ENTERING (ped as two cells, bool) -> the vehicle as two cells, 0: none.
const ENTERING: u64 = 0x27C8_5A03_06D9_6E51;
const ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
/// (vehicle as two cells, slot) -> the item in it (u32; 0 or -1: none).
const ITEM_IN_SLOT: u64 = 0x5F92_5840_40AF_FA8B;
/// (item, &r, &g, &b) -> whether it is a paint.
const PAINT_RGB: u64 = 0xCC96_74C5_3671_0C5C;
/// The body's paint (PAINT1_COLOUR); for the log its other two and the pearl.
const SLOTS: [u64; 4] = [0xFDB5_08CB, 0x9685_3611, 0x5A3D_8325, 0x32A8_7BF6];

/// How often the title is queried on foot for the vehicle the player is getting into (ms), and how often
/// a car is queried for its paint, which can be changed in game; sooner while no paint has been reported.
const ON_FOOT: u64 = 100;
const AGAIN: u64 = 2000;
const SOON: u64 = 250;
/// Shown this long at least, where the engine runs already.
const LEAST: u64 = 2000;

struct Coat {
    /// The car the player is getting into or sitting in; all zero: none.
    car: [u64; 2],
    /// When the player was last seen not getting into a car, and when the car was last queried for its paint.
    asked: u64,
    looked: u64,
    paint: Option<(u32, [u8; 3])>,
    lines: u32,
}

/// The car's paint (bit 31: there is one), and since when the player has been getting in (ms).
static PAINT: AtomicU32 = AtomicU32::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);
/// Whether the player sits in the car, per the natives: `in_vehicle` is cleared after a second in a scene.
static SEATED: AtomicBool = AtomicBool::new(false);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// The light bar colour while the player gets into a car, until its engine `runs`.
pub(crate) fn now(now: &crate::feel::Now, runs: bool) -> Option<[u8; 3]> {
    let [_, r, g, b] = PAINT.load(Relaxed).to_be_bytes();
    (PAINT.load(Relaxed) >> 31 != 0 && !now.paused && shown(now.in_vehicle || SEATED.load(Relaxed), runs, ticks().saturating_sub(SINCE.load(Relaxed)))).then_some([r, g, b])
}

/// Whether the colour is still shown; `since`: time since the player started to get in (ms).
fn shown(seated: bool, runs: bool, since: u64) -> bool {
    !seated || !runs || since < LEAST
}

/// A paint's colour as the bar is to have it. A screen's values are not how much light there
/// is (half of one is a fifth of it), so the three are mixed as the palette's own colours are.
/// It is as bright as the paint, a deep colour brighter, so that it can be told.
fn led(rgb: [u8; 3]) -> [u8; 3] {
    let most = f32::from(rgb.into_iter().max().unwrap_or(0));
    if most == 0.0 {
        return [0; 3];
    }
    let deep = 1.0 - f32::from(rgb.into_iter().min().unwrap_or(0)) / most;
    let bright = 255.0 * (most / 255.0).powf(1.0 - 0.6 * deep);
    rgb.map(|v| (bright * (f32::from(v) / most).powf(2.2)).round() as u8)
}

/// The item in a slot of `car`, and its colour.
fn paint_in(api: &Api, car: [u64; 2], slot: u64) -> Option<(u32, [u8; 3])> {
    let item = api.ask(ITEM_IN_SLOT, &[car[0], car[1], slot])[0] as u32;
    if matches!(item, 0 | u32::MAX) {
        return None;
    }
    // Eight bytes each: more than the title writes.
    let mut rgb = [0u64; 3];
    let [r, g, b] = &mut rgb;
    let is = api.ask(PAINT_RGB, &[u64::from(item), &raw mut *r as u64, &raw mut *g as u64, &raw mut *b as u64])[0] & 0xFF != 0;
    is.then(|| (item, rgb.map(|v| (v as u32 as i32).clamp(0, 255) as u8)))
}

/// Called from the script each frame: `seat` is the vehicle the player drives (all zero: none).
pub(crate) fn poll(api: &Api, seat: [u64; 2]) {
    static COAT: Mutex<Coat> = Mutex::new(Coat { car: [0; 2], asked: 0, looked: 0, paint: None, lines: 0 });
    let mut coat = COAT.lock().unwrap_or_else(|e| e.into_inner());
    SEATED.store(seat != [0; 2], Relaxed);
    let there = || [PLAYER_PED_ID, ENTITY_MODEL, ITEM_IN_SLOT, PAINT_RGB].iter().all(|&id| api.has(id));
    if !crate::settings::paint_light() || !there() {
        (coat.car, coat.paint) = ([0; 2], None);
        PAINT.store(0, Relaxed);
        return;
    }
    let ms = ticks();
    let car = if seat != [0; 2] {
        seat
    } else if ms.saturating_sub(coat.asked) < ON_FOOT {
        return;
    } else {
        coat.asked = ms;
        match api.ask(PLAYER_PED_ID, &[]) {
            [a, b] if [a, b] != [0; 2] && api.has(ENTERING) => api.ask(ENTERING, &[a, b, 0]),
            _ => [0; 2],
        }
    };
    if car == [0; 2] {
        (coat.car, coat.paint) = (car, None);
        PAINT.store(0, Relaxed);
        return;
    }
    let fresh = car != coat.car;
    if fresh {
        (coat.car, coat.paint, coat.looked) = (car, None, 0);
        SINCE.store(ms, Relaxed);
    }
    if ms.saturating_sub(coat.looked) < if coat.paint.is_some() { AGAIN } else { SOON } {
        return;
    }
    coat.looked = ms;
    // A car or a motorcycle: what floats, flies or is pedalled has none of this.
    let model = api.ask(ENTITY_MODEL, &car)[0];
    let kind = crate::ride::of_model(model);
    let road = matches!(kind, None | Some(Kind::Other | Kind::Motorcycle)) && crate::models::JETSKIS.binary_search(&model).is_err();
    let paint = road.then(|| paint_in(api, car, SLOTS[0])).flatten();
    let shown = paint.map(|(_, rgb)| led(rgb));
    PAINT.store(shown.map_or(0, |[r, g, b]| u32::from_be_bytes([0x80, r, g, b])), Relaxed);
    if (fresh || paint != coat.paint) && coat.lines < 100 {
        coat.lines += 1;
        let place = if seat == car { "in the seat" } else { "as he gets in" };
        match (paint, shown) {
            (Some((item, rgb)), Some(led)) => {
                let others = [1, 2, 3].map(|i| paint_in(api, car, SLOTS[i]).map(|p| p.1));
                tracing::info!("paint: {rgb:?} by the title (item {item:#010x}), {led:?} on the bar, {place}; its other paints: {others:?}");
            }
            _ => tracing::info!("paint: none told ({kind:?}), {place}"),
        }
    }
    coat.paint = paint;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paint_is_shown_as_light() {
        // As the palette has orange, yellow and pink.
        for (paint, bar) in [([255, 140, 0], [255, 68, 0]), ([255, 200, 0], [255, 149, 0]), ([255, 105, 180], [255, 36, 119])] {
            assert_eq!(led(paint), bar);
        }
        assert_eq!((led([0; 3]), led([255; 3]), led([8; 3])), ([0; 3], [255; 3], [8; 3]), "black is dark");
        // Deep ones are to be seen: navy, dark red, dark green, each in its own colour.
        for (paint, one) in [([10, 20, 60], 2), ([90, 10, 10], 0), ([10, 40, 15], 1)] {
            let bar = led(paint);
            assert!(bar[one] >= 80 && (0..3).all(|i| i == one || bar[i] < 20), "{paint:?}: {bar:?}");
        }
        let grey = led([120; 3]);
        assert!(grey == [120; 3], "a grey is no colour: as bright as it is");
    }

    #[test]
    fn it_is_there_until_the_engine_runs() {
        assert!(shown(false, false, 0) && shown(false, true, 9000), "as he gets in");
        assert!(shown(true, false, 60_000), "in the seat, the engine off");
        assert!(shown(true, true, 1999) && !shown(true, true, 2000), "it runs already: two seconds");
        // The bits: a colour, the car's own; none while there is no car.
        let car = |in_vehicle| crate::feel::Now { in_vehicle, ..Default::default() };
        assert_eq!(now(&car(true), false), None);
        PAINT.store(u32::from_be_bytes([0x80, 1, 2, 3]), Relaxed);
        assert_eq!(now(&car(true), false), Some([1, 2, 3]));
        assert_eq!(now(&car(true), true), None, "long ago");
        assert_eq!(now(&crate::feel::Now { paused: true, ..car(true) }, false), None);
        PAINT.store(0, Relaxed);
    }
}
