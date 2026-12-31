//! Detects that the player switches the radio of a vehicle with the d-pad: of the vehicle the player sits in, and on foot of the
//! last one, on whose deck or next to which the player stands. The haptics are one click (haptics/items.rs): on, off, or another
//! station. Radios in rooms are in switches.rs.
//!
//! The title has no event for this. Its natives are queried for the state of the radio, slowly as long as nothing happens, and
//! each frame after the d-pad has been pressed. A radio also changes for other reasons: the engine starts, a mission begins, the
//! player gets in. A change therefore counts only while the d-pad is held or shortly after it has been released, and on foot also
//! while the title runs an interaction of the player with an object, which goes on after the button has been released.

use std::sync::Mutex;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::falls::{PEOPLE, one};
use crate::ground::player_ped;
use crate::haptics::items::{Hand, Switched, in_use, switched};
use crate::haptics::measure;
use crate::pad::{DOWN, LEFT, RIGHT, UP};
use crate::switches::{Entity, place_of, radio};
use crate::vh::Api;

const DPAD: u32 = UP | DOWN | LEFT | RIGHT;
/// Distance up to which the player on foot can switch the radio of a vehicle, from its centre (m): the length of a boat's deck,
/// and a car from outside.
const REACH: f32 = 5.0;
/// Depth of the ray that finds a vehicle under the player (m).
const DOWN_TO: f32 = 1.6;

// Times in ms.
/// A change counts for this long after the d-pad has been released, and after the end of an interaction.
const THUMB: u64 = 500;
const USED: u64 = 800;
/// Interval of the queries as long as nothing happens.
const SLOWLY: u64 = 500;
/// Two changes within this time are one: on and off; a station after another one; a station after the radio was switched on.
const APART: u64 = 400;
const TUNED_APART: u64 = 120;
const TUNES_AFTER: u64 = 600;
/// Maximum number of log lines.
const LINES: u32 = 200;

/// Queries to the title. The tests replace them.
trait Natives {
    /// The vehicle, and whether the player sits in it. `well`: also one that the player has not used before.
    fn vehicle(&self, well: bool) -> Option<(Entity, bool)>;
    /// Whether its radio is on, and the station.
    fn radio(&self, of: Entity) -> (bool, u32);
}

struct Stereo {
    /// The vehicle, whether the player sits in it, and the last state of its radio.
    of: Option<(Entity, bool)>,
    radio: Option<(bool, u32)>,
    /// When the vehicle and its radio were last queried.
    looked: u64,
    read: u64,
    /// When the d-pad was last held, and when an interaction last ran; None: never.
    held: bool,
    thumb: Option<u64>,
    used: Option<u64>,
    /// When the radio was last switched on or off, and when its station last changed.
    told: Option<u64>,
    tuned: Option<u64>,
    lines: u32,
}

impl Stereo {
    const NEW: Self = Self { of: None, radio: None, looked: 0, read: 0, held: false, thumb: None, used: None, told: None, tuned: None, lines: 0 };

    /// Processes a frame at `ms`. `held`: the d-pad; `uses`: an interaction with an object runs. Returns what the player has
    /// switched, and in which hand.
    fn frame(&mut self, ms: u64, held: bool, uses: bool, natives: &impl Natives) -> Option<(Switched, Hand)> {
        let pressed = held && !self.held;
        self.held = held;
        self.thumb = if held { Some(ms) } else { self.thumb };
        self.used = if uses { Some(ms) } else { self.used };
        let lately = |then: Option<u64>, long: u64| then.is_some_and(|then| ms.saturating_sub(then) < long);
        if pressed || ms.saturating_sub(self.looked) >= SLOWLY {
            self.looked = ms;
            let found = natives.vehicle(lately(self.thumb, THUMB) || lately(self.used, USED));
            if found.map(|f| f.0) != self.of.map(|f| f.0) {
                // The first state of another vehicle is no change.
                self.radio = None;
            }
            self.of = found;
        }
        let (of, sits) = self.of?;
        let by_thumb = lately(self.thumb, THUMB);
        let by_use = !sits && lately(self.used, USED);
        if !by_thumb && !by_use && ms.saturating_sub(self.read) < SLOWLY {
            return None;
        }
        self.read = ms;
        let now = natives.radio(of);
        let was = self.radio.replace(now)?;
        let what = match (was, now) {
            ((was, _), (is, _)) if was != is => if is { Switched::On } else { Switched::Off },
            ((true, was), (true, is)) if was != 0 && is != 0 && was != is => Switched::Tuned,
            _ => return None,
        };
        let same = if what == Switched::Tuned { lately(self.tuned, TUNED_APART) || lately(self.told, TUNES_AFTER) } else { lately(self.told, APART) };
        let felt = (by_thumb || by_use) && !same;
        self.lines += 1;
        if measure::ON && self.lines <= LINES {
            let since = self.thumb.map_or("never used".to_owned(), |then| if held { "held".to_owned() } else { format!("released {} ms ago", ms - then) });
            let why = if felt { "felt" } else if same { "the same switch" } else { "not the player" };
            tracing::info!("stereo: {what:?} {:X}, station {:X} after {:X}, {}, d-pad {since}, interaction {by_use}: {why}", of[0], now.1, was.1, if sits { "in it" } else { "on foot" });
        }
        if !felt {
            return None;
        }
        *(if what == Switched::Tuned { &mut self.tuned } else { &mut self.told }) = Some(ms);
        Some((what, if sits { Hand::Dash } else { Hand::Right }))
    }
}

/// VEHICLE_USING (ped, 0) -> the vehicle the player sits in; LAST_VEHICLE () -> the last one the player was in.
struct Script<'a>(&'a Api, Entity);

impl Natives for Script<'_> {
    fn vehicle(&self, well: bool) -> Option<(Entity, bool)> {
        let Script(api, ped) = *self;
        let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells) } else { [0; 2] };
        let sits = ask(crate::ride::VEHICLE_USING, &[ped[0], ped[1], 0]);
        if sits != [0; 2] {
            return Some((sits, true));
        }
        let me = one(player_ped(crate::title::base())?, PEOPLE)?.place;
        let last = ask(crate::ride::LAST_VEHICLE, &[]);
        let near = |of: Entity| place_of(api, of).is_some_and(|at| (at[0] - me[0]).hypot(at[1] - me[1]).hypot(at[2] - me[2]) < REACH);
        if last != [0; 2] && near(last) {
            return Some((last, false));
        }
        // One ray each time the d-pad is pressed.
        if well { crate::cover::vehicle(api, me, DOWN_TO, ped).map(|of| (of, false)) } else { None }
    }

    fn radio(&self, of: Entity) -> (bool, u32) {
        radio(self.0, of)
    }
}

/// Called by small.rs each frame.
pub(crate) fn poll(api: &Api, ped: Entity) {
    static STEREO: Mutex<Stereo> = Mutex::new(Stereo::NEW);
    if crate::title::base() == 0 {
        return;
    }
    // SAFETY: a plain query.
    let ms = unsafe { GetTickCount64() };
    let mut stereo = STEREO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((what, hand)) = stereo.frame(ms, crate::pad::held() & DPAD != 0, in_use(), &Script(api, ped)) {
        switched(what, hand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const BOAT: Entity = [7, 1];
    const CAR: Entity = [8, 1];

    struct World {
        vehicle: Cell<Option<(Entity, bool)>>,
        /// The player has not used the vehicle before.
        new: Cell<bool>,
        radio: RefCell<(bool, u32)>,
        asked: Cell<u32>,
    }

    impl Natives for World {
        fn vehicle(&self, well: bool) -> Option<(Entity, bool)> {
            self.asked.set(self.asked.get() + 1);
            self.vehicle.get().filter(|_| well || !self.new.get())
        }

        fn radio(&self, _: Entity) -> (bool, u32) {
            self.asked.set(self.asked.get() + 1);
            *self.radio.borrow()
        }
    }

    fn world(sits: bool) -> World {
        World { vehicle: Cell::new(Some((BOAT, sits))), new: Cell::new(false), radio: RefCell::new((false, 0)), asked: Cell::new(0) }
    }

    /// Runs from `from` to `to` ms with 60 frames per second. `held`, `uses`: whether at this time; `does`: changes the world.
    fn runs(stereo: &mut Stereo, world: &World, [from, to]: [u64; 2], held: impl Fn(u64) -> bool, uses: impl Fn(u64) -> bool, does: impl Fn(u64, &World)) -> Vec<(Switched, Hand)> {
        (from..to).step_by(16).filter_map(|ms| { does(ms, world); stereo.frame(ms, held(ms), uses(ms), world) }).collect()
    }

    fn sets(at: u64, to: (bool, u32)) -> impl Fn(u64, &World) {
        move |ms, world| if ms >= at && ms < at + 16 { *world.radio.borrow_mut() = to }
    }

    #[test]
    fn a_radio_is_switched_with_the_d_pad() {
        for (sits, hand) in [(true, Hand::Dash), (false, Hand::Right)] {
            let (mut stereo, world) = (Stereo::NEW, world(sits));
            // Held until it is on, another station with a tap, and off as the d-pad is released.
            assert_eq!(runs(&mut stereo, &world, [1000, 4000], |ms| (2000..2800).contains(&ms), |_| false, sets(2600, (true, 4))), [(Switched::On, hand)]);
            assert_eq!(runs(&mut stereo, &world, [4000, 6000], |ms| (5000..5080).contains(&ms), |_| false, sets(5150, (true, 6))), [(Switched::Tuned, hand)]);
            assert_eq!(runs(&mut stereo, &world, [6000, 9000], |ms| (7000..7600).contains(&ms), |_| false, sets(7700, (false, 0))), [(Switched::Off, hand)]);
        }
    }

    #[test]
    fn a_radio_that_changes_by_itself_is_not_felt() {
        let (mut stereo, world) = (Stereo::NEW, world(true));
        let never = |_: u64| false;
        // With the engine, long after the d-pad was used, and with another vehicle.
        assert_eq!(runs(&mut stereo, &world, [1000, 4000], never, never, sets(2600, (true, 4))), []);
        assert_eq!(runs(&mut stereo, &world, [4000, 8000], |ms| ms < 5000, never, sets(5600, (true, 5))), []);
        world.vehicle.set(Some((CAR, true)));
        *world.radio.borrow_mut() = (false, 0);
        assert_eq!(runs(&mut stereo, &world, [8000, 9000], |ms| ms >= 8000, never, |_, _| ()), []);
        // Nothing is queried on foot away from vehicles, except for one, twice a second.
        world.vehicle.set(None);
        world.asked.set(0);
        assert_eq!(runs(&mut stereo, &world, [9000, 19_000], never, never, |_, _| ()), []);
        assert!(world.asked.get() <= 21, "{}", world.asked.get());
    }

    #[test]
    fn an_interaction_on_deck_counts_until_it_is_over() {
        let (mut stereo, world) = (Stereo::NEW, world(false));
        // The d-pad starts it, and the radio follows 1.5 s after it has been released.
        let uses = |ms: u64| (2100..4400).contains(&ms);
        assert_eq!(runs(&mut stereo, &world, [1000, 6000], |ms| (2000..2100).contains(&ms), uses, sets(3600, (true, 4))), [(Switched::On, Hand::Right)]);
        // The same on a boat that the player has not used before.
        *world.radio.borrow_mut() = (false, 0);
        world.new.set(true);
        let mut another = Stereo::NEW;
        assert_eq!(runs(&mut another, &world, [1000, 6000], |ms| (2000..2100).contains(&ms), uses, sets(3600, (true, 4))), [(Switched::On, Hand::Right)]);
        assert_eq!(runs(&mut another, &world, [6000, 9000], |ms| (7000..8000).contains(&ms), |_| false, sets(7700, (false, 0))), [(Switched::Off, Hand::Right)]);
        world.new.set(false);
        *world.radio.borrow_mut() = (true, 4);
        // In the driver's seat an interaction is no evidence.
        world.vehicle.set(Some((BOAT, true)));
        assert_eq!(runs(&mut stereo, &world, [6000, 9000], |_| false, |_| true, sets(7600, (false, 0))), []);
    }

    #[test]
    fn two_changes_at_once_are_one_click() {
        let (mut stereo, world) = (Stereo::NEW, world(true));
        let both = |ms: u64, world: &World| match ms { 2600..=2615 => *world.radio.borrow_mut() = (true, 4), 2700..=2715 => *world.radio.borrow_mut() = (true, 6), _ => () };
        assert_eq!(runs(&mut stereo, &world, [1000, 4000], |ms| ms >= 2000, |_| false, both), [(Switched::On, Hand::Dash)]);
    }
}
