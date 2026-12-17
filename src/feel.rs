//! What the triggers are to feel like now: the Enhanced style of the VODKA
//! pull request #2443 (`enhance` in its `playstation.rs`), from the title's own
//! effects, the weapon in hand, the vehicle and the menu's options.

use crate::ride::{Kind, Rolls};
use crate::trigger::{self as t, Options, Style, Trigger};

pub(crate) type Bytes = [u8; 11];
/// A trigger let go.
pub(crate) const FREE: Bytes = [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// Whether L2 and R2 are past the first click.
    Car([bool; 2]),
    Bike,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Now {
    /// The pause menu is open: L2 and R2 zoom its map.
    pub paused: bool,
    /// A weight has just fallen on the player.
    pub hit: bool,
    /// The fishing rod is in the hands.
    pub fishing: Option<crate::fishing::Fishing>,
    /// A set in the gym is being done.
    pub gym: Option<crate::gym::Lifting>,
    /// The last effect the title asked of L2 and of R2.
    pub titles: [Option<Trigger>; 2],
    pub group: u32,
    pub hash: u32,
    pub in_vehicle: bool,
    pub kind: Kind,
    pub rolls: Rolls,
    /// A car that pulls away, and that at full gas.
    pub slow: bool,
    pub launch: bool,
    /// L2 is pressed to its end.
    pub brake_at_end: bool,
    /// L1, which holds the weapon wheel open.
    pub wheel: bool,
    /// The title has let R2 go for a moment now, while L2 still aims.
    pub cannot_fire: bool,
    pub starting: Option<Start>,
    /// A plane or a helicopter waits for R2 to start it.
    pub air_start: bool,
    /// By a switch, not a lever.
    pub switch: bool,
}

/// L2's and R2's bytes; `None` leaves that trigger to the layer.
pub(crate) fn wanted(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    match style {
        Style::Game => return [None; 2],
        Style::Off => return [Some(FREE); 2],
        Style::Enhanced => {}
    }
    // The title has let go of both there. With an effect of its own it only hangs for a
    // moment: no change then.
    if now.paused && now.titles.iter().all(|t| t.is_none_or(|t| t == Trigger::Off)) {
        return now.titles.map(|title| title.map(t::encode));
    }
    if now.hit && options.gym_hit > 0 && !now.in_vehicle {
        return [Some(t::encode(t::buzz(t::HIT, options.gym_hit))); 2];
    }
    if let Some(fishing) = now.fishing && !now.wheel {
        use crate::fishing::Shake;
        let buzz = |effect| Some(t::encode(t::buzz(effect, options.bite)));
        return match fishing.shake {
            Some(Shake::Nibble) if options.bite > 0 => [buzz(t::NIBBLE); 2],
            Some(Shake::Bite) if options.bite > 0 => [buzz(t::BITE); 2],
            Some(Shake::Pull) if options.bite > 0 => [buzz(t::PULL), Some(FREE)],
            Some(Shake::Snip) if options.line_cut => [Some(t::encode(t::SNIP)); 2],
            _ if options.rod => fishing.hold.map(|effect| Some(t::encode(effect))),
            _ => now.titles.map(|title| title.map(t::encode)),
        };
    }
    if let Some(set) = now.gym {
        if set.gives_way == 2 && options.gym_buzz > 0 {
            return [Some(t::encode(t::buzz(t::JERK, options.gym_buzz))); 2];
        }
        if (set.struggle || set.gives_way == 1) && options.gym_buzz > 0 {
            return [Some(t::encode(t::buzz(t::STRUGGLE, options.gym_buzz))); 2];
        }
        if set.tremble && options.gym_buzz > 0 {
            return [Some(t::encode(t::buzz(t::TREMBLE, options.gym_buzz))); 2];
        }
        let effect = match set.kind {
            crate::gym::Kind::Kettlebell if options.kettlebell => crate::gym::growing(set),
            crate::gym::Kind::Kettlebell => Trigger::Off,
            _ if options.gym == 2 => crate::gym::growing(set),
            _ if options.gym == 1 => now.titles[0].unwrap_or(Trigger::Off),
            _ => Trigger::Off,
        };
        return [Some(t::scale_encoded(t::encode(effect), options.gym_strength)); 2];
    }
    let two_wheels = matches!(now.kind, Kind::Motorcycle | Kind::Bicycle);
    let boat = now.in_vehicle && now.kind == Kind::Boat;
    let options = if two_wheels { Options { brake: options.bike_brake, brake_buzz: options.bike_brake_buzz, ..options } } else { options };
    // A boat has no brake, and its own throttle.
    let options = if boat { Options { throttle: 0, slow_throttle: false, launch: options.boat_engine, ..options } } else { options };
    let options = if boat && options.boat_free { Options { brake: 0, reverse: false, ..options } } else { options };
    let mut raw: [Option<Bytes>; 2] =
        std::array::from_fn(|i| now.titles[i].map(|effect| t::encode(t::enhance_on(effect, i == 0, now.group, options))));
    // Not aiming: the title's own resistance, which the pull request's rules
    // would take for that.
    if now.titles[0] == Some(t::STARTING) {
        raw[0] = Some(t::encode(t::STARTING));
    }
    // A weapon's effect on R2. Who drives shoots with the bumpers: R2 stays the throttle.
    let shoots = now.starting.is_none() && matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    let idle = |slot: &Option<Bytes>| slot.is_none_or(|b| b[0] == FREE[0]);
    let braking = now.titles[0].is_some_and(t::is_vehicle_brake);
    let bike = now.kind == Kind::Motorcycle;
    let flies = now.in_vehicle && matches!(now.kind, Kind::Plane | Kind::Helicopter);
    if flies && now.starting.is_none() {
        // L2 pulls the throttle back, R2 pushes it forward. The title gives nothing; a
        // weapon's stays.
        let levers = if now.kind == Kind::Plane { [options.levers; 2] } else { options.heli };
        let levers = levers.map(|strength| if strength > 0 { t::encode(Trigger::Feedback { position: 1, strength }) } else { FREE });
        for ((slot, title), lever) in raw.iter_mut().zip(now.titles).zip(levers) {
            if title.is_none_or(|e| e == Trigger::Off || t::is_vehicle_brake(e) || t::is_throttle_notch(e)) {
                *slot = Some(lever);
            }
        }
        if now.air_start && options.air_start && raw[1] == Some(levers[1]) {
            raw[1] = Some(t::encode(if now.switch { t::START_SWITCH } else { t::START_PLANE }));
        } else if now.launch && options.plane_engine > 0 && raw[1] == Some(levers[1]) {
            raw[1] = Some(t::encode(t::buzz(t::BOAT_ENGINE, options.plane_engine)));
        }
    } else if now.in_vehicle && now.kind == Kind::Bicycle {
        // Pedals push back a little; the brake is a light lever, not while it
        // stands or is pushed back.
        let lever = options.brake > 0 && now.rolls != Rolls::Back;
        raw = [Some(if lever { t::encode(t::brake(Trigger::Off, 1)) } else { FREE }), Some(if options.pedals { t::encode(t::THROTTLE) } else { FREE })];
    } else if braking || now.in_vehicle {
        // R2 is a pedal even when the title sends it nothing; so is L2 while
        // it reverses.
        // A motorcycle's grip takes the place of the title's notch.
        if bike && now.titles[1] != Some(t::STARTING) {
            raw[1] = Some(t::bike_throttle(options).map_or(FREE, t::encode));
        } else if boat && idle(&raw[1]) {
            let lever = t::bike_throttle(Options { bike_throttle: options.boat_throttle, ..options });
            raw[1] = Some(lever.map_or(FREE, t::encode));
        } else if idle(&raw[1]) && let Some(pedal) = t::throttle(options) {
            raw[1] = Some(t::encode(pedal));
        }
        if !braking && !bike && options.reverse && idle(&raw[0]) && let Some(pedal) = t::throttle(options) {
            raw[0] = Some(t::encode(pedal));
        }
        if braking && options.brake_buzz > 0 && options.brake > 0 && now.brake_at_end {
            raw[0] = Some(t::encode(t::buzz(t::BRAKE_END, options.brake_buzz)));
        }
        // A motorcycle's brake lever is there as long as it goes forward. Pushed
        // back by foot there is none, where the title keeps its brake's.
        if bike && now.rolls == Rolls::Forward && now.starting.is_none() && idle(&raw[0]) {
            raw[0] = Some(t::encode(t::brake(Trigger::Off, options.brake)));
        } else if bike && now.rolls == Rolls::Back && now.titles[0] != Some(t::STARTING) {
            raw[0] = Some(FREE);
        }
        if now.slow && options.slow_throttle && now.starting.is_none() && raw[1].is_none_or(|b| b == FREE) {
            raw[1] = Some(t::encode(t::THROTTLE));
        }
        if now.launch && options.launch > 0 && now.starting.is_none() {
            raw[1] = Some(t::encode(t::buzz(if boat { t::BOAT_ENGINE } else { t::LAUNCH }, options.launch)));
        }
        match now.starting {
            // Either trigger starts it.
            Some(Start::Car(second)) if options.start_car => raw = second.map(|s| Some(t::encode(t::START_CAR[usize::from(s)]))),
            Some(Start::Bike) if options.start_bike => raw = [Some(t::encode(t::START_BIKE)); 2],
            _ => {}
        }
    } else {
        if options.throw_click && idle(&raw[1]) && let Some(click) = t::idle_r2(now.group, now.hash) {
            raw[1] = Some(t::encode(click));
        }
        // Loading, and with nothing left to load, the title lets R2 go.
        if options.empty_click != 0 && now.cannot_fire && idle(&raw[1]) && t::weapon_profile(now.group).is_some() {
            raw[1] = Some(t::encode(if options.empty_click == 1 { t::EMPTY_WEAK } else { t::EMPTY }));
        }
        if options.wheel_free && now.wheel {
            raw = [Some(FREE); 2];
        }
    }
    // The minigame that starts a car is the title's alone: it is played by feel.
    if now.titles[1] == Some(t::HOTWIRE) {
        raw = now.titles.map(|title| title.map(t::encode));
    }
    let [weapons, cars, bikes] = options.strength;
    let drives = now.in_vehicle || braking;
    std::array::from_fn(|i| {
        let strength = if !drives || i == 1 && shoots { weapons } else if two_wheels { bikes } else if boat || flies { t::Intensity::Strong } else { cars };
        // A buzz has its own option (or is the title's).
        raw[i].map(|b| if b[0] == 0x26 { b } else { t::scale_encoded(b, strength) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
    const NOTCH: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    const AIM: Trigger = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);

    fn enhanced(now: Now) -> [Option<Bytes>; 2] {
        wanted(&now, Style::Enhanced, Options { throttle: 1, ..Options::default() })
    }

    /// The title's effects as logged in game by the probe.
    #[test]
    fn the_logged_game_gets_the_pull_requests_triggers() {
        let o = Options::default();
        let pedal = Some(t::encode(t::THROTTLE));
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        assert_eq!(enhanced(car), [Some(t::encode(t::brake(BRAKE, o.brake))), pedal]);
        assert_eq!(enhanced(Now { brake_at_end: true, ..car })[0], Some(t::encode(t::BRAKE_END)));
        let off = [Some(Trigger::Off); 2];
        assert_eq!(enhanced(Now { titles: off, ..car }), [pedal, pedal], "reversing");
        assert_eq!(enhanced(Now { titles: off, ..Now::default() }), [Some(FREE); 2]);
        assert_eq!(enhanced(Now { titles: [None; 2], ..Now::default() }), [None; 2]);
        let gun = |group| {
            enhanced(Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group, ..Now::default() })
        };
        let all = [t::group::PISTOL, t::group::RIFLE, t::group::SHOTGUN].map(gun);
        for (w, g) in all.iter().zip([t::group::PISTOL, t::group::RIFLE, t::group::SHOTGUN]) {
            assert_eq!(*w, [Some(t::encode(t::aim_of(g))), Some(t::encode(t::weapon_profile(g).unwrap().r2))]);
        }
        assert!(all[0] != all[1] && all[1][1] != all[2][1]);
    }

    #[test]
    fn by_default_the_gas_is_free() {
        let off = Some(Trigger::Off);
        for (titles, brakes) in [([Some(BRAKE), Some(NOTCH)], true), ([off, Some(NOTCH)], false), ([off, off], false)] {
            let now = Now { titles, in_vehicle: true, ..Now::default() };
            let [l2, r2] = wanted(&now, Style::Enhanced, Options::default());
            assert_eq!((l2 != Some(FREE), r2), (brakes, Some(FREE)));
        }
    }

    #[test]
    fn engines_start_their_own_way() {
        let car = Now { titles: [Some(t::STARTING); 2], in_vehicle: true, starting: Some(Start::Car([false; 2])), ..Now::default() };
        let clicks = [false, true].map(|second| enhanced(Now { starting: Some(Start::Car([!second, second])), ..car }));
        let [first, then] = t::START_CAR.map(|c| Some(t::encode(c)));
        assert_eq!(clicks, [[then, first], [first, then]], "either trigger starts it, each with its own clicks");
        // Past the first click the second is set; let go, the first is back.
        let pull = [0u8, 60, 110, 130, 110, 60, 20, 60].iter().scan(false, |s, &r2| { *s = t::second_click(*s, r2); Some(*s) });
        assert_eq!(pull.collect::<Vec<_>>(), [false, false, false, true, true, true, false, false]);
        let bike = Now { starting: Some(Start::Bike), kind: Kind::Motorcycle, ..car };
        assert_eq!(enhanced(bike), [Some(t::encode(t::START_BIKE)); 2]);
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..bike }), enhanced(bike), "standing, as it does");
        let off = Options { start_car: false, start_bike: false, ..Options::default() };
        for now in [car, bike] {
            // The title's own resistance stays: something may be asked of the player.
            assert_eq!(wanted(&now, Style::Enhanced, off), [Some(t::encode(t::STARTING)); 2]);
        }
        let ride = Now { titles: [Some(BRAKE), Some(NOTCH)], starting: None, ..bike };
        let grip = |n| wanted(&ride, Style::Enhanced, Options { bike_throttle: n, ..Options::default() })[1];
        assert_eq!(enhanced(ride)[1], grip(1));
        assert_eq!(grip(1), Some(t::encode(Trigger::Feedback { position: 1, strength: 1 })));
        assert!(grip(0) == Some(FREE) && grip(2) != grip(1));
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off); 2], ..ride })[1], grip(1), "always there, not only with the notch");
        assert!(enhanced(ride)[0] != Some(FREE));
        let pushed = Now { rolls: Rolls::Back, brake_at_end: true, ..ride };
        assert_eq!(enhanced(pushed), [Some(FREE), grip(1)], "no resistance backwards");
        assert!(enhanced(Now { kind: Kind::Other, ..pushed })[0] != Some(FREE), "a car's brake stays the title's matter");
        let coasting = Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Forward, ..ride };
        assert_eq!(enhanced(coasting)[0], Some(t::encode(t::brake(Trigger::Off, 2))), "the lever is there without the title's");
        for (now, lever) in [(ride, true), (coasting, true), (car, true), (pushed, false)] {
            let [l2, r2] = enhanced(Now { kind: Kind::Bicycle, ..now });
            assert_eq!((l2 != Some(FREE), r2), (lever, Some(t::encode(t::THROTTLE))), "a brake and pedals");
            let off = Options { pedals: false, ..Options::default() };
            assert_eq!(wanted(&Now { kind: Kind::Bicycle, ..now }, Style::Enhanced, off), [l2, Some(FREE)]);
        }
        let on_foot = Now { starting: None, in_vehicle: false, ..car };
        assert_eq!(enhanced(on_foot), [Some(t::encode(t::STARTING)); 2]);
    }

    #[test]
    fn the_minigame_is_the_titles_alone() {
        let play = Now { titles: [None, Some(t::HOTWIRE)], group: t::group::RIFLE, ..Now::default() };
        for now in [play, Now { in_vehicle: true, ..play }, Now { in_vehicle: true, slow: true, launch: true, starting: Some(Start::Car([true; 2])), ..play }] {
            let all = Options { throttle: 1, slow_throttle: true, ..Options::default() };
            assert_eq!(wanted(&now, Style::Enhanced, all), [None, Some(t::encode(t::HOTWIRE))]);
        }
    }

    #[test]
    fn a_hard_start_buzzes() {
        let go = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, launch: true, ..Now::default() };
        assert_eq!(enhanced(go), [Some(t::encode(t::THROTTLE)), Some(t::encode(t::LAUNCH))]);
        let light = Options { slow_throttle: true, ..Options::default() };
        let gentle = Now { launch: false, slow: true, ..go };
        assert_eq!(enhanced(Now { slow: true, ..go })[1], Some(t::encode(t::LAUNCH)));
        assert_eq!(wanted(&gentle, Style::Enhanced, light)[1], Some(t::encode(t::THROTTLE)));
        assert_eq!(wanted(&gentle, Style::Enhanced, Options::default())[1], Some(FREE), "off unless asked for");
        let off = Options { launch: 0, ..Options::default() };
        assert_eq!(wanted(&go, Style::Enhanced, off)[1], Some(FREE));
        assert!(enhanced(Now { starting: Some(Start::Car([false; 2])), ..go })[1] != Some(t::encode(t::LAUNCH)));
    }

    #[test]
    fn weapons_cars_and_motorcycles_have_their_own_strength() {
        use crate::trigger::Intensity::{Strong, Weak};
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SHOTGUN, ..Now::default() };
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let bike = Now { kind: Kind::Motorcycle, ..car };
        let boat_shot = Now { titles: gun.titles, ..Now { group: gun.group, ..car } };
        let get = |now: &Now, strength| wanted(now, Style::Enhanced, Options { strength, ..Options::default() });
        for (i, now, slot) in [(0, gun, 1), (1, car, 0), (2, bike, 0), (0, boat_shot, 1)] {
            for weak in 0..3 {
                let strength = std::array::from_fn(|n| if n == weak { Weak } else { Strong });
                assert_eq!(get(&now, strength)[slot] != get(&now, [Strong; 3])[slot], weak == i, "{i} {weak}");
            }
        }
        // The buzzes: each its own option, whatever the strength.
        let at_end = |kind, brake_buzz, bike_brake_buzz, strength| {
            let o = Options { brake_buzz, bike_brake_buzz, strength, ..Options::default() };
            wanted(&Now { kind, brake_at_end: true, ..car }, Style::Enhanced, o)[0].unwrap()
        };
        let levels = [0, 1, 2, 3].map(|n| at_end(Kind::Other, n, 0, [Strong; 3]));
        assert!(levels[0][0] == 0x21 && levels[1..].iter().all(|b| b[0] == 0x26));
        assert!(levels[1] != levels[2] && levels[2] != levels[3]);
        assert_eq!(levels, [0, 1, 2, 3].map(|n| at_end(Kind::Motorcycle, 0, n, [Strong; 3])));
        assert_eq!(levels[2], t::encode(t::BRAKE_END));
        assert_eq!(levels[3], at_end(Kind::Other, 3, 0, [Weak; 3]));
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        let r2 = [1, 2, 3].map(|launch| wanted(&go, Style::Enhanced, Options { launch, ..Options::default() })[1].unwrap());
        assert!(r2.iter().all(|b| b[0] == 0x26) && r2[0] != r2[1] && r2[1] != r2[2]);
        // The brakes apart.
        let none = Options { bike_brake: 0, ..Options::default() };
        assert_eq!([car, bike].map(|n| wanted(&n, Style::Enhanced, none)[0] == Some(FREE)), [false, true]);
        // The minigame is not touched by any strength.
        let play = Now { titles: [None, Some(t::HOTWIRE)], ..car };
        assert_eq!(get(&play, [Weak; 3]), [None, Some(t::encode(t::HOTWIRE))]);
    }

    /// The driver shoots with the bumpers.
    #[test]
    fn the_throttle_stays_while_shooting() {
        let o = Options::default();
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, in_vehicle: true, ..Now::default() };
        let ride = Now { titles: [Some(BRAKE), Some(NOTCH)], ..gun };
        let bike = |now: Now| wanted(&Now { kind: Kind::Motorcycle, ..now }, Style::Enhanced, o)[1];
        assert_eq!(bike(gun), bike(ride));
        let car = |now: Now| wanted(&Now { launch: true, ..now }, Style::Enhanced, o)[1];
        assert_eq!(car(gun), car(ride));
    }

    #[test]
    fn planes_have_two_levers() {
        let o = Options::default();
        let get = |now: &Now, o| wanted(now, Style::Enhanced, o);
        let lever = |strength| Some(t::encode(Trigger::Feedback { position: 1, strength }));
        // No effect from the title, as observed in the Dodo.
        let plane = Now { titles: [None; 2], in_vehicle: true, kind: Kind::Plane, brake_at_end: true, ..Now::default() };
        for titles in [[None; 2], [Some(Trigger::Off); 2], [Some(BRAKE), Some(NOTCH)]] {
            assert_eq!(get(&Now { titles, ..plane }, o), [lever(1); 2]);
        }
        assert_eq!(get(&Now { kind: Kind::Helicopter, ..plane }, o), [lever(2); 2]);
        assert_eq!(get(&Now { kind: Kind::Helicopter, ..plane }, Options { heli: [1, 3], levers: 0, ..o }), [lever(1), lever(3)]);
        assert_eq!(get(&plane, Options { levers: 0, ..o }), [Some(FREE); 2]);
        let takes_off = Now { launch: true, slow: true, ..plane };
        let [l2, r2] = get(&takes_off, o);
        assert!(l2 == lever(1) && r2 == Some(t::encode(t::BOAT_ENGINE)));
        assert_eq!(get(&takes_off, Options { plane_engine: 0, ..o }), [lever(1); 2]);
        let starts = Now { air_start: true, ..takes_off };
        assert_eq!(get(&starts, o), [lever(1), Some(t::encode(t::START_PLANE))]);
        assert_eq!(get(&Now { kind: Kind::Helicopter, switch: true, ..starts }, o), [lever(2), Some(t::encode(t::START_SWITCH))]);
        assert_eq!(get(&starts, Options { air_start: false, ..o }), get(&takes_off, o));
        let gun = Now { titles: [Some(Trigger::Off), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], ..plane };
        assert_ne!(get(&gun, o)[1], lever(1), "a weapon's own");
        assert_eq!(get(&Now { paused: true, titles: [Some(Trigger::Off); 2], ..plane }, o), [Some(FREE); 2]);
    }

    #[test]
    fn boats_have_a_lever_and_no_brake() {
        let boat = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, kind: Kind::Boat, brake_at_end: true, ..Now::default() };
        let get = |now: &Now, o| wanted(now, Style::Enhanced, o);
        let o = Options { throttle: 1, slow_throttle: true, ..Options::default() };
        let lever = Some(t::encode(Trigger::Feedback { position: 1, strength: 1 }));
        for titles in [boat.titles, [Some(Trigger::Off); 2], [None; 2]] {
            let [l2, r2] = get(&Now { titles, slow: true, ..boat }, o);
            assert!(l2.is_none_or(|b| b == FREE) && r2 == lever, "{titles:?}");
        }
        let off = Options { boat_throttle: 0, boat_engine: 0, boat_free: false, ..o };
        let [l2, r2] = get(&Now { launch: true, ..boat }, off);
        assert!(l2 != Some(FREE) && r2 == Some(FREE));
        let go = Now { launch: true, ..boat };
        assert_eq!(get(&go, Options { launch: 0, ..o })[1], Some(t::encode(t::BOAT_ENGINE)), "not the car's option");
        assert_eq!(get(&go, Options { boat_engine: 0, ..o })[1], lever);
        // Shooting from it, and its start.
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::PISTOL, ..boat };
        assert_eq!(get(&gun, o), [Some(t::encode(t::aim_of(gun.group))), Some(t::encode(t::weapon_profile(gun.group).unwrap().r2))]);
        assert_eq!(get(&Now { starting: Some(Start::Car([false; 2])), ..go }, o), [Some(t::encode(t::START_CAR[0])); 2]);
    }

    /// Observed in game: with a grenade in hand, its click was present while zooming the map.
    #[test]
    fn the_pause_menu_has_free_triggers() {
        let off = [Some(Trigger::Off); 2];
        let grenade = Now { titles: off, group: t::group::THROWN, hash: 0xC24E_18BF, ..Now::default() };
        let rides = Now { titles: off, in_vehicle: true, kind: Kind::Bicycle, ..Now::default() };
        for now in [grenade, rides] {
            assert_ne!(enhanced(now), [Some(FREE); 2]);
            assert_eq!(enhanced(Now { paused: true, ..now }), [Some(FREE); 2]);
        }
        let aims = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::RIFLE, ..Now::default() };
        assert_eq!(enhanced(Now { paused: true, ..aims }), enhanced(aims));
    }

    #[test]
    fn fishing_has_its_own_options() {
        use crate::fishing::{Fishing, STRIKE, Shake};
        let o = Options::default();
        let rod = Trigger::MultiFeedback([1; 10]);
        let get = |shake, o| {
            let fishing = Some(Fishing { hold: [rod, STRIKE], shake });
            wanted(&Now { titles: [Some(Trigger::Off), Some(STRIKE)], fishing, ..Now::default() }, Style::Enhanced, o)
        };
        let (hold, title) = ([rod, STRIKE].map(|e| Some(t::encode(e))), [Some(FREE), Some(t::encode(STRIKE))]);
        assert_eq!(get(None, o), hold);
        assert_eq!(get(None, Options { rod: false, ..o }), title);
        let bites = [0, 1, 2, 3].map(|bite| get(Some(Shake::Bite), Options { bite, ..o }));
        assert!(bites[0] == hold && bites[1] != bites[2] && bites[2] != hold);
        assert_ne!(get(Some(Shake::Nibble), o), bites[2]);
        let pull = get(Some(Shake::Pull), o);
        assert!(pull[0] != hold[0] && pull[0] != Some(FREE) && pull[1] == Some(FREE), "L2 only");
        assert_eq!(get(Some(Shake::Snip), Options { line_cut: false, ..o }), hold);
        assert_eq!(get(Some(Shake::Snip), o), [Some(t::encode(t::SNIP)); 2]);
    }

    #[test]
    fn the_gym_has_its_own_options() {
        use crate::gym::{Kind as K, LIFT, Lifting, growing};
        let title = Trigger::MultiFeedback(LIFT);
        let get = |kind, level, o| {
            let titles = [Some(if kind == K::Kettlebell { Trigger::Off } else { title }); 2];
            wanted(&Now { titles, gym: Some(Lifting { kind, level, height: 1, struggle: false, tremble: false, gives_way: 0 }), ..Now::default() }, Style::Enhanced, o)
        };
        let o = Options::default();
        let hard = Lifting { kind: K::Lift, level: 12, height: 0, struggle: false, tremble: false, gives_way: 0 };
        assert_eq!(get(K::Lift, 0, o), [Some(t::encode(title)); 2], "starts as the title's");
        assert_eq!(get(K::Lift, 12, o), [Some(t::encode(growing(hard))); 2]);
        assert_eq!(get(K::Lift, 12, Options { gym: 1, ..o }), [Some(t::encode(title)); 2]);
        assert_eq!(get(K::Lift, 12, Options { gym: 0, ..o }), [Some(FREE); 2]);
        assert_eq!(get(K::Kettlebell, 12, Options { gym: 0, ..o }), get(K::Lift, 12, o));
        assert_eq!(get(K::Kettlebell, 12, Options { kettlebell: false, ..o }), [Some(FREE); 2]);
        let fell = Now { titles: [Some(Trigger::Off); 2], hit: true, ..Now::default() };
        let jolt = [0, 1, 2, 3].map(|gym_hit| wanted(&fell, Style::Enhanced, Options { gym_hit, ..o }));
        assert_eq!(jolt[0], [Some(FREE); 2]);
        assert!(jolt[1..].iter().all(|b| b[0].unwrap()[0] == 0x26) && jolt[1] != jolt[2] && jolt[2] != jolt[3]);
        let pushing = Now { titles: [Some(title); 2], gym: Some(Lifting { struggle: true, ..hard }), ..Now::default() };
        let buzz = [0, 1, 2, 3].map(|gym_buzz| wanted(&pushing, Style::Enhanced, Options { gym_buzz, ..o })[0]);
        assert_eq!(buzz[0], Some(t::encode(growing(hard))));
        assert!(buzz[1..].iter().all(|b| b.unwrap()[0] == 0x26) && buzz[1] != buzz[2] && buzz[2] != buzz[3]);
        let hanging = Now { titles: [Some(title); 2], gym: Some(Lifting { tremble: true, ..hard }), ..Now::default() };
        let light = [0, 1, 2, 3].map(|gym_buzz| wanted(&hanging, Style::Enhanced, Options { gym_buzz, ..o })[0]);
        assert!(light[0] == buzz[0] && (1..4).all(|i| light[i] != buzz[i] && light[i] != light[i - 1]));
        let spent = |gives_way, gym_buzz| {
            let set = Lifting { tremble: true, gives_way, ..hard };
            wanted(&Now { titles: [Some(title); 2], gym: Some(set), ..Now::default() }, Style::Enhanced, Options { gym_buzz, ..o })[0]
        };
        assert_eq!([spent(0, 2), spent(1, 2), spent(2, 0)], [light[2], buzz[2], buzz[0]]);
        assert!(![light[2], buzz[2], jolt[2][0]].contains(&spent(2, 2)), "a jerk is not a drop");
        let weak = t::Intensity::Weak;
        assert_ne!(get(K::Lift, 12, Options { gym_strength: weak, ..o }), get(K::Lift, 12, o));
        assert_eq!(get(K::Lift, 12, Options { strength: [weak; 3], ..o }), get(K::Lift, 12, o), "not the weapons'");
    }

    #[test]
    fn an_empty_gun_clicks() {
        let empty = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::SHOTGUN, cannot_fire: true, ..Now::default() };
        let click = Some(t::encode(t::EMPTY));
        let with = |empty_click| wanted(&empty, Style::Enhanced, Options { empty_click, ..Options::default() })[1];
        assert_eq!([with(0), with(1), with(2)], [Some(FREE), Some(t::encode(t::EMPTY_WEAK)), click]);
        assert_ne!(with(1), click);
        assert_eq!(enhanced(empty), [Some(t::encode(t::aim_of(empty.group))), click]);
        assert!(enhanced(Now { cannot_fire: false, ..empty })[1] == Some(FREE));
        assert!(enhanced(Now { group: t::group::MELEE, ..empty })[1] == Some(FREE), "no gun");
        assert!(enhanced(Now { in_vehicle: true, ..empty })[1] != click);
        assert_eq!(enhanced(Now { wheel: true, ..empty }), [Some(FREE); 2]);
        let loaded = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], ..empty };
        assert!(enhanced(loaded)[1] != click);
    }

    #[test]
    fn grenades_the_wheel_and_the_styles() {
        let pin = Now { titles: [Some(Trigger::Off); 2], group: t::group::THROWN, hash: t::GRENADES[0], ..Now::default() };
        assert_eq!(enhanced(pin)[1].unwrap()[0], 0x25);
        assert_eq!(enhanced(Now { wheel: true, ..pin }), [Some(FREE); 2]);
        let drive = Now { wheel: true, in_vehicle: true, ..pin };
        assert_eq!(enhanced(drive)[1], Some(t::encode(t::THROTTLE)), "L1 in a car changes nothing");
        assert_eq!(wanted(&drive, Style::Game, Options::default()), [None; 2]);
        assert_eq!(wanted(&drive, Style::Off, Options::default()), [Some(FREE); 2]);
        let none = Options { throttle: 0, throw_click: false, ..Options::default() };
        assert_eq!(wanted(&drive, Style::Enhanced, none), [Some(FREE); 2]);
    }
}
