//! Determines the current effects of L2 and R2 from the title's own effects, the weapon in hand, the vehicle and the
//! options of the menu. Based on the Enhanced style of pull request #2443 of one of the layers (`enhance` in its
//! `playstation.rs`).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::ride::{Kind, Rolls};
use crate::trigger::{self as t, Options, Style, Trigger};

/// Whether a trigger at `pull` (percent) is past the notch in `zone`; with the notch at 90%, almost at the end of the travel.
pub(crate) fn past(pull: u32, zone: u8) -> bool {
    pull >= (u32::from(zone) * 10 + 13).min(97)
}

/// Whether the guns have the resistance of the weak strength at present, because adrenaline is in effect.
static EASED: AtomicBool = AtomicBool::new(false);

/// Called for every report. `works`: whether adrenaline is in effect and the option for it is on. A change applies only
/// while both triggers are released, so that a pull never becomes lighter or heavier on its way.
pub(crate) fn eases(works: bool, pulls: [u8; 2]) {
    const LET_GO: u8 = 10;
    if pulls.iter().all(|&pull| pull < LET_GO) && EASED.swap(works, Relaxed) != works && crate::haptics::measure::ON {
        tracing::info!("guns: {}", if works { "as light as with the weak strength, adrenaline is in effect" } else { "the configured strength again" });
    }
}

pub(crate) fn eased() -> bool {
    EASED.load(Relaxed)
}

/// An encoded trigger effect, as [`t::encode`] returns it.
pub(crate) type Bytes = [u8; 11];
/// No effect: the trigger is free.
pub(crate) const FREE: Bytes = [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// What is being started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Car,
    Bike,
}

/// The state from which the effects of L2 and R2 are determined.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Now {
    /// The pause menu is open: L2 and R2 zoom its map.
    pub paused: bool,
    /// A weight has just fallen on the player.
    pub hit: bool,
    /// The engine of the vehicle has drowned: nothing is left on L2 and R2 (sinks.rs).
    pub sunk: bool,
    /// The player is holding the fishing rod.
    pub fishing: Option<crate::fishing::Fishing>,
    /// The player is doing a set in the gym.
    pub gym: Option<crate::gym::Lifting>,
    /// The last effects that the title requested for L2 and R2.
    pub titles: [Option<Trigger>; 2],
    /// The weapon in hand; the group is 0 for a tool, whatever group the title lists it in.
    pub group: u32,
    pub hash: u32,
    pub in_vehicle: bool,
    /// The title's vehicle part has run within the last second and has found no vehicle. In a menu or a loading screen it
    /// does not run, and the last effects of a vehicle can still be present.
    pub on_foot: bool,
    pub kind: Kind,
    pub rolls: Rolls,
    /// The vehicle is pulling away; and it does so at full throttle (a helicopter: it takes off).
    pub slow: bool,
    pub launch: bool,
    /// A wheel of the car or motorcycle is about to lock (see abs.rs); the half of each pulse with the higher
    /// resistance; and whether snow lies there.
    pub abs: bool,
    pub abs_up: bool,
    pub snow: bool,
    /// The layer has a speed limiter for this type of vehicle, and adds its notch to the title's effects on R2 (title.rs); and it receives R2 through
    /// this mod (limiter.rs).
    pub notched: bool,
    pub shifts: bool,
    /// L1 is held, which keeps the weapon wheel open.
    pub wheel: bool,
    /// No ammunition left: the title has removed the pull on R2 while L2 aims, and no rounds are carried or being
    /// loaded.
    pub empty: bool,
    pub starting: Option<Start>,
    /// A plane or a helicopter has to be started with R2.
    pub air_start: bool,
    /// With a switch, not with a lever.
    pub switch: bool,
    /// A heavy vehicle: a truck, a bus, a tank and the like.
    pub heavy: bool,
    /// The wheels spin in place.
    pub burnout: bool,
    /// The wheels spin on the move; and they have just regained their grip.
    pub spins: bool,
    pub caught: bool,
    /// The handbrake has just been pulled.
    pub ratchet: bool,
    /// The vehicle has been off the ground for a while; it has just landed; and how hard, 0 to 2.
    pub airborne: bool,
    pub landed: bool,
    pub hard: u8,
    /// How far L2 and R2 are pressed (0 to 255).
    pub pulls: [u8; 2],
    /// The player loosens the pipe with the wrench (stage.rs).
    pub sink: bool,
    /// A damaged engine misfires now; the engine is at its limit at full throttle.
    pub cough: bool,
    pub limit: bool,
    /// The vehicle is being refuelled: the nozzle of the pump is in the player's hand.
    pub nozzle: Option<t::Nozzle>,
    /// The vehicle is stationary and the title has disabled its controls (a menu, a scene).
    pub held_up: bool,
    /// L2 looks at a note or a sign instead of aiming (inspect.rs).
    pub looks: bool,
    /// A gear change in progress: its phase, and whether it is an upshift.
    pub shift: Option<(crate::ride::Phase, bool)>,
    /// A fast car pulls away hard in reverse, with L2.
    pub launch_back: bool,
    /// The beats of the engine on the throttle (see revs.rs); 0: the engine speed is below their range. And whether the
    /// throttle is L2 (in reverse).
    pub rev_limit: u8,
    pub rev_back: bool,
    /// The engine speed can be read from the title: the rev limiter, if enabled, replaces the vibration for pulling
    /// away hard.
    pub revs: bool,
    /// An automatic weapon for which the title sends no vibration fires now (the K17, or any other one with a fire mode
    /// mod).
    pub fires: bool,
    /// The sticky bomb's button is held down.
    pub armed: bool,
    /// Rounds per second of the weapon in hand while R2 is held, if known.
    pub rate: Option<u8>,
    /// The weapon has stopped although R2 is held: another mod makes it fire in bursts, or once per pull.
    pub still: bool,
    /// Rate of fire of the gun in hand in slow motion, in percent of its normal rate (0: unknown, treated as 100).
    pub pace: u8,
    /// The position in R2's travel at which the gun fires (see shot.rs); and whether the push of its last round is
    /// active now.
    pub shot: t::Shot,
    pub kick: bool,
    /// The weapon-specific effects of the gun in hand (see magic.rs).
    pub tale: crate::magic::Tale,
    /// The effects of the barrel on L2 while the player aims (barrel.rs).
    pub barrel: crate::barrel::Hand,
    /// The current pulses on L2 and R2 from a crash, an explosion or the handling of a gun (see jolts.rs).
    pub knocks: [Option<t::Knock>; 2],
    /// The current effects of an aircraft or a boat on L2 and R2, applied to its levers (see craft.rs).
    pub craft: [Option<crate::craft::Over>; 2],
    /// The player is reloading; with the speargun, its band is being pulled back.
    pub loading: bool,
    /// In the kayak (paddled by hand), in the airboat (one long lever).
    pub kayak: bool,
    pub airboat: bool,
    /// In an inflatable, paddled by hand.
    pub inflatable: bool,
    /// What the strokes, the waves and a contact add to the resistance of R2 there (float.rs), in half steps.
    pub air: i8,
    /// A jet ski, handled like a motorcycle: in reverse (or at a standstill) L2 is its throttle.
    pub jetski: bool,
    /// An electric scooter: listed among the bicycles, but with a motor.
    pub scooter: bool,
    /// Speed step of a bicycle: 0 when setting off, up to 3 when it is rolling.
    pub rolling: u8,
    /// The player hangs from a parachute, with its lines on L2 and R2; and the canopy has just caught the air.
    pub chute: bool,
    pub opens: bool,
    /// R2 is used for holding hands (see hands.rs): side by side, player's hands empty; a heartbeat occurs now.
    pub hands: bool,
    pub beat: bool,
    /// State for the pedal effects of a car or a motorcycle (see pedals.rs).
    pub drive: crate::pedals::Now,
    /// How far the resistance of the pedals and a long vibration have faded (rest.rs).
    pub rest: crate::rest::Rest,
    /// What the heat of the brakes changes on L2 (heat.rs).
    pub hot: crate::heat::Hot,
}

/// What the title's effect on L2 (`slot` 0) or R2 (1) is for, if this mod has effects of its own for that. `None`: the
/// trigger has no effect, or that of a scene for which this mod has none, such as a minigame with a tool.
fn purpose(now: &Now, slot: usize) -> Option<&'static str> {
    let effect = now.titles[slot].filter(|&e| e != Trigger::Off)?;
    let (left, gun, pedals) = (slot == 0, t::weapon_profile(now.group).is_some(), !now.on_foot);
    let lifts = matches!(effect, Trigger::MultiFeedback(crate::gym::LIFT | crate::gym::PRESS)) && now.titles[0] == now.titles[1];
    Some(match effect {
        _ if now.chute => "the lines of a parachute",
        _ if now.fishing.is_some() => "fishing",
        _ if lifts && (now.gym.is_some() || now.hit) => "an exercise",
        t::STARTING if pedals => "the start of an engine",
        _ if left && pedals && t::is_vehicle_brake(effect) => "a brake",
        _ if !left && pedals && t::is_throttle_notch(effect) => "a throttle",
        _ if gun && left => "aiming",
        _ if gun => "a weapon",
        t::TITLE_AIM if left && now.group != 0 => "aiming",
        // Without a gun in hand: that of a vehicle, or a thrown weapon that is aimed.
        Trigger::Weapon { .. } | Trigger::Vibration { .. } if !left && (now.in_vehicle || now.group == t::group::THROWN && now.titles[0] == Some(t::TITLE_AIM)) => "a weapon",
        _ => return None,
    })
}

/// The effects of a scene for which this mod has none in their place ([`purpose`]). They are passed on exactly as the
/// title requests them: no strength is applied, nothing is added, the trigger motors keep their full power (out.rs),
/// and they are sent at once. On foot such a scene has both triggers: the one without an effect is free. In a vehicle
/// the title has further effects for its pedals, over which this mod's events are played as usual; there it is a scene
/// only if the title has disabled the vehicle's controls. `None`: the trigger has the effects of [`made_for`].
pub(crate) fn passed(now: &Now) -> [Option<Trigger>; 2] {
    let own = [0, 1].map(|slot| now.titles[slot].filter(|&e| e != Trigger::Off && purpose(now, slot).is_none()));
    if own == [None; 2] || now.in_vehicle {
        return if now.held_up { own } else { [None; 2] };
    }
    std::array::from_fn(|slot| own[slot].or(now.titles[slot].is_none_or(|e| e == Trigger::Off).then_some(Trigger::Off)))
}

/// Diagnostic builds: a line for each effect of the title the first time that it is present, with what it is for and
/// with what the controller receives in its place. `muted`: the layer has released the triggers.
pub(crate) fn note(now: &Now, want: [Option<Bytes>; 2], muted: bool) {
    type Told = (usize, Trigger, u32, [bool; 3]);
    static TOLD: std::sync::Mutex<(Option<([Option<Trigger>; 2], bool)>, Vec<Told>)> = std::sync::Mutex::new((None, Vec::new()));
    /// Number of lines, and of those that differ only in the values of the effect.
    const LINES: usize = 200;
    const ALIKE: usize = 12;
    if !crate::haptics::measure::ON {
        return;
    }
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.0.replace((now.titles, muted)) == Some((now.titles, muted)) {
        return;
    }
    let own = passed(now);
    for slot in 0..2 {
        let Some(effect) = now.titles[slot].filter(|&e| e != Trigger::Off) else { continue };
        let is = (slot, effect, now.group, [now.in_vehicle, own[slot].is_some(), muted]);
        let alike = |t: &&Told| (t.0, std::mem::discriminant(&t.1), t.2, t.3) == (slot, std::mem::discriminant(&effect), now.group, is.3);
        if told.1.contains(&is) || told.1.len() >= LINES || told.1.iter().filter(alike).count() >= ALIKE {
            continue;
        }
        told.1.push(is);
        let what = purpose(now, slot).unwrap_or("of no known purpose");
        let does = match want[slot] {
            _ if muted => "not sent, the layer has released both triggers".into(),
            None => "left to the layer".into(),
            Some(b) if b == t::encode(effect) => if own[slot].is_some() { "passed on" } else { "kept" }.into(),
            Some(b) => format!("replaced by {:02X} {:?}{}", b[0], t::strengths(&b), if t::shakes(&b) { format!(" at {} Hz", b[9]) } else { String::new() }),
        };
        tracing::info!("title: {} {effect:?}: {what}, {does}; {:08X} ({}) in the hand, {}", ["L2", "R2"][slot], now.hash, crate::title::group_name(now.group), if now.in_vehicle { "in a vehicle" } else { "on foot" });
    }
}

/// The effects of L2 and R2; `None` leaves that trigger to the layer. They are those of the title where it has some for a
/// scene of its own ([`passed`]), otherwise those of [`made_for`], except in a type of vehicle that is configured to be
/// left to the layer or to have free triggers ([`Options::vehicles`]). A gun fired from the vehicle keeps its effects
/// there, and so does everything that is not a pedal: fishing from a boat, the pause menu, the minigame that starts a
/// car.
pub(crate) fn wanted(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    if now.looks && now.on_foot && style == Style::Enhanced {
        return [Some(FREE); 2];
    }
    let (is, own) = (without_scenes(now, style, options), if style == Style::Enhanced { passed(now) } else { [None; 2] });
    std::array::from_fn(|slot| own[slot].map(|e| t::encode(if now.sink && slot == 1 { crate::stage::nut(e) } else { e })).or(is[slot]))
}

/// The resistance of L2 (`slot` 0) or R2 (1) in a car, or on a motorcycle (`bike`), as configured: in half steps for each tenth
/// of the travel. That of the vehicle the player is in, otherwise that of an ordinary one, without the effects of a moment.
pub(crate) fn pedal(now: &Now, bike: bool, slot: usize, style: Style, options: Options) -> [u8; 10] {
    /// The title's effects in an ordinary car.
    const TITLES: [Trigger; 2] = [Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]), Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0])];
    let kind = if bike { Kind::Motorcycle } else { Kind::Other };
    let here = now.in_vehicle && now.kind == kind;
    let own = [t::is_vehicle_brake, t::is_throttle_notch];
    let titles = std::array::from_fn(|slot| now.titles[slot].filter(|&e| here && own[slot](e)).or(Some(TITLES[slot])));
    let calm = Now { titles, in_vehicle: true, kind, rolls: Rolls::Forward, ..Now::default() };
    let calm = if here {
        Now { heavy: now.heavy, hot: now.hot, drive: crate::pedals::Now { sort: now.drive.sort, ..Default::default() }, ..calm }
    } else {
        calm
    };
    let effect = wanted(&calm, style, options)[slot].or(calm.titles[slot].map(t::encode)).unwrap_or(FREE);
    t::halves(&effect).unwrap_or_else(|| t::strengths(&effect).map(|strength| 2 * strength))
}

/// Whether the resistance of L2 and R2 may fade while it is held, and whether a vibration of the engine or the wheels is
/// enabled and present ([`crate::rest::step`]). `None`: not a car or a motorcycle, or the option is off. `speed`: m/s.
pub(crate) fn rests(now: &Now, o: &Options, speed: Option<f32>) -> Option<([bool; 2], bool)> {
    let bike = now.kind == Kind::Motorcycle;
    if !o.drive.rest || !now.in_vehicle || now.jetski || now.starting.is_some() || !matches!(now.kind, Kind::Other | Kind::Motorcycle) {
        return None;
    }
    // The brake only at a standstill. In reverse L2 is the throttle of a car.
    let stands = speed.is_some_and(|v| v < 0.5);
    let reverses = !bike && !now.drive.dead && !now.titles[0].is_some_and(t::is_vehicle_brake);
    let [launch, rev] = if bike { [o.bike_launch, o.bike_rev_limit] } else { [o.launch, o.rev_limit] };
    let buzzes = now.limit || (now.burnout || now.spins) && o.burnout > 0
        || !(now.revs && rev > 0) && (now.launch && launch > 0 && (bike || !now.heavy) || now.launch_back && o.back_launch > 0 && !now.heavy);
    Some(([stands || reverses, true], buzzes))
}

/// The effects of L2 and R2 without regard to [`passed`].
fn without_scenes(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    let is = made_for(now, style, options);
    let whose = options.vehicles[match now.kind {
        _ if now.kayak || now.inflatable => 2,
        Kind::Other => 0,
        Kind::Motorcycle | Kind::Bicycle => 1,
        Kind::Boat => 2,
        Kind::Plane | Kind::Helicopter => 3,
    }];
    let drives = now.in_vehicle || now.titles[0].is_some_and(t::is_vehicle_brake);
    // The engine has drowned: both triggers are free, except that of a gun.
    let sunk = now.sunk && now.in_vehicle && style == Style::Enhanced && whose >= 2 && !now.paused;
    if !sunk && (style != Style::Enhanced || whose >= 2 || !drives || now.paused || now.fishing.is_some() || now.titles[1] == Some(t::HOTWIRE)) {
        return is;
    }
    let starts = now.starting.is_some() || now.titles.contains(&Some(t::STARTING));
    let aims = t::weapon_profile(now.group).is_some() && now.titles[0].is_some_and(|e| matches!(e, Trigger::MultiFeedback(_)) && !t::is_vehicle_brake(e));
    let shoots = matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    let rest = (sunk || whose == 0).then_some(FREE);
    [if aims && !starts { is[0] } else { rest }, if shoots && !starts { is[1] } else { rest }]
}

/// The effects of L2 and R2 without regard to [`Options::vehicles`]; `None` leaves that trigger to the layer.
fn made_for(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    match style {
        Style::Game => return [None; 2],
        Style::Off => return [Some(FREE); 2],
        Style::Enhanced => {}
    }
    // Craft paddled by hand: each has its own option; off keeps the title's own effects (the layer may send none). A
    // resistance on both triggers; or, in the inflatables, R2 pulses while it is held, as the water is pushed. Not with
    // a gun that is aimed or firing, nor in the pause menu (the triggers are free there).
    let aims = t::weapon_profile(now.group).is_some() && now.titles[0].is_some_and(|e| matches!(e, Trigger::MultiFeedback(_)) && !t::is_vehicle_brake(e));
    let paddled = now.in_vehicle && !now.paused && !aims && !matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    if paddled && (now.kayak || now.inflatable) {
        let own = now.titles.map(|title| title.map(t::encode));
        // The air in an inflatable is added to the resistance on R2. A vibration has none, and stays as it is.
        if now.inflatable && options.rubber > 0 && options.inflatable <= 4 {
            let base = t::paddle(options.inflatable);
            return [if options.inflatable == 0 { own[0] } else { Some(t::encode(base)) }, Some(crate::float::rubber(base, options.rubber, now.air))];
        }
        let levers = match if now.kayak { options.kayak } else { options.inflatable } {
            0 => own,
            level @ 1..=4 => [Some(t::encode(t::paddle(level))); 2],
            level if now.pulls[1] > 20 => [own[0], Some(t::encode(t::buzz(t::PADDLE, level - 3)))],
            _ => [own[0], Some(FREE)],
        };
        // The strokes (paddle.rs), over that resistance.
        return std::array::from_fn(|i| now.craft[i].map(|over| over.on(levers[i].unwrap_or(FREE))).or(levers[i]));
    }
    // In the pause menu the title has switched off both triggers. If it still has an effect, the game has only stalled
    // for a moment, and nothing is changed.
    if now.paused && now.titles.iter().all(|t| t.is_none_or(|t| t == Trigger::Off)) {
        return now.titles.map(|title| title.map(t::encode));
    }
    // Stationary with the controls disabled (the services menu of a petrol station): both triggers are free. Not during
    // a start, which uses R2.
    if now.held_up && now.starting.is_none() && !now.air_start {
        return [Some(FREE); 2];
    }
    if now.hit && options.gym_hit > 0 && !now.in_vehicle {
        return [Some(t::encode(t::buzz(t::HIT, options.gym_hit))); 2];
    }
    if let Some(fishing) = now.fishing && !now.wheel {
        use crate::fishing::Shake;
        let hold = if options.rod { fishing.hold.map(|effect| Some(t::encode(effect))) } else { now.titles.map(|title| title.map(t::encode)) };
        // Only on R2, where the finger waits for the strike.
        let r2 = match fishing.shake {
            // At the light level a nibble is the same as at the normal one: that is already the lightest perceptible
            // one, and it must not be mistaken for a bite.
            Some(Shake::Nibble) if options.bite > 0 => t::buzz(t::NIBBLE, options.bite.max(2)),
            Some(Shake::Bite) if options.bite > 0 => t::buzz(t::BITE, options.bite),
            Some(Shake::Snip) if options.line_cut => t::SNIP,
            _ => return hold,
        };
        return [hold[0], Some(t::encode(r2))];
    }
    // Under a parachute L2 and R2 act as its lines and nothing else: with the lines off both triggers are free,
    // whatever other effect would apply. L1 does not open the weapon wheel there.
    if now.chute && !now.in_vehicle {
        if now.opens && options.chute_jolt > 0 {
            return [Some(t::encode(t::canopy(options.chute_jolt))); 2];
        }
        return [Some(t::line(options.chute).map_or(FREE, t::encode)); 2];
    }
    // At the pump R2 is the lever of the nozzle.
    if let Some(nozzle) = now.nozzle.filter(|_| !now.in_vehicle && options.refuel > 0) {
        return [now.titles[0].map(t::encode), Some(t::encode(t::nozzle(nozzle, options.refuel)))];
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
        if options.gym_strength == t::Intensity::Off {
            return [Some(FREE); 2];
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
    // Holding hands: a soft resistance on R2, with a heartbeat if selected. Applied after the pump and
    // the gym, where the other character may also stand next to the player, and not over an effect of
    // the title's own.
    let free = !now.in_vehicle && !now.paused && now.nozzle.is_none() && now.titles[1].is_none_or(|t| t == Trigger::Off);
    if now.hands && free && (options.hands > 0 || options.hands_beat > 0) {
        let r2 = if now.beat && options.hands_beat > 0 { Some(t::buzz(t::HEART, options.hands_beat)) } else { t::hand(options.hands) };
        return [now.titles[0].map(t::encode), Some(r2.map_or(FREE, t::encode))];
    }
    let two_wheels = matches!(now.kind, Kind::Motorcycle | Kind::Bicycle);
    let boat = now.in_vehicle && now.kind == Kind::Boat;
    let options = if two_wheels {
        Options {
            brake: t::bike_brake(options.bike_brake),
            brake_from: options.bike_brake_from,
            gear_shift: options.bike_gear_shift,
            gear_brake: options.bike_gear_brake,
            ..options
        }
    } else {
        options
    };
    // A boat has no brake (L2 is its throttle in reverse), and it has throttle options of its own.
    let options = if boat { Options { throttle: 0, slow_throttle: false, launch: options.boat_engine, ..options } } else { options };
    let options = if boat { Options { brake: 0, reverse: false, ..options } } else { options };
    // The brake of a truck or a bus is firmer, if enabled, within the controller's maximum.
    let options = if now.heavy && now.kind == Kind::Other { Options { brake: t::heavy_brake(options.brake, options.heavy_brake), ..options } } else { options };
    // Hot brakes: a longer free travel, and a lighter resistance.
    let options = Options { brake_from: options.brake_from + now.hot.longer, ..options };
    // The throttle resistance is configured for pulling away only: light during that time, on R2, and on L2 where that
    // is the throttle in reverse.
    let pulls_away = now.slow && options.slow_throttle && now.kind == Kind::Other && now.starting.is_none();
    let options = if pulls_away { Options { throttle: 1, ..options } } else { options };
    // The effects of L2 and R2 that are already generated for the configured strength and must not be scaled again.
    let mut fit = [None; 2];
    // L2 and R2 as pedals with a notch of the speed limiter, before the effects of a moment; and the zones of the notches.
    let mut notched: [Option<(Bytes, u8)>; 2] = [None; 2];
    // The engine pulses on the throttle (revs.rs).
    let mut pulses = false;
    // R2 for the title's effect of a weapon; while the weapon keeps firing, the vibration has its rate of fire.
    let gun = t::r2_group(now.group, now.hash);
    let pushes = t::pushes(options, gun, now.rate);
    let r2 = |effect: Trigger| {
        // The gun has stopped, but the title still requests the vibration: the pull is used, as with the vibration off.
        // The same between the pushes of the rounds.
        let bursts = if now.still || pushes && options.bursts == t::KICKS { 0 } else { options.bursts };
        let pull = matches!(effect, Trigger::Weapon { .. }) || bursts == 0 && matches!(effect, Trigger::Vibration { .. });
        if options.weapons == t::AT_THE_SHOT && pull && let Some(wall) = t::at_the_shot(gun, now.shot) {
            return t::encode(wall);
        }
        let own = t::enhance_on(effect, false, gun, Options { bursts, ..options });
        // A pull of this mod must not break after the shot; the title's own pull is not changed.
        let ours = matches!(options.weapons, 1 | 2) && t::weapon_profile(gun).is_some();
        let mut b = t::encode(if ours { t::fits(own, now.shot) } else { own });
        if let (Trigger::Vibration { .. }, 0x26, Some(rate)) = (effect, b[0], now.rate) {
            b[9] = rate;
        }
        b
    };
    // In a vehicle a resistance on L2 without a weapon in hand is not that of aiming.
    let l2 = |effect: Trigger| t::encode(if purpose(now, 0).is_some() { t::enhance_on(effect, true, now.group, options) } else { effect });
    let mut raw: [Option<Bytes>; 2] = [now.titles[0].map(l2), now.titles[1].map(r2)];
    // The brake of a car, and the brake lever of a two-wheeler: its levels remain distinct at every strength.
    let brake = |title| t::softer(t::brake_at(title, options.brake, options.brake_from, options.strength[1]), now.hot.lighter);
    let lever = |title| t::softer(t::bike_brake_at(title, options.brake, options.brake_from, options.strength[2]), now.hot.lighter);
    // This is not aiming but the title's effect during a start, which the rules of `enhance_on` would treat as aiming.
    if now.titles[0] == Some(t::STARTING) {
        raw[0] = Some(t::encode(t::STARTING));
    }
    // Whether R2 has the effect of a weapon. A driver fires with the bumpers: R2 remains the throttle.
    let shoots = now.starting.is_none() && matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    let idle = |slot: &Option<Bytes>| slot.is_none_or(|b| b[0] == FREE[0]);
    let braking = now.titles[0].is_some_and(t::is_vehicle_brake);
    let bike = now.kind == Kind::Motorcycle;
    let flies = now.in_vehicle && matches!(now.kind, Kind::Plane | Kind::Helicopter);
    if flies && now.starting.is_none() {
        // L2 pulls the throttle back, R2 pushes it forward. The title has no effect for them; the effect of a weapon is
        // kept.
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
            raw[1] = Some(t::encode(if now.kind == Kind::Plane { t::take_off(options.plane_engine) } else { t::rotor(options.plane_engine) }));
        }
    } else if now.in_vehicle && now.kind == Kind::Bicycle {
        // The pedals have a light resistance. The brake is a light lever, but not while the bicycle stands or is pushed
        // backwards. Both are lighter still on a scooter, which has no pedals.
        let brake = match options.bike_brake {
            _ if now.scooter => t::encode(t::SCOOTER_BRAKE),
            t::FEATHER => t::brake_at(Trigger::Off, options.brake, 0, options.strength[2]),
            _ => t::encode(t::brake(Trigger::Off, 1, 0)),
        };
        let pedals = match options.pedals {
            0 => Trigger::Off,
            _ if now.scooter => t::FROM_HALF,
            1 => t::THROTTLE,
            _ => t::pedals(now.rolling, options.strength[2]),
        };
        let lever = options.brake > 0 && now.rolls != Rolls::Back;
        raw = [Some(if lever { brake } else { FREE }), Some(t::encode(pedals))];
        fit[1] = raw[1];
    } else if braking || now.in_vehicle {
        // R2 is a pedal even if the title sends no effect for it, and so is L2 in reverse. With the title's own effect
        // selected, that one is used where the title sends it.
        let own = now.titles[1].filter(|&e| t::is_throttle_notch(e));
        let gas = if options.throttle == t::GAMES { own } else { t::throttle(options) };
        let grip = if options.bike_throttle == t::GAMES { own } else { t::bike_throttle(options) };
        // The notches of the speed limiter on L2 and R2: strength and zone.
        let notches = crate::limiter::notches(now, &options);
        // The title's effect of a wheel at an obstacle takes the place of the pedal. On a pedal with a notch it is one of the effects of a moment.
        let bumps: [Option<Bytes>; 2] = std::array::from_fn(|slot| {
            notches[slot].and(raw[slot]).filter(|_| matches!(now.titles[slot], Some(Trigger::Feedback { .. })))
        });
        for slot in [0, 1] {
            if bumps[slot].is_some() {
                raw[slot] = None;
            }
        }
        // On a motorcycle the throttle grip replaces the title's notch.
        if bike && now.titles[1] != Some(t::STARTING) {
            // The notch replaces that of the title, if the latter is selected as the pedal.
            let grip = grip.filter(|_| notches[1].is_none() || options.bike_throttle != t::GAMES).map_or(FREE, t::encode);
            raw[1] = Some(notches[1].map_or(grip, |(level, zone)| t::notched(grip, level, zone)));
            fit[1] = raw[1];
        } else if boat {
            // One lever, pushed for ahead and pulled for astern: the same effect on both triggers.
            let lever = if now.airboat { t::long_lever(options.boat_throttle) } else { t::boat_lever(options.boat_throttle) };
            let lever = lever.map_or(FREE, t::encode);
            if idle(&raw[1]) {
                raw[1] = Some(lever);
            }
            if idle(&raw[0]) {
                raw[0] = Some(lever);
            }
        } else if idle(&raw[1]) && let Some(pedal) = gas {
            raw[1] = Some(t::encode(pedal));
        }
        // The notch on a car's R2, where R2 is a pedal. It replaces that of the title as well.
        let pedal = gas.map(t::encode);
        let under = pedal.filter(|_| options.throttle != t::GAMES).unwrap_or(FREE);
        if !bike && (idle(&raw[1]) || raw[1] == pedal) && let Some((level, zone)) = notches[1] {
            raw[1] = Some(t::notched(under, level, zone));
            fit[1] = raw[1];
        }
        if !braking && !bike && options.reverse && idle(&raw[0]) && let Some(pedal) = gas {
            raw[0] = Some(t::encode(pedal));
        }
        // L2 while a car reverses: a notch as well, if enabled.
        if (idle(&raw[0]) || raw[0] == pedal) && let Some((level, zone)) = notches[0] {
            raw[0] = Some(t::notched(under, level, zone));
            fit[0] = raw[0];
        }
        // The throttle in reverse fades like that on R2: not with a notch.
        if !braking && !bike && !boat && options.reverse && now.rest.pedals[0] > 0 && now.starting.is_none() && idle(&now.titles[0].map(t::encode))
            && notches[0].is_none() && let Some(back) = raw[0]
        {
            let back = if fit[0] == raw[0] { back } else { t::scale_encoded(back, options.strength[1]) };
            raw[0] = Some(t::faded(back, now.rest.pedals[0], crate::rest::STEPS));
            fit[0] = raw[0];
        }
        // The brake of a car, generated for the configured strength.
        if braking && !bike && !boat {
            raw[0] = Some(brake(now.titles[0].unwrap_or(Trigger::Off)));
            fit[0] = raw[0];
        }
        // The brake lever of a motorcycle is present while it moves forward. While it stands or is pushed backwards
        // there is none, although the title keeps its brake effect.
        let mut brakes = braking && !bike && !boat;
        if bike && (braking || now.rolls == Rolls::Forward && now.starting.is_none() && idle(&raw[0])) {
            brakes = true;
            raw[0] = Some(lever(now.titles[0].filter(|_| braking).unwrap_or(Trigger::Off)));
            fit[0] = raw[0];
        }
        if bike && (now.rolls == Rolls::Back || now.jetski && now.rolls == Rolls::Unknown) && now.titles[0] != Some(t::STARTING) {
            // A jet ski reverses under power with L2: the same spring as that of its throttle.
            raw[0] = Some(if now.jetski { grip.map_or(FREE, t::encode) } else { FREE });
            fit[0] = raw[0];
            brakes = false;
        }
        // The pedal effects of pedals.rs determine the shape of both pedals; all effects below are applied over it.
        if now.in_vehicle && matches!(now.kind, Kind::Other | Kind::Motorcycle) && !now.jetski && now.starting.is_none() {
            // The title sends no brake while the engine of a car is off.
            if now.drive.dead && !bike && !braking && (idle(&raw[0]) || raw[0] == pedal) {
                raw[0] = Some(brake(Trigger::Off));
                (fit[0], brakes) = (raw[0], true);
            }
            let is = crate::pedals::Is {
                bike, brake: brakes, gas: !shoots && now.titles[1] != Some(t::STARTING), notch: notches[1],
                rests: notches[1].is_some_and(|(_, zone)| crate::limiter::rests(now.pulls[1], zone)),
                abs: now.abs && (if bike { options.bike_abs } else { options.abs }) > 0, strength: options.strength[if bike { 2 } else { 1 }],
                theirs: (if bike { options.bike_throttle } else { options.throttle }) == t::GAMES, gone: now.rest.pedals, hot: now.hot,
            };
            crate::pedals::shape(&mut raw, &mut fit, &now.drive, &options.drive, is);
        }
        // Both pedals with their notches, before the effects of a moment. A pedal without its notch, such as that of an engine that is off, is none.
        for slot in [0, 1] {
            let there = |pedal: &Bytes, at: usize| t::halves(pedal).is_some_and(|own| own[at] > own[at - 1]);
            let pedal = raw[slot].zip(notches[slot]).filter(|(pedal, (_, zone))| there(pedal, usize::from(*zone)) && ![aims, shoots][slot]);
            notched[slot] = pedal.map(|(pedal, (_, zone))| (pedal, zone));
            raw[slot] = bumps[slot].or(raw[slot]);
        }
        // A wheel is about to lock: the brake of a car or a motorcycle pulses, instead of its resistance or on top of
        // it. A gear change, a jump and its landing take precedence (below).
        let (brakes, abs) = if bike { (now.rolls == Rolls::Forward && !now.jetski, options.bike_abs) } else { (braking && now.kind == Kind::Other, options.abs) };
        if brakes && now.abs && abs == t::ON_THE_BRAKE && now.starting.is_none() {
            raw[0] = Some(t::pulsed(raw[0].unwrap_or(FREE), now.abs_up));
            fit[0] = raw[0];
        } else if brakes && now.abs && abs > 0 && now.starting.is_none() {
            let mut pulse = t::encode(t::abs(abs));
            pulse[9] = t::ABS_HZ[usize::from(now.snow)];
            raw[0] = Some(pulse);
        }
        // A vibration that lasts fades; when nothing is left of it, the pedal keeps its own shape.
        let long = |effect: Trigger| t::quieter(effect, now.rest.buzz, crate::rest::STEPS).map(t::encode);
        // The wheels of a bus or a truck hardly spin: no vibration for pulling away.
        let launch = if bike { options.bike_launch } else { options.launch };
        // The rev limiter, if enabled and readable, replaces the vibration for pulling away hard, which is only
        // estimated from the speed.
        let by_revs = now.revs && matches!(now.kind, Kind::Other | Kind::Motorcycle) && (if bike { options.bike_rev_limit } else { options.rev_limit }) > 0;
        if now.launch && launch > 0 && now.starting.is_none() && !(now.heavy && now.kind == Kind::Other) && !by_revs {
            raw[1] = long(t::buzz(if boat { t::BOAT_ENGINE } else { t::LAUNCH }, launch)).or(raw[1]);
        }
        // Pulling away hard in reverse: on L2, which is the throttle then.
        if now.launch_back && options.back_launch > 0 && now.starting.is_none() && !braking && now.kind == Kind::Other && !now.heavy && !by_revs {
            raw[0] = long(t::buzz(t::LAUNCH, options.back_launch)).or(raw[0]);
        }
        if now.ratchet && options.handbrake > 0 && now.kind == Kind::Other && now.starting.is_none() && !aims {
            raw[0] = Some(t::encode(t::buzz(t::RATCHET, options.handbrake)));
        }
        // Off the ground the wheels turn freely, so both triggers are free; at the landing there is a jolt. Cars only:
        // during a motorcycle's wheelie a wheel is off the ground as well. Never on a trigger that a passenger uses for
        // a gun: without the wall on which the trigger rests, the gun would fire.
        if now.kind == Kind::Other && now.starting.is_none() {
            let jolt = (now.landed && options.landing > 0).then(|| t::encode(t::landing(options.landing, now.hard)));
            let both = jolt.or(now.airborne.then_some(FREE));
            for (slot, gun) in raw.iter_mut().zip([aims, shoots]) {
                if both.is_some() && !gun {
                    *slot = both;
                }
            }
        }
        // The beats of the engine on the throttle, which is L2 in reverse. A gear change, a landing and the vibration at
        // top speed take precedence, but not the vibrations of spinning wheels: the engine is in its upper range then as
        // well, and equal revs are to feel equal.
        let engine = matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none() && !now.airborne;
        let rev = if bike { options.bike_rev_limit } else { options.rev_limit };
        let throttle = usize::from(!now.rev_back);
        let turns = engine && rev > 0 && now.rev_limit > 0 && now.shift.is_none() && !now.landed && !now.limit && !now.jetski
            && !now.drive.dead && (!now.rev_back || options.reverse && !bike) && ![aims, shoots][throttle];
        pulses = turns;
        // Wheels spinning in place: vibration on the pedal that drives them, which is L2 in reverse.
        let burns = now.burnout && options.burnout > 0 && matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none();
        let burns = burns.then_some(usize::from(bike || braking || now.pulls[0] <= now.pulls[1]));
        if let Some(slot) = burns.filter(|&slot| !(turns && slot == throttle)) {
            raw[slot] = long(t::buzz(t::BURNOUT, options.burnout)).or(raw[slot]);
        }
        // Wheels spinning on the move: a weaker vibration on the throttle, for a moment.
        let spins = options.burnout > 0 && (now.spins || now.caught) && burns.is_none() && !now.landed && !now.jetski
            && matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none() && !now.airborne;
        let spins = spins.then_some(usize::from(bike || braking || now.pulls[0] <= now.pulls[1])).filter(|&slot| ![aims, shoots][slot]);
        // The end of the spinning is a single event and remains.
        let caught = now.caught && !now.spins && spins == Some(throttle);
        if let Some(slot) = spins.filter(|&slot| !(turns && !caught && slot == throttle)) {
            raw[slot] = if now.spins { long(t::buzz(t::SPIN, options.burnout)).or(raw[slot]) } else { Some(t::encode(t::buzz(t::CAUGHT, options.burnout))) };
        }
        // A gear change: on the throttle, or while braking on the brake.
        if let Some((phase, _)) = now.shift
            && matches!(now.kind, Kind::Other | Kind::Motorcycle)
            && !now.jetski
            && now.starting.is_none()
            && !now.airborne
        {
            // Braking: L2 is pressed further than the throttle.
            let brakes = now.pulls[0] > now.pulls[1] && now.pulls[0] > 25;
            let (slot, level) = if brakes { (0, options.gear_brake) } else { (1, options.gear_shift) };
            if level > 0 {
                // Its strength is set by its own option, not by that of the resistances.
                raw[slot] = Some(t::encode(t::shift(phase, level)));
                fit[slot] = raw[slot];
            }
        }
        // The engine at its limit, or misfiring when damaged: on the throttle. Not in the air, where the triggers are
        // free.
        if engine && now.limit {
            raw[1] = long(t::LIMIT).or(raw[1]);
        }
        if engine && now.cough {
            raw[1] = Some(t::encode(t::COUGH));
        }
        match now.starting {
            // Either trigger starts it.
            Some(Start::Car) if options.start_car => raw = [Some(t::encode(t::START_CAR)); 2],
            Some(Start::Bike) if options.start_bike => raw = [Some(t::encode(t::START_BIKE)); 2],
            _ => {}
        }
        crate::pedals::moments(&mut raw, &now.drive, &options.drive, [aims, shoots], now.shift.is_some(), now.pulls);
        // Resistance instead of a vibration: a vibrating trigger has none, and feels empty while it is held.
        if turns && !caught && !raw[throttle].is_some_and(|b| t::shakes(&b)) {
            if now.rev_limit == crate::revs::CUT {
                raw[throttle] = Some(FREE);
                fit[throttle] = raw[throttle];
            } else if now.rev_limit < crate::revs::PAUSE {
                // The configured strength applies to the pedal, not to the beat.
                let pedal = raw[throttle].unwrap_or(FREE);
                let pedal = if fit[throttle] == raw[throttle] { pedal } else { t::scale_encoded(pedal, options.strength[if bike { 2 } else { 1 }]) };
                raw[throttle] = Some(crate::craft::Over::Beat(0, now.rev_limit).on(pedal));
                fit[throttle] = raw[throttle];
            }
        }
    } else if !options.guns {
        // On foot, with none of the effects above: left to the layer, which may have settings of its own for guns.
        raw = [None; 2];
    } else {
        // An automatic pistol: the title sends no vibration, so the mod uses that of the SMGs.
        if now.fires && !matches!(now.titles[1], Some(Trigger::Vibration { .. })) {
            raw[1] = Some(r2(t::MADE_BURST));
        }
        // The speargun: an effect of its own where the title has none; free during a reload. (Light: the light pull of
        // all weapons; unchanged: the title has none.)
        if now.hash == t::BULLHEAD && idle(&raw[1]) && !now.loading && matches!(options.weapons, 1 | 2 | t::AT_THE_SHOT) {
            raw[1] = Some(t::encode(t::speargun(options, now.shot)));
        }
        // With the speargun L2 is only used for aiming: the resistance of a heavy weapon, as configured. The break on
        // the way into the aim has to be in place before the player aims, whereas the title only sends an effect once
        // the player does.
        if options.aim == t::INTO_THE_SIGHTS && (idle(&raw[0]) || aims) && let Some(way) = t::sights(now.group, now.shot) {
            raw[0] = Some(t::encode(way));
        } else if now.hash == t::BULLHEAD && idle(&raw[0]) && options.aim > 0 {
            raw[0] = Some(t::encode(if options.aim == 1 { t::AIM } else { t::aim_of(t::group::LAUNCHER) }));
        }
        if options.throw_click && idle(&raw[1]) && let Some(click) = t::idle_r2(now.group, now.hash) {
            raw[1] = Some(t::encode(click));
        }
        if options.sticky && now.group == t::group::THROWN && now.hash == t::STICKY && idle(&raw[1]) {
            raw[1] = Some(t::encode(t::sticky_r2(now.armed)));
        }
        // No ammunition left. During a reload R2 stays free, as the title has it.
        if options.empty_click && now.empty && idle(&raw[1]) && t::weapon_profile(now.group).is_some() {
            raw[1] = Some(t::encode(t::EMPTY));
        }
        // An explosion, or the handling of the gun. On R2 only while there is no effect on it: if a wall on which the
        // trigger rests were replaced, the trigger would move on and fire the gun.
        for (i, knock) in now.knocks.into_iter().enumerate() {
            if let Some(knock) = knock.filter(|_| i == 0 || idle(&raw[1])).and_then(|knock| knock.under_a_finger(now.pulls[i])) {
                raw[i] = Some(t::encode(knock));
            }
        }
        // The last rounds of a magazine and the first one of the next magazine change the resistance of the pull.
        if now.tale.pull > 0 && shoots && let Some(wall) = raw[1].as_mut() {
            *wall = t::heavier(*wall, now.tale.pull);
        }
        if now.kick && pushes {
            let push = t::encode(t::kick(gun, now.shot).0);
            raw[1] = Some(if now.tale.quiet { t::heavier(push, 50) } else { push });
        }
        // The effect sequence of the gun (magic.rs) replaces all of these effects, at the strength of its own option.
        // Where it leaves a trigger free, the pulses for the handling of the gun remain.
        for (i, on) in now.tale.on.into_iter().enumerate() {
            if let Some(on) = on {
                let knock = now.knocks[i].filter(|_| on == Trigger::Off).and_then(|knock| knock.under_a_finger(now.pulls[i]));
                raw[i] = Some(t::encode(knock.unwrap_or(on)));
                fit[i] = raw[i];
            }
        }
        // The barrel in the supporting hand, together with the pulses of that sequence on L2.
        if let Some(on) = now.barrel.over(now.tale.on[0]).filter(|_| now.knocks[0].is_none()) {
            raw[0] = Some(t::encode(on));
            fit[0] = raw[0];
        }
        if now.wheel {
            raw = [Some(FREE); 2];
        }
    }
    let drives = now.in_vehicle || braking;
    // The effects of an aircraft or a boat, applied over its levers and over other vibrations there; not while it has
    // to be started. A crash (below) and a gun take precedence.
    if now.in_vehicle && now.starting.is_none() && !(now.air_start && options.air_start) {
        for (i, gun) in [aims, shoots].into_iter().enumerate() {
            // On a bicycle R2 has no strokes while the rider aims with L2; with a gun in both hands there is no paddle in them.
            if let Some(over) = now.craft[i].filter(|_| !gun && !(aims && now.kind == Kind::Bicycle) && !(now.kayak && (aims || shoots))) {
                raw[i] = Some(over.on(raw[i].unwrap_or(FREE)));
                fit[i] = raw[i];
            }
        }
    }
    // A crash or an explosion, in any vehicle: over all of these, but never on a trigger that is used for a gun.
    if drives && now.starting.is_none() && !now.air_start {
        for (slot, (knock, gun)) in raw.iter_mut().zip(now.knocks.into_iter().zip([aims, shoots])) {
            if let Some(knock) = knock.filter(|_| !gun) {
                *slot = Some(t::encode(knock.on_a_pedal()));
            }
        }
    }
    // Nothing of these moves a trigger that a notch of the speed limiter holds.
    for slot in [0, 1] {
        if let Some((pedal, _)) = notched[slot].filter(|&(_, zone)| crate::limiter::rests(now.pulls[slot], zone)) {
            raw[slot] = Some(pedal);
            fit[slot] = raw[slot];
        }
    }
    // A passenger with a gun. The driver fires with the bumpers.
    if now.kick && pushes && shoots && drives && !two_wheels {
        raw[1] = Some(t::encode(t::kick(gun, now.shot).0));
    }
    // For a passenger too, the effects of a gun are left to the layer then, while those of the vehicle remain the
    // mod's. The effect during a start is on L2 as well and resembles aiming, so it is excluded.
    if !options.guns {
        if aims && now.starting.is_none() && now.titles[0] != Some(t::STARTING) {
            raw[0] = None;
        }
        if shoots {
            raw[1] = None;
        }
    }
    // Slow motion: fewer rounds per second, and a slower vibration accordingly.
    if (now.fires || matches!(now.titles[1], Some(Trigger::Vibration { .. })))
        && let Some(r2) = raw[1].as_mut().filter(|r| r[0] == 0x26)
    {
        r2[9] = crate::pace::slowed(r2[9], now.pace);
    }
    // The minigame that starts a car keeps the title's effect, on which it depends.
    if now.titles[1] == Some(t::HOTWIRE) {
        raw = now.titles.map(|title| title.map(t::encode));
    }
    let [weapons, cars, bikes] = options.strength;
    std::array::from_fn(|i| {
        let strength = if !drives || i == 1 && shoots { weapons } else if two_wheels { bikes } else if boat || flies { t::Intensity::Strong } else { cars };
        // The strength of a vibration is set by its own option (or by the title).
        let is = raw[i].map(|b| if t::shakes(&b) || Some(b) == fit[i] { b } else { t::scale_encoded(b, strength) });
        // Half steps on either trigger lower the power of both motors, and the stronger pulses need the full one: it
        // would change with each pulse, and the resistance of the other trigger with it. With the haptics, out.rs does the
        // same whenever full power is requested (haptics/power.rs), and only then: they are levelled for it.
        if pulses && !crate::haptics::plays() { is.map(t::whole) } else { is }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
    const NOTCH: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    const AIM: Trigger = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);

    /// The gun fires at a position for which walls end in the zone `end`; the pulls with a break of their own are not
    /// moved.
    fn at(end: u8) -> t::Shot {
        t::Shot { ends: [end; 2], ..t::Shot::USUAL }
    }

    fn enhanced(now: Now) -> [Option<Bytes>; 2] {
        wanted(&now, Style::Enhanced, Options { throttle: 1, ..made() })
    }

    /// The options with every strength at its maximum, so that no effect is scaled (by default, cars are one third
    /// lighter).
    fn made() -> Options {
        // Pulling away hard is not in the settings: its code is used for the engine of boats and by these tests. The
        // vibrations are at their normal level, not at the light one.
        let buzzes = Options { burnout: 2, landing: 2, rev_limit: 2, bike_rev_limit: 2, ..Options::default() };
        Options { strength: [t::Intensity::Strong; 3], gym_strength: t::Intensity::Strong, launch: 2, bike_launch: 2, back_launch: 2, drive: Default::default(), ..buzzes }
    }

    /// The title's effects on foot, in a car and for the weapon groups, and the effects that replace them.
    #[test]
    fn the_titles_effects_are_replaced_by_those_of_the_pull_request() {
        let o = made();
        let pedal = Some(t::encode(t::THROTTLE));
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        assert_eq!(enhanced(car), [Some(t::encode(t::brake(BRAKE, o.brake, 0))), pedal]);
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

    /// While adrenaline is in effect, all settings are those with the guns at weak, whatever is configured. The change waits
    /// until both triggers are released.
    #[test]
    fn adrenaline_makes_the_guns_light() {
        let set = |strength: &str| {
            crate::settings::read_for_tests(&format!("weapon_strength = {strength}\r\n"));
            crate::settings::options()
        };
        let weak = set("weak");
        assert_eq!(weak.strength[0], t::Intensity::Weak);
        for strength in ["medium", "strong"] {
            let own = set(strength);
            assert!(own != weak && own.strength[1..] == weak.strength[1..]);
            let after = |works, pulls| {
                eases(works, pulls);
                crate::settings::options()
            };
            for pulls in [[0, 10], [10, 0], [255, 0], [0, 180], [90, 90]] {
                assert_eq!(after(true, pulls), own, "{pulls:?}");
            }
            assert_eq!([[9, 9], [0, 255], [200, 0]].map(|pulls| after(true, pulls)), [weak; 3]);
            assert_eq!([[0, 255], [30, 0], [0, 0]].map(|pulls| after(false, pulls)), [weak, weak, own]);
        }
        set("strong");
    }

    #[test]
    fn the_limiters_notch_only_in_a_car_when_chosen() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let car = Now { rolls: Rolls::Forward, ..car };
        let on = Options { notch: 2, throttle: 0, ..made() };
        let bump = |zones| Some(t::encode(Trigger::MultiFeedback(zones)));
        // On a free pedal: 2 of 8.
        let alone = bump([0, 0, 0, 0, 0, 0, 0, 2, 0, 0]);
        assert_eq!(wanted(&car, Style::Enhanced, on)[1], alone);
        let pedal = wanted(&car, Style::Enhanced, Options { throttle: 1, ..on })[1];
        assert_eq!(pedal, Some(t::encode(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm_at_80 = Options { notch: 3, notch_zone: 8, ..on };
        assert_eq!(wanted(&car, Style::Enhanced, firm_at_80)[1], bump([0, 0, 0, 0, 0, 0, 0, 0, 4, 0]));
        // Also over the resistance for pulling away, and afterwards on a free pedal; in reverse on L2 as well.
        let away = Options { slow_throttle: true, reverse_notch: 3, ..on };
        assert_eq!(wanted(&Now { slow: true, ..car }, Style::Enhanced, away)[1], pedal);
        assert_eq!(wanted(&car, Style::Enhanced, away)[1], alone);
        let back = Now { titles: [Some(Trigger::Off); 2], ..car };
        assert_eq!(wanted(&Now { slow: true, ..back }, Style::Enhanced, away), [bump([1, 1, 1, 1, 1, 1, 1, 5, 1, 1]), pedal]);
        assert_eq!(wanted(&back, Style::Enhanced, away)[0], bump([0, 0, 0, 0, 0, 0, 0, 4, 0, 0]));
        // The same step at every strength for cars, with the resistance and without it, on L2 as well.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let of = |now: &Now, throttle, n| wanted(now, Style::Enhanced, Options { throttle, notch: n, reverse_notch: n, strength: [strength; 3], ..on });
            assert_eq!([2, 3].map(|n| of(&car, 1, n)[1]), [3, 5].map(|z| bump([1, 1, 1, 1, 1, 1, 1, z, 1, 1])), "{strength:?}");
            assert_eq!([2, 3].map(|n| of(&car, 2, n)[1]), [3, 5].map(|z| bump([0, 0, 0, 0, 0, 1, 1, z, 1, 1])), "{strength:?}");
            assert_eq!([2, 3].map(|n| of(&back, 0, n)), [2, 4].map(|z| [bump([0, 0, 0, 0, 0, 0, 0, z, 0, 0]); 2]), "{strength:?}");
        }
        // Whether the car moves or stands.
        for rolls in [Rolls::Back, Rolls::Unknown] {
            assert_eq!(wanted(&Now { rolls, ..car }, Style::Enhanced, on)[1], alone, "{rolls:?}");
        }
        // L2 in reverse: with its notch only if enabled, and never while L2 is the brake.
        let back = Now { titles: [Some(Trigger::Off); 2], ..car };
        assert_eq!(wanted(&back, Style::Enhanced, on)[0], Some(FREE));
        let l2 = Options { reverse_notch: 3, ..on };
        assert_eq!(wanted(&back, Style::Enhanced, l2)[0], bump([0, 0, 0, 0, 0, 0, 0, 4, 0, 0]));
        assert_ne!(wanted(&car, Style::Enhanced, l2)[0], wanted(&back, Style::Enhanced, l2)[0], "braking: the brake");
        assert_eq!(wanted(&back, Style::Enhanced, Options { reverse: false, ..l2 })[0], Some(FREE));
        assert_eq!(wanted(&back, Style::Enhanced, l2)[1], wanted(&back, Style::Enhanced, on)[1], "R2 keeps its own strength");
        assert_eq!(wanted(&back, Style::Enhanced, Options { notch_zone: 4, ..l2 }), [4, 2].map(|z| bump([0, 0, 0, 0, z, 0, 0, 0, 0, 0])), "both at the same place");
        // The throttle grip of a motorcycle has the notch if enabled, on top of its resistance.
        let ride = Now { kind: Kind::Motorcycle, ..car };
        let d = Options { bike_throttle: 1, ..Options::default() };
        let grip_notch = wanted(&ride, Style::Enhanced, Options { bike_notch: 2, ..d })[1];
        // The resistance of the grip (light: 1 from zone 1 on) is kept, and the notch at 70% is two steps higher.
        assert_eq!(grip_notch, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm = wanted(&ride, Style::Enhanced, Options { bike_notch: 3, bike_throttle: 2, ..d })[1];
        assert_eq!(firm, Some(t::encode(Trigger::MultiFeedback([0, 2, 2, 2, 2, 2, 2, 6, 2, 2]))));
        // The notch is perceptible at every strength, also with a resistance from half of the travel on and on a free
        // grip.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let r2 = |bike_throttle, bike_notch| wanted(&ride, Style::Enhanced, Options { bike_throttle, bike_notch, strength: [strength; 3], ..d })[1];
            assert_eq!((r2(1, 2), r2(2, 3)), (grip_notch, firm), "{strength:?}");
            assert_eq!(r2(4, 2), Some(t::encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 3, 1, 1]))));
            assert_eq!([r2(0, 2), r2(0, 3)], [2, 4].map(|s| bump([0, 0, 0, 0, 0, 0, 0, s, 0, 0])));
        }
        let at_40 = wanted(&ride, Style::Enhanced, Options { bike_notch: 2, notch_zone: 4, ..d })[1];
        assert_eq!(at_40, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 3, 1, 1, 1, 1, 1]))));
        assert_ne!(wanted(&ride, Style::Enhanced, d)[1], grip_notch, "off by default");
        assert_eq!(wanted(&car, Style::Enhanced, Options::default())[1], Some(t::encode(t::throttle(Options::default()).unwrap())), "no notch by default: the pedal");
        for kind in [Kind::Motorcycle, Kind::Boat, Kind::Plane, Kind::Helicopter, Kind::Bicycle] {
            assert_ne!(wanted(&Now { kind, ..car }, Style::Enhanced, on)[1], alone, "{kind:?}");
        }
        assert_ne!(wanted(&Now { launch: true, pulls: [0, 255], ..car }, Style::Enhanced, on)[1], alone, "pulling away hard, past the notch");
        assert_eq!(wanted(&Now { in_vehicle: false, titles: [None; 2], ..car }, Style::Enhanced, on), [None; 2]);
    }

    /// Interaction of the ABS with all other L2 effects in a car: it takes priority over the resistance
    /// and yields to momentary effects.
    #[test]
    fn the_abs_beside_l2s_other_effects() {
        let o = Options { abs: 2, gear_brake: 2, ..made() };
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, abs: true, pulls: [255, 0], ..Now::default() };
        let l2 = |now: Now, o: Options| wanted(&now, Style::Enhanced, o)[0];
        let pulse = Some(t::encode(t::abs(2)));
        for brake in 0..4 {
            for brake_from in 0..4 {
                for heavy in [false, true] {
                    let o = Options { brake, brake_from, heavy_brake: 2, ..o };
                    assert_eq!(l2(Now { heavy, ..car }, o), pulse, "with every brake");
                    assert_eq!(l2(Now { heavy, ..car }, Options { abs: 0, ..o }), l2(Now { heavy, abs: false, ..car }, o), "off, as without it");
                }
            }
        }
        for level in 1..4 {
            for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
                assert_eq!(l2(car, Options { abs: level, strength: [strength; 3], ..o }), Some(t::encode(t::abs(level))), "as strong as its own option says");
            }
        }
        // Momentary effects: a gear change, being in the air, a landing.
        for phase in [crate::ride::Phase::Release, crate::ride::Phase::Snap, crate::ride::Phase::Buzz] {
            let shifts = Now { shift: Some((phase, false)), ..car };
            assert_eq!(l2(shifts, o), l2(Now { abs: false, ..shifts }, o));
            assert_ne!(l2(shifts, o), pulse);
            assert_eq!(l2(shifts, Options { gear_brake: 0, ..o }), pulse);
        }
        assert_eq!(l2(Now { airborne: true, ..car }, o), Some(FREE));
        assert_eq!(l2(Now { landed: true, ..car }, o), Some(t::encode(t::landing(o.landing, 0))));
        // In reverse L2 is the throttle, with all of its effects; also the menu of a petrol station, a start and the
        // pause menu.
        for now in [
            Now { titles: [Some(Trigger::Off), Some(Trigger::Off)], rolls: Rolls::Back, ..car },
            Now { titles: [Some(Trigger::Off), Some(Trigger::Off)], rev_limit: 6, rev_back: true, ..car },
            Now { held_up: true, ..car },
            Now { starting: Some(Start::Car), ..car },
            Now { titles: [Some(Trigger::Off); 2], paused: true, ..car },
        ] {
            assert_eq!(l2(now, Options { reverse_notch: 1, ..o }), l2(Now { abs: false, ..now }, Options { reverse_notch: 1, ..o }), "{now:?}");
            assert_ne!(l2(now, o), pulse, "{now:?}");
        }
        for kind in [Kind::Bicycle, Kind::Boat, Kind::Plane, Kind::Helicopter] {
            assert_ne!(l2(Now { kind, ..car }, o), pulse, "{kind:?}");
        }
        // A motorcycle has an option of its own, whether the title sends its brake or not. There is no pulse while it
        // is pushed backwards, on a jet ski and during a start, and a gear change takes precedence.
        let o = Options { abs: 0, bike_abs: 3, bike_gear_brake: 2, ..o };
        for titles in [car.titles, [Some(Trigger::Off); 2]] {
            let bike = Now { kind: Kind::Motorcycle, titles, ..car };
            for bike_brake in 0..4 {
                assert_eq!(l2(bike, Options { bike_brake, ..o }), Some(t::encode(t::abs(3))));
            }
            for (now, o) in [
                (bike, Options { bike_abs: 0, abs: 3, ..o }), (Now { rolls: Rolls::Back, ..bike }, o), (Now { jetski: true, ..bike }, o),
                (Now { starting: Some(Start::Bike), ..bike }, o), (Now { shift: Some((crate::ride::Phase::Snap, false)), ..bike }, o),
            ] {
                assert_eq!(l2(now, o), l2(Now { abs: false, ..now }, o), "{now:?}");
            }
        }
        // R2 is not affected.
        for now in [car, Now { burnout: true, ..car }, Now { rev_limit: 6, revs: true, ..car }, Now { cough: true, ..car }] {
            assert_eq!(wanted(&now, Style::Enhanced, o)[1], wanted(&Now { abs: false, ..now }, Style::Enhanced, o)[1]);
        }
    }

    /// At [`t::ON_THE_BRAKE`] the pedal keeps its resistance while the ABS is active, and the pulses are added to it.
    #[test]
    fn the_abs_on_the_brakes_own_resistance() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, abs: true, pulls: [255, 0], ..Now::default() };
        let bike = Now { kind: Kind::Motorcycle, titles: [Some(Trigger::Off); 2], ..car };
        let of = |now: Now, o: Options| t::strengths(&wanted(&now, Style::Enhanced, o)[0].unwrap());
        for now in [car, bike, Now { heavy: true, ..car }] {
            for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
                for level in 0..4 {
                    for more in 0..4 {
                        let o = Options { abs: 4, bike_abs: 4, brake: level, bike_brake: level, brake_from: more, bike_brake_from: more, strength: [strength; 3], ..made() };
                        let [firm, down, up] = [Now { abs: false, ..now }, now, Now { abs_up: true, ..now }].map(|now| of(now, o));
                        let what = format!("{:?} {strength:?} {level} {more}: {firm:?} {down:?} {up:?}", now.kind);
                        // Every zone in which the brake has a resistance keeps one, and one of the two halves is the
                        // brake itself.
                        assert!((0..10).all(|z| (down[z] > 0) == (firm[z] > 0) && up[z] >= down[z]) && (level == 0 || down == firm || up == firm), "{what}");
                        // The two halves differ by two steps or more at the end of the pedal, also with the brake off.
                        assert!(up[9] >= down[9] + 2, "{what}");
                    }
                }
            }
        }
        // The other levels are unchanged, and slower where snow lies.
        for level in 1..4 {
            let pulse = |snow, abs_up| wanted(&Now { snow, abs_up, ..car }, Style::Enhanced, Options { abs: level, ..made() })[0].unwrap();
            assert_eq!((pulse(false, false), pulse(true, false)[9]), (t::encode(t::abs(level)), 9));
            assert_eq!([false, true].map(|snow| pulse(snow, true)), [false, true].map(|snow| pulse(snow, false)));
        }
    }

    /// The three levels differ at every strength. At the weakest one, which is the default for motorcycles, light and
    /// medium would otherwise be identical.
    #[test]
    fn a_motorcycles_brakes_are_three() {
        let bike = Now { kind: Kind::Motorcycle, titles: [Some(Trigger::Off); 2], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            for titles in [bike.titles, [Some(BRAKE), Some(NOTCH)]] {
                for more in 0..4 {
                    let [light, medium, firm] = [1, 2, 3].map(|bike_brake| t::halves(&wanted(&Now { titles, ..bike }, Style::Enhanced, Options { bike_brake, bike_brake_from: more, strength: [strength; 3], ..made() })[0].unwrap()).unwrap());
                    assert!(light != medium && medium != firm, "{strength:?} {more}: {light:?} {medium:?} {firm:?}");
                    assert!((0..10).all(|z| light[z] <= medium[z] && medium[z] <= firm[z]), "{strength:?} {more}: {light:?} {medium:?} {firm:?}");
                }
            }
        }
        // Each of them is free at first and then rises evenly: the light one, which is the default, by half steps from the
        // controller's lightest resistance on.
        assert_eq!(wanted(&bike, Style::Enhanced, Options { drive: Default::default(), ..Options::default() })[0], Some(t::encode(Trigger::Halves([0, 0, 1, 1, 2, 2, 2, 2, 3, 3]))));
        for level in 1..4 {
            for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
                let zones = t::halves(&t::bike_brake_at(Trigger::Off, t::bike_brake(level), 0, strength)).unwrap();
                assert!(zones[..2] == [0; 2] && zones[2] > 0 && zones[9] > zones[2] && zones[2..].windows(2).all(|w| (0..=2).contains(&(w[1] as i8 - w[0] as i8))), "{level} {strength:?}: {zones:?}");
            }
        }
    }

    /// [`t::FEATHER`]: the throttle and the brake of cars and motorcycles are lighter than at the light level, and
    /// nothing else changes.
    #[test]
    fn the_level_feather_is_lighter_than_light() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() };
        // The effective strength in steps of the controller, with the reduced power of the motors taken into account.
        let felt = |now: &Now, o: Options| {
            let (b, cut) = t::settle(wanted(now, Style::Enhanced, o), true);
            b.map(|b| t::strengths(&b.unwrap()).map(|s| f32::from(s) * f32::from(8 - cut) / 8.0))
        };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let o = Options { strength: [strength; 3], ..Options::default() };
            let feathered = Options { throttle: t::FEATHER, bike_throttle: t::FEATHER, brake: t::FEATHER, bike_brake: t::FEATHER, ..o };
            let light = Options { throttle: 2, bike_throttle: 4, brake: 1, bike_brake: 1, ..o };
            for kind in [Kind::Other, Kind::Motorcycle, Kind::Bicycle] {
                let now = Now { kind, ..car };
                let ([l2, r2], [was_l2, was_r2]) = (felt(&now, feathered), felt(&now, light));
                assert!((0..10).all(|z| l2[z] <= was_l2[z] && (l2[z] > 0.0) == (was_l2[z] > 0.0) && l2[z] <= l2[(z + 1).min(9)]) && l2[2] == 0.5, "{kind:?} {strength:?}: {l2:?} {was_l2:?}");
                assert!(l2.iter().sum::<f32>() < 0.8 * was_l2.iter().sum::<f32>(), "{kind:?} {strength:?}: {l2:?} {was_l2:?}");
                if kind != Kind::Bicycle {
                    assert_eq!((r2, was_r2), ([0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5, 0.5], [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0]));
                }
                // On one trigger alone: the other one is not affected.
                if kind != Kind::Bicycle {
                    assert_eq!(felt(&now, Options { throttle: 2, bike_throttle: 4, ..feathered }), [l2, was_r2]);
                    assert_eq!(felt(&now, Options { brake: 1, bike_brake: 1, ..feathered }), [was_l2, r2]);
                }
            }
            // The brake of a car at the medium strength: from 0.5 to 1.5.
            if strength == t::Intensity::Medium {
                assert_eq!(felt(&car, feathered)[0], [0.0, 0.0, 0.5, 0.5, 0.5, 1.0, 1.0, 1.0, 1.5, 1.5]);
            }
            // In reverse L2 is the throttle and therefore equally light. The notch of the limiter is two or four steps
            // above it, up to the maximum of 4.
            let back = Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..car };
            assert_eq!(felt(&back, feathered), [felt(&car, feathered)[1]; 2]);
            for (notch, top) in [(2, 2.5), (3, 4.0)] {
                let r2 = felt(&car, Options { notch, ..feathered })[1];
                assert_eq!((r2[6], r2[7], r2[8]), (0.5, top, 0.5));
            }
            // The brake of a truck: one level firmer is the light one of a car, two levels firmer the medium one.
            for more in 0..3 {
                let truck = felt(&Now { heavy: true, ..car }, Options { heavy_brake: more, ..feathered })[0];
                assert_eq!(truck, felt(&car, Options { brake: [t::FEATHER, 1, 2][usize::from(more)], ..feathered })[0]);
            }
            // Momentary effects keep their strength: a gear change, a landing, the ABS, spinning wheels.
            use crate::ride::Phase::Snap;
            for now in [Now { shift: Some((Snap, true)), ..car }, Now { landed: true, ..car }, Now { abs: true, ..car }, Now { burnout: true, ..car }] {
                let ([l2, r2], [was_l2, was_r2]) = (felt(&now, feathered), felt(&now, light));
                assert!(now.shift.is_none() && !now.burnout || r2 == was_r2, "{now:?}");
                assert!(!now.landed && !now.abs || l2 == was_l2, "{now:?}");
            }
        }
    }

    /// A longer free travel only affects the brake of a car, which is as firm as before at its end.
    #[test]
    fn the_brake_can_be_free_for_longer() {
        let first = |b: Bytes| (b[0], u16::from_le_bytes([b[1], b[2]]).trailing_zeros());
        let last = |b: Bytes| u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> 27 & 7;
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, pulls: [120, 0], ..Now::default() };
        for brake in 1..4 {
            for heavy in [false, true] {
                for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
                    let l2 = |brake_from| wanted(&Now { heavy, ..car }, Style::Enhanced, Options { brake, brake_from, strength: [strength; 3], ..made() });
                    let all = [0, 1, 2, 3].map(l2);
                    assert_eq!(all.map(|b| first(b[0].unwrap())), [(0x21, 2), (0x21, 3), (0x21, 4), (0x21, 5)]);
                    assert!(all.iter().all(|b| last(b[0].unwrap()) == last(all[0][0].unwrap()) && b[1] == all[0][1]));
                }
            }
        }
        let half = Options { brake_from: 3, reverse_notch: 1, ..made() };
        assert_eq!(wanted(&car, Style::Enhanced, Options { brake: 0, ..half })[0], Some(FREE), "off stays off");
        // Not in reverse, and not in other types of vehicles.
        for now in [
            Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..car },
            Now { kind: Kind::Motorcycle, ..car },
            Now { kind: Kind::Motorcycle, titles: [Some(Trigger::Off); 2], ..car },
            Now { kind: Kind::Bicycle, ..car },
            Now { kind: Kind::Boat, ..car },
            Now { kind: Kind::Plane, ..car },
        ] {
            assert_eq!(wanted(&now, Style::Enhanced, half), wanted(&now, Style::Enhanced, Options { brake_from: 0, ..half }), "{now:?}");
        }
        // A motorcycle has an option of its own (issue #1), with the title's brake and without it; the lever of a
        // bicycle does not change.
        let ride = Now { kind: Kind::Motorcycle, ..car };
        for now in [ride, Now { titles: [Some(Trigger::Off); 2], ..ride }] {
            for bike_brake in 1..4 {
                let all = [0, 1, 2, 3].map(|bike_brake_from| wanted(&now, Style::Enhanced, Options { bike_brake, bike_brake_from, brake_from: 3, ..made() }));
                assert_eq!(all.map(|b| t::halves(&b[0].unwrap()).unwrap().iter().position(|h| *h > 0)), [Some(2), Some(3), Some(4), Some(5)]);
                assert!(all.iter().all(|b| last(b[0].unwrap()) == last(all[0][0].unwrap()) && b[1] == all[0][1]));
            }
        }
        let wheel = Now { kind: Kind::Bicycle, ..car };
        assert_eq!(wanted(&wheel, Style::Enhanced, Options { bike_brake_from: 3, ..made() }), wanted(&wheel, Style::Enhanced, made()));
    }

    /// Whatever happens for a moment before the finger has passed the notch of the limiter, the trigger is nothing but the pedal with its notch.
    /// Past it, and while the trigger is released, nothing is different.
    #[test]
    fn only_the_pedal_and_its_notch_act_before_the_notch_is_passed() {
        use crate::pedals::Now as Drive;
        use crate::ride::Phase::*;
        let car = Now { titles: [Some(Trigger::Off), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let ride = Now { kind: Kind::Motorcycle, rolls: Rolls::Forward, ..car };
        let drive = crate::pedals::Set { edge: 3, kerbs: 3, flat: 3, lifts: 3, idle: 3, nitrous: 3, rest: true, ..Default::default() };
        let all = Options { launch: 3, burnout: 3, landing: 3, gear_shift: 3, bike_gear_shift: 3, limit: 3, cough: 3, rev_limit: 3, bike_rev_limit: 3, bike_launch: 3, jolt: 3, drive, ..made() };
        let moments = |now: Now| {
            let shifts = [Release, Snap, Buzz].map(|phase| Now { shift: Some((phase, true)), ..now });
            let revs = [crate::revs::CUT, 4, 16].map(|rev_limit| Now { rev_limit, ..now });
            let drives = [
                Drive { thumps: [5; 2], ..now.drive }, Drive { kick: 6, burns: true, ..now.drive }, Drive { flops: [4; 2], ..now.drive }, Drive { idles: 2, ..now.drive }, Drive { light: [true; 2], ..now.drive },
            ].map(|drive| Now { drive, ..now });
            let others = [
                Now { airborne: true, ..now }, Now { landed: true, hard: 8, ..now }, Now { launch: true, ..now }, Now { burnout: true, ..now }, Now { spins: true, ..now },
                Now { caught: true, ..now }, Now { limit: true, ..now }, Now { cough: true, ..now }, Now { knocks: [Some(t::Knock { hard: 6, hz: 10 }); 2], ..now },
                // A wheel at an obstacle, and a resistance that has faded.
                Now { titles: [now.titles[0], Some(Trigger::Feedback { position: 0, strength: 3 })], ..now }, Now { rest: crate::rest::Rest { pedals: [crate::rest::STEPS; 2], buzz: 0 }, ..now },
            ];
            shifts.into_iter().chain(revs).chain(drives).chain(others).collect::<Vec<_>>()
        };
        let mut kept = 0;
        for (now, bike) in [(car, false), (ride, true)] {
            for (throttle, notch, zone, strength) in (0..8).flat_map(|t| [1, 2, 3, 4].into_iter().flat_map(move |n| [3, 5, 7, 9].into_iter().flat_map(move |z| [t::Intensity::Weak, t::Intensity::Strong].map(|s| (t, n, z, s))))) {
                // In every second case the pedals of the vehicle type.
                let own = [throttle % 2 == 0; 2];
                let o = Options { throttle, bike_throttle: throttle, notch, bike_notch: notch, notch_zone: zone, strength: [strength; 3], drive: crate::pedals::Set { own, bike_own: own, ..drive }, ..all };
                let plain = Options { notch: 0, bike_notch: 0, ..o };
                let at = |now: Now, percent: u8| Now { pulls: [0, (u32::from(percent.min(100)) * 255).div_ceil(100) as u8], ..now };
                let pedal = wanted(&at(now, 0), Style::Enhanced, o)[1].unwrap();
                assert!(t::halves(&pedal).is_some_and(|zones| [-1, 1].map(|next| zones.get(usize::from(zone).wrapping_add_signed(next)).copied().unwrap_or(0)).iter().all(|beside| zones[usize::from(zone)] >= (beside + [2, 4, 8, 12][usize::from(notch) - 1] - 1).min(16))), "{bike} {throttle} {notch} {zone}: {pedal:?}");
                for percent in [10, 20, 10 * zone - 14, 10 * zone - 5, 10 * zone + 2, (10 * zone + 12).min(96)] {
                    for now in moments(now) {
                        assert_eq!(wanted(&at(now, percent), Style::Enhanced, o)[1], Some(pedal), "{throttle} {notch} {zone} at {percent}: {now:?}");
                        kept += 1;
                    }
                }
                // Past the notch and on a released trigger, the effects are those without a limiter, or a resistance.
                for now in moments(now).into_iter().flat_map(|now| [at(now, 0), at(now, 9), at(now, 100)]) {
                    let [with, without] = [o, plain].map(|o| wanted(&now, Style::Enhanced, o)[1].unwrap());
                    assert!(with == without || t::halves(&with).is_some() && t::halves(&without).or((without == FREE).then_some([0; 10])).is_some(), "{throttle} {zone}: {with:?} {without:?} {now:?}");
                }
            }
        }
        assert!(kept > 5000, "{kept}");
    }

    #[test]
    fn the_rev_limiter_beats_on_the_gas() {
        let car = Now { titles: [Some(Trigger::Off), Some(NOTCH)], in_vehicle: true, rev_limit: 6, ..Now::default() };
        let o = Options { rev_limit: 2, ..made() };
        let beat = |now: &Now, slot: usize| {
            let pedal = wanted(&Now { rev_limit: 0, ..*now }, Style::Enhanced, o)[slot].unwrap_or(FREE);
            Some(crate::craft::Over::Beat(0, 6).on(pedal))
        };
        let buzz = beat(&car, 1);
        assert_eq!(wanted(&car, Style::Enhanced, o)[1], buzz);
        assert_ne!(wanted(&car, Style::Enhanced, made())[1], wanted(&Now { rev_limit: 0, ..car }, Style::Enhanced, made())[1], "on by default");
        assert_ne!(wanted(&car, Style::Enhanced, Options { rev_limit: 0, ..made() })[1], buzz);
        assert_ne!(wanted(&Now { rev_limit: 0, ..car }, Style::Enhanced, o)[1], buzz);
        // In reverse: on L2, where that is the throttle.
        let back = Now { rev_back: true, ..car };
        assert_eq!(wanted(&back, Style::Enhanced, Options { reverse: true, ..o })[0], beat(&back, 0));
        assert_ne!(wanted(&back, Style::Enhanced, Options { reverse: false, ..o })[0], beat(&back, 0));
        assert_ne!(wanted(&back, Style::Enhanced, Options { reverse: true, ..o })[1], buzz);
        // A motorcycle: its own option.
        let bike = Now { kind: Kind::Motorcycle, ..car };
        assert_ne!(wanted(&bike, Style::Enhanced, Options { bike_rev_limit: 0, ..o })[1], beat(&bike, 1));
        assert_eq!(wanted(&bike, Style::Enhanced, Options { bike_rev_limit: 2, ..o })[1], beat(&bike, 1));
        // Not during a start; a misfire takes precedence.
        assert_ne!(wanted(&Now { starting: Some(Start::Car), ..car }, Style::Enhanced, o)[1], buzz);
        assert_eq!(wanted(&Now { cough: true, ..car }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        // If enabled and readable, it replaces the vibration for pulling away hard; without the engine speed that one
        // remains.
        let go = Now { rev_limit: 0, launch: true, revs: true, ..car };
        let launch = Some(t::encode(t::buzz(t::LAUNCH, made().launch)));
        assert_ne!(wanted(&go, Style::Enhanced, o)[1], launch);
        assert_eq!(wanted(&Now { revs: false, ..go }, Style::Enhanced, o)[1], launch);
        assert_eq!(wanted(&go, Style::Enhanced, Options { rev_limit: 0, ..made() })[1], launch, "the limiter off");
        // Top speed keeps its own vibration: the rev limiter has no effect in the top gear.
        let top = Now { launch: false, limit: true, ..go };
        assert_eq!(wanted(&top, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
    }

    /// While the engine beats on the throttle, the motors of the triggers keep their full power and the other trigger its
    /// resistance. The strongest beats have the full strength on any pedal.
    #[test]
    fn the_beats_of_the_engine_do_not_change_the_other_trigger() {
        let own = Options { drive: crate::pedals::Set { own: [true; 2], bike_own: [true; 2], ..Default::default() }, ..Options::default() };
        let feather = Options { throttle: t::FEATHER, bike_throttle: t::FEATHER, brake: t::FEATHER, bike_brake: t::FEATHER, ..Options::default() };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            for (kind, rev_back) in [(Kind::Other, false), (Kind::Motorcycle, false), (Kind::Other, true)] {
                for o in [own, feather] {
                    let o = Options { strength: [strength; 3], rev_limit: 2, bike_rev_limit: 2, reverse: true, ..o };
                    let now = Now { kind, rev_back, titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() };
                    let at = |rev_limit| t::settle(wanted(&Now { rev_limit, ..now }, Style::Enhanced, o), true);
                    let (pause, power) = at(crate::revs::PAUSE);
                    assert_eq!(power, 0);
                    let mut most = 0;
                    for value in [10, 12, 14, 16, crate::revs::CUT] {
                        let (is, power) = at(value);
                        let throttle = usize::from(!rev_back);
                        assert_eq!((is[1 - throttle], power), (pause[1 - throttle], 0), "{kind:?} {strength:?} {value}");
                        most = most.max(t::strengths(&is[throttle].unwrap())[9]);
                    }
                    assert_eq!(most, 8);
                }
            }
        }
    }

    /// In slow motion the buzz of a firing weapon slows down, and nothing else changes.
    #[test]
    fn the_burst_slows_with_the_time() {
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };
        let smg = Now { titles: [None, Some(burst)], group: t::group::SMG, ..Now::default() };
        let at = |pace| enhanced(Now { pace, ..smg })[1].unwrap();
        let (full, slow) = (at(100), at(30));
        assert_eq!((full, at(0)[9]), (at(0), full[9]));
        assert_eq!((full[0], slow[9]), (0x26, crate::pace::slowed(full[9], 30)));
        assert!(slow[9] < full[9] && slow[..9] == full[..9]);
        let pull = Trigger::Weapon { start: 2, end: 5, strength: 4 };
        let aimed = |pace| enhanced(Now { titles: [None, Some(pull)], pace, ..smg });
        assert_eq!(aimed(30), aimed(100));
    }

    /// The vibration of each automatic weapon has the weapon's rate of fire, and is slower in slow motion. Its
    /// strength, the pull and all other effects do not change.
    #[test]
    fn the_burst_goes_at_the_weapons_own_pace() {
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };
        for group in [t::group::SMG, t::group::RIFLE, t::group::HEAVY, t::group::SHOTGUN] {
            let gun = Now { titles: [Some(AIM), Some(burst)], group, ..Now::default() };
            for bursts in 1..4 {
                let get = |now: Now| wanted(&now, Style::Enhanced, Options { bursts, ..made() });
                let (as_group, own) = (get(gun), get(Now { rate: Some(12), ..gun }));
                assert_eq!((own[0], own[1].unwrap()[9]), (as_group[0], 12));
                assert_eq!(own[1].unwrap()[..9], as_group[1].unwrap()[..9]);
                assert_eq!(get(Now { rate: Some(12), pace: 30, ..gun })[1].unwrap()[9], crate::pace::slowed(12, 30));
            }
            let rated = Now { rate: Some(12), ..gun };
            // The pull does not change, and it is used when the vibration is off.
            let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
            for (titles, o) in [([Some(AIM), Some(pull)], made()), (gun.titles, Options { bursts: 0, ..made() })] {
                assert_eq!(wanted(&Now { titles, ..rated }, Style::Enhanced, o), wanted(&Now { titles, ..gun }, Style::Enhanced, o));
            }
            // R2 of a driver remains the throttle, with the vibrations of the engine.
            let drives = Now { in_vehicle: true, limit: true, revs: true, ..gun };
            for kind in [Kind::Other, Kind::Motorcycle] {
                let [with, without] = [Some(12), None].map(|rate| wanted(&Now { rate, kind, ..drives }, Style::Enhanced, made())[1].unwrap());
                assert_eq!(with, without, "{kind:?}");
            }
        }
        // A burst made by another mod is over while R2 is still held: the pull is used, as before the burst and as with
        // the vibration off.
        for group in [t::group::SMG, t::group::RIFLE, t::group::HEAVY] {
            let gun = Now { titles: [Some(AIM), Some(burst)], group, rate: Some(12), ..Now::default() };
            let pull = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], ..gun };
            for weapons in 0..3 {
                let get = |now: Now, bursts| wanted(&now, Style::Enhanced, Options { weapons, bursts, ..made() });
                for bursts in 0..4 {
                    assert_eq!((get(Now { still: true, ..gun }, bursts), get(Now { still: true, ..pull }, bursts)), (get(pull, bursts), get(pull, bursts)));
                }
                assert_eq!(get(gun, 2)[1].unwrap()[0], 0x26);
            }
            let own = Options { weapons: 3, ..made() };
            assert_eq!(wanted(&Now { still: true, ..gun }, Style::Enhanced, own)[1], Some(FREE));
        }
        // The K17: the title sends no burst for it.
        let k17 = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::PISTOL, hash: t::K17, fires: true, ..Now::default() };
        assert_eq!([None, Some(16)].map(|rate| enhanced(Now { rate, ..k17 })[1].unwrap()[9]), [14, 16]);
    }

    /// A push for each round instead of the vibration, for every gun; between the pushes the pull remains.
    #[test]
    fn each_round_gives_r2_a_push() {
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };
        let get = |now: Now, o: Options| wanted(&now, Style::Enhanced, o)[1];
        let all = [t::group::PISTOL, t::group::REVOLVER, t::group::SMG, t::group::RIFLE, t::group::REPEATER, t::group::MG, t::group::HEAVY, t::group::SHOTGUN, t::group::SNIPER, t::group::LAUNCHER];
        for group in all {
            for weapons in [0, 1, 2, 3, t::AT_THE_SHOT] {
                let o = Options { weapons, bursts: t::KICKS, ..made() };
                for (rate, titles) in [(None, [Some(AIM), Some(pull)]), (None, [Some(AIM), Some(Trigger::Off)]), (Some(12), [Some(AIM), Some(burst)])] {
                    let gun = Now { titles, group, rate, pulls: [255; 2], shot: at(7), ..Now::default() };
                    let push = Some(t::encode(t::kick(group, at(7)).0));
                    // The push of the round, and after it the effect that R2 has with the vibration off.
                    assert_eq!((get(Now { kick: true, ..gun }, o), get(gun, o)), (push, get(gun, Options { bursts: 0, ..o })), "{gun:?}");
                    // Scaled by the strength for weapons.
                    let weak = Options { strength: [t::Intensity::Weak; 3], ..o };
                    assert_eq!(get(Now { kick: true, ..gun }, weak), push.map(|b| t::scale_encoded(b, t::Intensity::Weak)));
                    // No push with the weapon wheel open, under a parachute and for a driver.
                    let none = [Now { wheel: true, ..gun }, Now { chute: true, ..gun }, Now { in_vehicle: true, kind: Kind::Motorcycle, ..gun }];
                    for now in none.into_iter().chain((titles[1] == Some(Trigger::Off)).then_some(Now { in_vehicle: true, ..gun })) {
                        assert_eq!(get(Now { kick: true, ..now }, o), get(now, o), "{now:?}");
                    }
                }
                let beside = Now { titles: [Some(AIM), Some(burst)], group, rate: Some(12), in_vehicle: true, shot: at(7), ..Now::default() };
                assert_eq!(get(Now { kick: true, ..beside }, o), Some(t::encode(t::kick(group, at(7)).0)), "beside the driver");
                // At a rate of fire that is too high for pushes: the vibration.
                let fast = Now { titles: [Some(AIM), Some(burst)], group, rate: Some(22), ..Now::default() };
                assert_eq!([false, true].map(|kick| get(Now { kick, ..fast }, o)), [get(fast, Options { bursts: 2, ..o }); 2]);
            }
            // The other levels do not change. Where the normal level already has the maximum amplitude, the strong
            // level adds pushes.
            let fires = Now { titles: [Some(AIM), Some(burst)], group, rate: Some(9), shot: at(7), ..Now::default() };
            for bursts in 0..4 {
                let o = Options { bursts, ..made() };
                let pushed = get(Now { kick: true, ..fires }, o) != get(fires, o);
                assert_eq!(pushed, bursts == 3 && matches!(group, t::group::SHOTGUN | t::group::MG | t::group::HEAVY), "{group:#x} {bursts}");
            }
            let [normal, strong] = [2, 3].map(|bursts| [false, true].map(|kick| get(Now { kick, ..fires }, Options { bursts, ..made() })));
            assert!(normal != strong || t::weapon_profile(group).unwrap().fire.is_none(), "{group:#x}");
        }
    }

    /// Click and shot coincide: the break follows the known position of the shot, on foot and as a passenger.
    #[test]
    fn the_wall_gives_way_where_the_gun_fires() {
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let o = Options { weapons: t::AT_THE_SHOT, ..made() };
        for group in [t::group::PISTOL, t::group::REVOLVER, t::group::SMG, t::group::RIFLE, t::group::REPEATER, t::group::MG, t::group::SHOTGUN, t::group::SNIPER, t::group::LAUNCHER] {
            let gun = Now { titles: [Some(AIM), Some(pull)], group, ..Now::default() };
            for ends in [[6, 6], [7, 7], [6, 7], [5, 8], [3, 3]] {
                let shot = t::Shot { ends, ..t::Shot::USUAL };
                let wall = t::at_the_shot(group, shot).map(t::encode);
                assert_eq!(wanted(&Now { shot, ..gun }, Style::Enhanced, o), [Some(t::encode(t::aim_of(group))), wall]);
                assert_eq!(wanted(&Now { shot, in_vehicle: true, ..gun }, Style::Enhanced, o)[1], wall, "beside the driver");
                // The pulls with a break of their own are only moved where they would break after the shot; the title's
                // own pull never is.
                for weapons in 0..4 {
                    let o = Options { weapons, ..o };
                    let was = wanted(&gun, Style::Enhanced, o);
                    assert_eq!(wanted(&Now { shot, ..gun }, Style::Enhanced, o), was);
                    let late = t::Shot { behind: 0b1_1110_0000, ..shot };
                    let is = wanted(&Now { shot: late, ..gun }, Style::Enhanced, o)[1];
                    let wall = if weapons == 1 { t::LIGHT_PULL } else { t::weapon_profile(group).unwrap().r2 };
                    assert_eq!(is, if matches!(weapons, 1 | 2) { Some(t::encode(t::fits(wall, late))) } else { was[1] }, "{group:#x} {weapons}");
                }
            }
            // Where the title has no effect on R2, there is none here either: reloading, empty, not aiming.
            assert_eq!(wanted(&Now { titles: [Some(AIM), Some(Trigger::Off)], ..gun }, Style::Enhanced, o)[1], Some(FREE));
        }
        let bolt = Now { titles: [Some(Trigger::Off); 2], group: t::group::LAUNCHER, hash: t::BULLHEAD, shot: at(6), ..Now::default() };
        assert_eq!(wanted(&bolt, Style::Enhanced, o)[1], Some(t::encode(Trigger::Weapon { start: 4, end: 6, strength: 6 })));
        assert_eq!(wanted(&bolt, Style::Enhanced, made())[1], Some(t::encode(t::SPEARGUN)));
        assert_eq!(wanted(&Now { loading: true, ..bolt }, Style::Enhanced, o)[1], Some(FREE));
    }

    /// L2 breaks once on the way into the aim of a heavy gun, and is free while aiming.
    #[test]
    fn a_heavy_gun_is_brought_into_the_sights() {
        let o = Options { aim: t::INTO_THE_SIGHTS, ..made() };
        for group in [t::group::PISTOL, t::group::REVOLVER, t::group::SMG, t::group::RIFLE, t::group::REPEATER, t::group::MG, t::group::HEAVY, t::group::SHOTGUN, t::group::SNIPER, t::group::LAUNCHER, t::group::MELEE, t::group::THROWN, 0] {
            let way = t::sights(group, t::Shot::USUAL).map(t::encode);
            let l2 = |title, o| wanted(&Now { titles: [title, Some(Trigger::Off)], group, ..Now::default() }, Style::Enhanced, o)[0];
            let gun = t::weapon_profile(group).is_some();
            // The effect is the same before aiming and while aiming: nothing changes while L2 is held.
            assert_eq!((l2(Some(Trigger::Off), o), gun && l2(Some(AIM), o) != Some(way.unwrap_or(FREE))), (Some(way.unwrap_or(FREE)), false), "{group:#x}");
            assert_eq!(way.is_some(), !matches!(group, t::group::PISTOL | t::group::REVOLVER | t::group::SMG | t::group::MELEE | t::group::THROWN | 0));
            // Earlier where the launcher makes the title aim earlier.
            let sooner = t::Shot { ends: [3, 3], behind: 0b1_1110_0000, push: 5 };
            let early = |title| wanted(&Now { titles: [Some(title), Some(Trigger::Off)], group, shot: sooner, ..Now::default() }, Style::Enhanced, o)[0].unwrap();
            assert!(way.is_none() || [Trigger::Off, AIM].map(early).iter().all(|b| b[1..3] == [0b1100, 0] && b[3] == way.unwrap()[3]), "{group:#x}");
            // It breaks before the end of the travel, so that L2 is not held against a resistance.
            assert!(way.is_none_or(|w| w[0] == 0x25 && u16::from_le_bytes([w[1], w[2]]) < 1 << 8));
            for aim in 0..3 {
                assert_eq!(l2(Some(Trigger::Off), Options { aim, ..o }), Some(FREE), "the others only while aiming");
            }
        }
        let rifle = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::RIFLE, ..Now::default() };
        assert_eq!(wanted(&Now { wheel: true, ..rifle }, Style::Enhanced, o), [Some(FREE); 2]);
        assert_eq!(wanted(&Now { paused: true, titles: [Some(Trigger::Off); 2], ..rifle }, Style::Enhanced, o)[0], Some(FREE));
        let drives = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..rifle };
        assert_eq!(wanted(&drives, Style::Enhanced, o), wanted(&drives, Style::Enhanced, made()), "the brake stays the brake");
    }

    /// Guns can be left to the layer: both triggers with a weapon in hand, including a passenger's, and
    /// nothing else.
    #[test]
    fn guns_may_stay_the_layers() {
        let (ours, theirs) = (made(), Options { guns: false, ..made() });
        let get = |now: &Now, o| wanted(now, Style::Enhanced, o);
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };
        let groups = [t::group::PISTOL, t::group::REVOLVER, t::group::SMG, t::group::RIFLE, t::group::MG, t::group::SHOTGUN, t::group::SNIPER, t::group::LAUNCHER, t::group::HEAVY, t::group::THROWN, t::group::MELEE, 0];
        for group in groups {
            for titles in [[Some(AIM), Some(pull)], [Some(AIM), Some(burst)], [Some(AIM), Some(Trigger::Off)], [Some(Trigger::Off); 2], [None; 2]] {
                // Without a weapon to aim, an effect of the title is that of a scene (`passed`).
                if matches!(group, 0 | t::group::MELEE) && titles[0] == Some(AIM) {
                    continue;
                }
                let gun = Now { titles, group, rate: Some(12), pulls: [255; 2], ..Now::default() };
                for now in [gun, Now { fires: true, hash: t::K17, ..gun }, Now { still: true, ..gun }, Now { empty: true, ..gun }, Now { wheel: true, ..gun }, Now { armed: true, hash: t::STICKY, ..gun }, Now { hash: t::BULLHEAD, ..gun }, Now { loading: true, hash: t::BULLHEAD, ..gun }] {
                    assert_eq!(get(&now, theirs), [None; 2], "on foot: {now:?}");
                }
                // In a vehicle only the effects that the title sends for the gun itself.
                for kind in [Kind::Other, Kind::Motorcycle, Kind::Boat, Kind::Helicopter, Kind::Plane] {
                    let rides = Now { in_vehicle: true, kind, ..gun };
                    let (with, own) = (get(&rides, ours), get(&rides, theirs));
                    let aims = titles[0] == Some(AIM) && t::weapon_profile(group).is_some();
                    let shoots = matches!(titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
                    assert_eq!(own, [if aims { None } else { with[0] }, if shoots { None } else { with[1] }], "{rides:?}");
                }
            }
        }
        // Everything that has options of its own, with a gun in hand and without one.
        let gun = Now { group: t::group::RIFLE, titles: [Some(Trigger::Off); 2], pulls: [255; 2], ..Now::default() };
        let drives = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], ..gun };
        let others = [
            Now { hands: true, ..gun },
            Now { nozzle: Some(t::Nozzle::Lever), ..gun },
            Now { nozzle: Some(t::Nozzle::Knocks), ..gun },
            Now { chute: true, ..gun },
            Now { chute: true, opens: true, ..gun },
            Now { hit: true, ..gun },
            Now { paused: true, ..gun },
            drives,
            Now { abs: true, rolls: Rolls::Forward, ..drives },
            Now { launch: true, slow: true, ..drives },
            Now { rev_limit: 6, revs: true, ..drives },
            Now { kind: Kind::Motorcycle, rolls: Rolls::Forward, ..drives },
            Now { kind: Kind::Bicycle, ..drives },
            Now { kind: Kind::Boat, ..drives },
            Now { kayak: true, kind: Kind::Boat, ..drives },
            Now { titles: [Some(t::HOTWIRE); 2], ..drives },
            Now { titles: [Some(t::STARTING); 2], ..drives },
            Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car), ..drives },
            Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Bike), kind: Kind::Motorcycle, ..drives },
        ];
        for now in others {
            assert_eq!(get(&now, theirs), get(&now, ours), "{now:?}");
            assert!(get(&now, ours).iter().any(Option::is_some), "{now:?}");
        }
        // The other two styles take precedence.
        assert_eq!([Style::Game, Style::Off].map(|style| wanted(&gun, style, theirs)), [[None; 2], [Some(FREE); 2]]);
    }

    /// Each type of vehicle separately: left to the layer, free, or with the effects of this mod.
    #[test]
    fn a_kind_of_vehicle_may_stay_the_layers() {
        let get = |now: &Now, vehicles: [u8; 4]| wanted(now, Style::Enhanced, Options { vehicles, ..made() });
        let car = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], pulls: [255; 2], ..Now::default() };
        let all = [(Kind::Other, 0), (Kind::Motorcycle, 1), (Kind::Bicycle, 1), (Kind::Boat, 2), (Kind::Plane, 3), (Kind::Helicopter, 3)];
        let engine = |dead| crate::pedals::Now { dead, stone: dead, catches: !dead, ..Default::default() };
        for (kind, which) in all {
            let one = |is: u8| std::array::from_fn(|i| if i == which { is } else { 2 });
            for now in [
                Now { kind, rolls: Rolls::Forward, ..car }, Now { kind, launch: true, rev_limit: 6, revs: true, ..car }, Now { kind, landed: true, ..car }, Now { kind, titles: [None; 2], ..car },
                // What has no option of its own: off the ground, and with an engine that is off or catches.
                Now { kind, airborne: true, ..car }, Now { kind, drive: engine(true), ..car }, Now { kind, drive: engine(false), ..car },
            ] {
                assert_eq!((get(&now, one(1)), get(&now, one(0))), ([None; 2], [Some(FREE); 2]), "{now:?}");
                // The options of the other types have no effect here.
                let but: [u8; 4] = std::array::from_fn(|i| if i == which { 2 } else { 1 });
                assert_eq!(get(&now, but), get(&now, [2; 4]), "{now:?}");
            }
            // A passenger with a gun: its effects remain.
            let gun = Now { kind, titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, ..car };
            assert_eq!(get(&gun, one(1)), get(&gun, [2; 4]), "{gun:?}");
            assert!(get(&gun, one(0)).iter().all(|b| b.is_some_and(|b| b != FREE)), "{gun:?}");
        }
        let starts = Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car), ..car };
        assert_eq!(get(&starts, [1, 2, 2, 2]), [None; 2]);
        assert_eq!(get(&Now { kayak: true, kind: Kind::Boat, ..car }, [2, 2, 1, 2]), [None; 2]);
        // Effects that are not pedals do not change.
        for now in [Now { paused: true, ..car }, Now { titles: [Some(t::HOTWIRE); 2], ..car }, Now { in_vehicle: false, titles: [Some(Trigger::Off); 2], chute: true, ..car }, Now { in_vehicle: false, titles: [Some(Trigger::Off); 2], nozzle: Some(t::Nozzle::Lever), ..car }] {
            assert_eq!(get(&now, [0; 4]), get(&now, [2; 4]), "{now:?}");
        }
    }

    /// The speargun: the title has no effect for it, so the mod uses that of a tensioned band; R2 is free during a
    /// reload.
    #[test]
    fn the_speargun_has_a_trigger() {
        let gun = Now { titles: [Some(Trigger::Off); 2], group: t::group::LAUNCHER, hash: t::BULLHEAD, ..Now::default() };
        assert_eq!(enhanced(gun), [Some(t::encode(t::aim_of(t::group::LAUNCHER))), Some(t::encode(t::SPEARGUN))]);
        assert_eq!(wanted(&gun, Style::Enhanced, Options { aim: 0, ..made() })[0], Some(FREE));
        assert_eq!(enhanced(Now { loading: true, ..gun })[1], Some(FREE));
        assert_eq!(wanted(&gun, Style::Enhanced, Options { weapons: 0, ..made() })[1], Some(FREE));
        assert_eq!(wanted(&gun, Style::Enhanced, Options { weapons: 1, ..made() })[1], Some(t::encode(t::LIGHT_PULL)));
        // An effect that the title does send is converted to that of a launcher.
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off), Some(pull)], ..gun })[1], Some(t::encode(t::weapon_profile(t::group::LAUNCHER).unwrap().r2)));
    }

    /// The K17 keeps firing while R2 is held: the pull and the vibration of an SMG, the aiming resistance of a pistol.
    #[test]
    fn the_k17_fires_as_an_smg() {
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let k17 = Now { titles: [Some(AIM), Some(pull)], group: t::group::PISTOL, hash: t::K17, ..Now::default() };
        let smg = t::weapon_profile(t::group::SMG).unwrap();
        assert_eq!(enhanced(k17), [Some(t::encode(t::aim_of(t::group::PISTOL))), Some(t::encode(smg.r2))]);
        let firing = Now { fires: true, ..k17 };
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };
        assert_eq!(enhanced(firing)[1], Some(t::encode(burst)));
        assert_eq!(enhanced(Now { titles: [Some(AIM), Some(Trigger::Off)], ..firing })[1], Some(t::encode(burst)));
        // With the vibration off, the pull remains.
        assert_eq!(wanted(&firing, Style::Enhanced, Options { bursts: 0, ..made() })[1], Some(t::encode(smg.r2)));
        // Any gun for which the title does not report continuous fire (a fire mode mod): at its own rate of fire.
        let smg = Now { group: t::group::SMG, hash: 0x5EA6_E528, rate: Some(16), ..firing };
        let r2 = |titles, o| wanted(&Now { titles, ..smg }, Style::Enhanced, o)[1].unwrap();
        let own = r2([Some(AIM), Some(burst)], made());
        assert_eq!((own[0], own[9]), (0x26, 16));
        assert_eq!([Some(pull), Some(Trigger::Off), None].map(|title| r2([Some(AIM), title], made())), [own; 3]);
        // Any other pistol is unchanged.
        let pistol = Now { hash: 0x362c_337e, ..k17 };
        assert_eq!(enhanced(pistol)[1], Some(t::encode(t::weapon_profile(t::group::PISTOL).unwrap().r2)));
    }

    #[test]
    fn heavy_vehicles_brake_firmer_when_chosen() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let truck = Now { heavy: true, ..car };
        let o = Options { heavy_brake: 1, ..made() };
        let l2 = |now: &Now, o: Options| wanted(now, Style::Enhanced, o)[0];
        assert_eq!(l2(&truck, made()), l2(&truck, o), "firmer by default");
        assert_eq!(l2(&truck, o), Some(t::encode(t::brake(BRAKE, o.brake + 1, 0))));
        assert_eq!(l2(&truck, Options { heavy_brake: 2, ..o }), Some(t::encode(t::brake(BRAKE, o.brake + 2, 0))));
        assert_eq!(l2(&truck, Options { heavy_brake: 0, ..o }), l2(&car, o));
        assert_ne!(l2(&truck, o), l2(&car, o));
        assert_eq!(l2(&truck, Options { brake: 0, ..o }), l2(&car, Options { brake: 0, ..o }), "no brake stays none");
        // Burnout: vibration on R2 at the configured level, on a motorcycle as well; not during a start.
        let spin = Now { titles: [Some(BRAKE), Some(NOTCH)], burnout: true, ..car };
        assert_eq!(wanted(&spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_eq!(wanted(&spin, Style::Enhanced, Options { burnout: 3, ..o })[1], Some(t::encode(t::buzz(t::BURNOUT, 3))));
        assert_ne!(wanted(&spin, Style::Enhanced, Options { burnout: 0, ..o })[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..spin }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_ne!(wanted(&Now { starting: Some(Start::Car), ..spin }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // Burnout in reverse: on L2, not on R2.
        let back_spin = Now { titles: [Some(Trigger::Off); 2], burnout: true, pulls: [255, 0], ..car };
        assert_eq!(wanted(&back_spin, Style::Enhanced, o)[0], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_ne!(wanted(&back_spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // The beats of the engine replace the vibration of the wheels: equal revs feel equal, with spinning wheels too.
        let held = |now: Now| Now { rev_limit: 6, revs: true, ..now };
        for now in [spin, Now { kind: Kind::Motorcycle, ..spin }] {
            let off = Options { burnout: 0, ..o };
            assert_eq!(wanted(&held(now), Style::Enhanced, o)[1], wanted(&held(now), Style::Enhanced, off)[1]);
            assert_ne!(wanted(&held(now), Style::Enhanced, off)[1], wanted(&now, Style::Enhanced, off)[1]);
            let rolls = Now { burnout: false, ..now };
            assert_eq!(wanted(&held(rolls), Style::Enhanced, o)[1], wanted(&held(now), Style::Enhanced, o)[1]);
            // With the option of the pulses off the vibration remains.
            let none = Options { rev_limit: 0, bike_rev_limit: 0, ..o };
            assert_eq!(wanted(&held(now), Style::Enhanced, none), wanted(&now, Style::Enhanced, none));
        }
        assert_eq!(wanted(&Now { rev_back: true, ..held(back_spin) }, Style::Enhanced, o)[0], wanted(&Now { rev_back: true, burnout: false, ..held(back_spin) }, Style::Enhanced, o)[0], "backwards on L2");
        // Engine: the vibration at the limit and the misfire, both on R2; the misfire takes precedence. Neither during
        // a start.
        let limit = Now { titles: [Some(BRAKE), Some(NOTCH)], limit: true, ..car };
        assert_eq!(wanted(&limit, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_eq!(wanted(&Now { cough: true, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_ne!(wanted(&Now { kind: Kind::Boat, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_eq!(wanted(&Now { airborne: true, cough: true, ..limit }, Style::Enhanced, o), [Some(FREE); 2], "free in the air");
        assert_ne!(wanted(&Now { starting: Some(Start::Car), cough: true, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        // A fast car in reverse from a standstill, with L2 fully pressed: vibration on L2, but not while L2 is the
        // brake.
        let back_go = Now { titles: [Some(Trigger::Off); 2], launch_back: true, ..car };
        assert_eq!(wanted(&back_go, Style::Enhanced, o)[0], Some(t::encode(t::buzz(t::LAUNCH, 2))));
        assert_ne!(wanted(&Now { titles: [Some(BRAKE), Some(NOTCH)], ..back_go }, Style::Enhanced, o)[0], Some(t::encode(t::buzz(t::LAUNCH, 2))));
        assert_ne!(wanted(&back_go, Style::Enhanced, Options { back_launch: 0, ..o })[0], Some(t::encode(t::buzz(t::LAUNCH, 2))), "its own option");
        assert_eq!(wanted(&back_go, Style::Enhanced, Options { back_launch: 3, launch: 0, ..o })[0], Some(t::encode(t::buzz(t::LAUNCH, 3))));
        // A fast motorcycle pulling away: its own option.
        let bike_go = Now { kind: Kind::Motorcycle, launch: true, ..car };
        assert_eq!(wanted(&bike_go, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::LAUNCH, 2))));
        assert_eq!(wanted(&bike_go, Style::Enhanced, Options { bike_launch: 3, launch: 1, ..o })[1], Some(t::encode(t::buzz(t::LAUNCH, 3))));
        assert_ne!(wanted(&bike_go, Style::Enhanced, Options { bike_launch: 0, ..o })[1], Some(t::encode(t::buzz(t::LAUNCH, 2))));
        // A motorcycle: burnout on R2 even if L2 is pressed further.
        let bike_spin = Now { kind: Kind::Motorcycle, burnout: true, pulls: [255, 200], ..car };
        assert_eq!(wanted(&bike_spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // Stationary with the controls disabled: both pedals are free.
        assert_eq!(wanted(&Now { held_up: true, ..car }, Style::Enhanced, o), [Some(FREE); 2]);
        // L2 looks at a note, with a gun in hand.
        let aims = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::RIFLE, on_foot: true, ..Now::default() };
        assert!(wanted(&aims, Style::Enhanced, o).iter().all(|is| *is != Some(FREE)));
        assert_eq!(wanted(&Now { looks: true, ..aims }, Style::Enhanced, o), [Some(FREE); 2]);
        assert_eq!(wanted(&Now { looks: true, ..aims }, Style::Game, o), wanted(&aims, Style::Game, o));
        // A gear change: on R2, and while braking on L2; each only if enabled.
        use crate::ride::Phase;
        let up = Now { titles: [Some(BRAKE), Some(NOTCH)], shift: Some((Phase::Snap, true)), pulls: [0, 200], ..car };
        assert_eq!(wanted(&up, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))), "light by default");
        assert_eq!(wanted(&up, Style::Enhanced, Options { strength: [t::Intensity::Weak; 3], ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))), "light pedals do not weaken it");
        assert_eq!(wanted(&Now { shift: Some((Phase::Release, true)), ..up }, Style::Enhanced, o)[1], Some(t::encode(Trigger::Off)));
        let down = Now { shift: Some((Phase::Buzz, false)), pulls: [200, 0], ..up };
        assert_ne!(wanted(&down, Style::Enhanced, o)[0], Some(t::encode(t::shift(Phase::Buzz, 1))), "braking: off by default");
        assert_eq!(wanted(&down, Style::Enhanced, Options { gear_brake: 3, ..o })[0], Some(t::encode(t::shift(Phase::Buzz, 3))));
        assert_ne!(wanted(&up, Style::Enhanced, Options { gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        // On a motorcycle: levels of its own, light on the throttle by default.
        let ride_up = Now { kind: Kind::Motorcycle, ..up };
        assert_eq!(wanted(&ride_up, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        assert_eq!(wanted(&ride_up, Style::Enhanced, Options { gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))), "the option for cars does not apply");
        assert_ne!(wanted(&ride_up, Style::Enhanced, Options { bike_gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        assert_ne!(wanted(&Now { kind: Kind::Motorcycle, ..down }, Style::Enhanced, o)[0], Some(t::encode(t::shift(Phase::Buzz, 1))), "braking: off by default");
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..down }, Style::Enhanced, Options { bike_gear_brake: 3, ..o })[0], Some(t::encode(t::shift(Phase::Buzz, 3))));
        assert_ne!(wanted(&Now { kind: Kind::Bicycle, ..up }, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))), "no gears on a bicycle");
        // A jump: free in the air; a jolt at the landing, unless it is switched off.
        let air = Now { titles: [Some(BRAKE), Some(NOTCH)], airborne: true, ..car };
        assert_eq!(wanted(&air, Style::Enhanced, o), [Some(FREE); 2]);
        let down = Now { titles: [Some(BRAKE), Some(NOTCH)], landed: true, ..car };
        assert_eq!(wanted(&down, Style::Enhanced, o), [Some(t::encode(t::landing(2, 0))); 2]);
        assert_ne!(wanted(&down, Style::Enhanced, Options { landing: 0, ..o })[0], Some(t::encode(t::landing(2, 0))));
        assert_ne!(wanted(&Now { kind: Kind::Motorcycle, ..air }, Style::Enhanced, o), [Some(FREE); 2], "a wheelie does not count as flight");
        assert_ne!(wanted(&Now { kind: Kind::Boat, ..down }, Style::Enhanced, o)[1], Some(t::encode(t::landing(2, 0))), "not a boat");
        // Pulling away hard: vibration in a car, but not in a bus.
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        assert_eq!(wanted(&go, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        assert_ne!(wanted(&Now { heavy: true, ..go }, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        // At every level the strengths stay within the controller's maximum of 8.
        for b in 0..=5 {
            if let Trigger::Slope { start_strength, end_strength, .. } = t::brake(BRAKE, b, 0) {
                assert!(start_strength <= 8 && end_strength <= 8 && start_strength <= end_strength, "{b}");
            }
        }
    }

    /// The jolt depends on how hard the landing is; wheels that spin on the move cause a short vibration on the
    /// throttle; the handbrake clicks. The gun of a passenger keeps its wall during all of this: without it, the
    /// trigger would move on and fire the gun.
    #[test]
    fn a_car_that_jumps_spins_its_wheels_and_has_a_handbrake() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, pulls: [0, 255], ..Now::default() };
        let get = |now: Now, o: Options| wanted(&now, Style::Enhanced, o);
        let hard = |landing| [0, 1, 2].map(|hard| t::strengths(&get(Now { landed: true, hard, ..car }, Options { landing, ..made() })[1].unwrap())[9]);
        assert_eq!([1, 2, 3].map(hard), [[3, 4, 6], [4, 6, 8], [6, 8, 8]]);
        // Only if enabled; a burnout takes precedence.
        let (on, off) = (made(), Options { burnout: 0, ..made() });
        let (spins, caught) = (Now { spins: true, ..car }, Now { caught: true, ..car });
        assert_eq!([spins, caught].map(|now| get(now, off)), [get(car, off); 2]);
        assert_eq!([spins, caught].map(|now| get(now, on)[1]), [t::SPIN, t::CAUGHT].map(|e| Some(t::encode(e))));
        assert_eq!((get(car, on), get(Now { burnout: true, ..spins }, on)), (get(car, off), get(Now { burnout: true, ..car }, on)));
        assert_eq!(get(spins, on)[0], get(car, on)[0], "L2 is the brake");
        // The beats of the engine take precedence over the vibration, not over its end. A gear change, being in the air and a
        // landing take precedence over it.
        let turns = |now: Now| Now { rev_limit: 6, revs: true, ..now };
        assert_eq!([get(turns(spins), on), get(turns(caught), on)], [get(turns(car), on), get(caught, on)]);
        for now in [Now { shift: Some((crate::ride::Phase::Snap, true)), ..car }, Now { airborne: true, ..car }, Now { landed: true, ..car }] {
            assert_eq!(get(Now { spins: true, ..now }, on), get(now, on), "{now:?}");
        }
        // In reverse on L2; on a motorcycle on R2; not on the water and not during a start.
        let back = Now { titles: [Some(Trigger::Off); 2], pulls: [255, 0], rolls: Rolls::Back, ..spins };
        assert_eq!(get(back, on), [Some(t::encode(t::SPIN)), get(Now { spins: false, ..back }, on)[1]]);
        assert_eq!(get(Now { kind: Kind::Motorcycle, ..spins }, on)[1], Some(t::encode(t::SPIN)));
        for now in [Now { kind: Kind::Motorcycle, jetski: true, ..spins }, Now { kind: Kind::Boat, ..spins }, Now { starting: Some(Start::Car), ..spins }] {
            assert_eq!(get(now, on), get(Now { spins: false, ..now }, on), "{now:?}");
        }
        // The handbrake: L2, off by default.
        let hand = Now { ratchet: true, ..car };
        assert_eq!((get(hand, made()), get(hand, Options { handbrake: 2, ..made() })), (get(car, made()), [Some(t::encode(t::RATCHET)), get(car, made())[1]]));
        assert_eq!(get(Now { kind: Kind::Motorcycle, ..hand }, Options { handbrake: 2, ..made() }), get(Now { kind: Kind::Motorcycle, ..car }, made()));
        // Three levels of each.
        let most = |b: Option<Bytes>| t::strengths(&b.unwrap())[9];
        let all = |now: Now, slot: usize, o: fn(u8) -> Options| [1, 2, 3].map(|level| most(get(now, o(level))[slot]));
        assert_eq!(all(hand, 0, |handbrake| Options { handbrake, ..made() }), [3, 5, 8]);
        assert_eq!([spins, caught].map(|now| all(now, 1, |burnout| Options { burnout, ..made() })), [[2, 4, 8], [3, 5, 8]]);
        // A passenger with a gun.
        let all = Options { handbrake: 2, ..made() };
        let beside = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, pulls: [255, 120], ..car };
        for now in [Now { airborne: true, ..beside }, Now { landed: true, hard: 2, ..beside }, Now { spins: true, ..beside }, Now { ratchet: true, ..beside }] {
            assert_eq!(get(now, all), get(beside, all), "{now:?}");
        }
    }

    /// The effects of craft.rs are applied over the levers of an aircraft or a boat, but not over effects with a higher
    /// priority.
    #[test]
    fn effects_of_aircraft_and_boats_are_applied_over_their_levers() {
        use crate::craft::Over;
        let get = |now: Now| wanted(&now, Style::Enhanced, made());
        let free = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, pulls: [0, 255], ..Now::default() };
        let craft = [Some(Over::Click(4)), Some(Over::Heavier(3))];
        let ways = [Now { kind: Kind::Helicopter, ..free }, Now { kind: Kind::Plane, ..free }, Now { kind: Kind::Boat, ..free }, Now { kind: Kind::Boat, airboat: true, ..free }, Now { kind: Kind::Motorcycle, jetski: true, ..free }];
        for now in ways {
            let lever = get(now).map(Option::unwrap);
            assert_eq!(get(Now { craft, ..now }), [Some(Over::Click(4).on(lever[0])), Some(Over::Heavier(3).on(lever[1]))], "{now:?}");
            assert_ne!(get(Now { craft, ..now }), get(now));
            // An effect on one trigger only: here it removes all resistance.
            assert_eq!(get(Now { craft: [None, Some(Over::Free)], ..now }), [Some(lever[0]), Some(FREE)]);
            // In place of a vibration that is already there.
            let thump = crate::craft::thump(6);
            assert_eq!(get(Now { craft: [Some(thump); 2], launch: true, ..now }), [Some(thump.on(FREE)); 2]);
            // A crash takes precedence. A start, the gun of a passenger and the pause menu are not affected.
            let crash = [Some(t::Knock { hard: 8, hz: 9 }); 2];
            assert_eq!(get(Now { craft, knocks: crash, ..now }), get(Now { knocks: crash, ..now }));
            let gun = Trigger::Weapon { start: 2, end: 6, strength: 3 };
            for own in [Now { starting: Some(Start::Car), ..now }, Now { titles: [Some(AIM), Some(gun)], group: t::group::PISTOL, pulls: [255, 120], ..now }, Now { paused: true, ..now }] {
                assert_eq!(get(Now { craft, ..own }), get(own), "{own:?}");
            }
        }
        // The start of an aircraft takes precedence, if it is enabled.
        let waits = Now { kind: Kind::Helicopter, air_start: true, craft, ..free };
        let with = |air_start: bool, craft| wanted(&Now { craft, ..waits }, Style::Enhanced, Options { air_start, ..made() });
        assert_eq!(with(true, craft), with(true, [None; 2]));
        assert_ne!(with(false, craft), with(false, [None; 2]));
        // None of this on foot.
        let walks = Now { in_vehicle: false, ..free };
        assert_eq!(get(Now { craft, ..walks }), get(walks));
    }

    /// The pulses of a crash, an explosion and a reload (jolts.rs) in all situations. They never replace the wall of a
    /// gun: the trigger that rests on it would move on and fire the gun.
    #[test]
    fn a_knock_never_takes_a_guns_wall_away() {
        let (soft, hard) = (t::Knock { hard: 3, hz: 12 }, t::Knock { hard: 8, hz: 9 });
        let shakes = |knock: t::Knock, from: usize| Some(t::encode(Trigger::MultiVibration { frequency: knock.hz, amplitudes: std::array::from_fn(|z| if z >= from { knock.hard } else { 0 }) }));
        let get = |now: Now| wanted(&now, Style::Enhanced, made());
        // In any vehicle, at any position of the pedals, and over the other effects on them.
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() };
        let free = Now { titles: [Some(Trigger::Off); 2], ..car };
        let bike = Now { kind: Kind::Motorcycle, ..car };
        for now in [car, free, bike, Now { abs: true, ..car }, Now { airborne: true, ..car }, Now { kind: Kind::Bicycle, ..free }, Now { kind: Kind::Boat, ..free }, Now { kind: Kind::Helicopter, ..free }] {
            for pulls in [[0, 0], [120, 255]] {
                let now = Now { pulls, ..now };
                assert_eq!(get(Now { knocks: [Some(hard); 2], ..now }), [shakes(hard, 0); 2], "{now:?}");
                assert_eq!(get(Now { knocks: [Some(hard), None], ..now }), [shakes(hard, 0), get(now)[1]]);
            }
        }
        let both = [Some(hard); 2];
        for now in [Now { starting: Some(Start::Car), ..free }, Now { kind: Kind::Plane, air_start: true, ..free }, Now { kayak: true, kind: Kind::Boat, ..free }] {
            assert_eq!(get(Now { knocks: both, ..now }), get(now), "{now:?}");
        }
        for title in [Trigger::Weapon { start: 2, end: 6, strength: 3 }, Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 }] {
            let gun = Now { titles: [Some(AIM), Some(title)], group: t::group::RIFLE, pulls: [255, 150], ..Now::default() };
            let beside = Now { in_vehicle: true, ..gun };
            assert_eq!(get(Now { knocks: both, ..beside }), get(beside), "beside the driver");
            // On foot R2 keeps its wall. L2 is held for aiming and gets the pulse at its end only, so that the aim is
            // not lost; in between there is none.
            assert_eq!(get(Now { knocks: both, ..gun }), [shakes(hard, 8), get(gun)[1]]);
            let half = Now { pulls: [120, 150], ..gun };
            assert_eq!(get(Now { knocks: both, ..half }), get(half));
        }
        // During a reload R2 is free and gets its pulse where it is released or held at its end.
        for (r2, is) in [(0, shakes(soft, 0)), (24, shakes(soft, 0)), (25, Some(FREE)), (204, Some(FREE)), (205, shakes(soft, 8)), (255, shakes(soft, 8))] {
            let loads = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::RIFLE, pulls: [0, r2], loading: true, ..Now::default() };
            assert_eq!(get(Now { knocks: [None, Some(soft)], ..loads }), [get(loads)[0], is], "{r2}");
        }
        // R2 does not change with a grenade, the button of the sticky bomb and an empty gun. None with the weapon wheel
        // open, and none with the guns left to the layer.
        let thrown = Now { titles: [Some(Trigger::Off); 2], group: t::group::THROWN, ..Now::default() };
        for now in [Now { hash: t::GRENADES[0], ..thrown }, Now { hash: t::STICKY, ..thrown }, Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::PISTOL, empty: true, pulls: [255, 0], ..Now::default() }] {
            assert_eq!(get(Now { knocks: both, ..now })[1], get(now)[1], "{now:?}");
        }
        assert_eq!(get(Now { knocks: both, ..thrown }), [shakes(hard, 0); 2], "nothing on either");
        assert_eq!(get(Now { knocks: both, wheel: true, ..thrown }), [Some(FREE); 2]);
        assert_eq!(wanted(&Now { knocks: both, ..thrown }, Style::Enhanced, Options { guns: false, ..made() }), [None; 2]);
        for style in [Style::Off, Style::Game] {
            assert_eq!(wanted(&Now { knocks: both, ..car }, style, made()), wanted(&car, style, made()));
        }
    }

    #[test]
    fn by_default_the_gas_is_free_for_half() {
        let off = Some(Trigger::Off);
        let pedal = Some(t::encode(Trigger::Feedback { position: 5, strength: 1 }));
        for titles in [[Some(BRAKE), Some(NOTCH)], [off, Some(NOTCH)], [off, off]] {
            let now = Now { titles, in_vehicle: true, ..Now::default() };
            // L2: the brake, or in reverse the same pedal as R2.
            let [l2, r2] = wanted(&now, Style::Enhanced, Options::default());
            assert_eq!((l2 != Some(FREE), r2), (true, pedal));
            let [_, r2] = wanted(&now, Style::Enhanced, Options { throttle: 0, ..Options::default() });
            assert_eq!(r2, Some(FREE), "off: free");
        }
    }

    #[test]
    fn engines_start_their_own_way() {
        let car = Now { titles: [Some(t::STARTING); 2], in_vehicle: true, starting: Some(Start::Car), ..Now::default() };
        assert_eq!(enhanced(car), [Some(t::encode(t::START_CAR)); 2], "either trigger starts it");
        // A small resistance that ends, twice in one effect, at every strength.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let key = t::strengths(&t::scale_encoded(t::encode(t::START_CAR), strength));
            let clicks: Vec<usize> = (1..10).filter(|&z| key[z - 1] > 0 && key[z] == 0).collect();
            assert_eq!(clicks, [4, 8], "{strength:?}: {key:?}");
        }
        let bike = Now { starting: Some(Start::Bike), kind: Kind::Motorcycle, ..car };
        assert_eq!(enhanced(bike), [Some(t::encode(t::START_BIKE)); 2]);
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..bike }), enhanced(bike), "standing, as it does");
        let off = Options { start_car: false, start_bike: false, ..Options::default() };
        for now in [car, bike] {
            // The title's own resistance is kept: it may prompt the player to do something.
            assert_eq!(wanted(&now, Style::Enhanced, off), [Some(t::encode(t::STARTING)); 2]);
        }
        let ride = Now { titles: [Some(BRAKE), Some(NOTCH)], starting: None, ..bike };
        let grip = |n| wanted(&ride, Style::Enhanced, Options { bike_throttle: n, ..Options::default() })[1];
        assert_eq!(enhanced(ride)[1], grip(4), "light from half by default");
        assert_eq!(grip(1), Some(t::encode(Trigger::Feedback { position: 1, strength: 1 })));
        // Light, medium, strong, light from half of the travel on: all of them differ at every strength.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let all = [0, 1, 2, 3, 4].map(|bike_throttle| wanted(&ride, Style::Enhanced, Options { bike_throttle, strength: [strength; 3], ..Options::default() })[1].unwrap());
            assert_eq!((all[0], all[1], all[4]), (FREE, grip(1).unwrap(), t::encode(Trigger::Feedback { position: 5, strength: 1 })));
            assert!((0..5).all(|i| (0..i).all(|j| all[i] != all[j])), "{strength:?}: {all:?}");
        }
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off); 2], ..ride })[1], grip(4), "always there, not only with the notch");
        assert!(enhanced(ride)[0] != Some(FREE));
        let pushed = Now { rolls: Rolls::Back, ..ride };
        assert_eq!(enhanced(pushed), [Some(FREE), grip(4)], "no resistance backwards");
        assert!(enhanced(Now { kind: Kind::Other, ..pushed })[0] != Some(FREE), "a car's brake keeps the title's effect");
        let coasting = Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Forward, ..ride };
        assert_eq!(enhanced(coasting)[0], Some(t::bike_brake_at(Trigger::Off, t::bike_brake(1), 0, t::Intensity::Strong)), "the lever is there without the title's");
        for (now, lever) in [(ride, true), (coasting, true), (car, true), (pushed, false)] {
            let [l2, r2] = enhanced(Now { kind: Kind::Bicycle, ..now });
            assert_eq!((l2 != Some(FREE), r2), (lever, Some(t::encode(t::THROTTLE))), "a brake and pedals");
            let off = Options { pedals: 0, ..made() };
            assert_eq!(wanted(&Now { kind: Kind::Bicycle, ..now }, Style::Enhanced, off), [l2, Some(FREE)]);
            // An electric scooter: both triggers are free up to half of the travel, then lighter than those of a car.
            let scooter = Now { kind: Kind::Bicycle, scooter: true, ..now };
            let [l2, r2] = enhanced(scooter);
            assert_eq!(l2, Some(if lever { [0x21, 0xE0, 3, 0, 0, 0x20, 0x09, 0, 0, 0, 0] } else { FREE }));
            assert_eq!((l2 != Some(FREE), r2), (lever, Some([0x21, 0xE0, 3, 0, 0, 0, 0, 0, 0, 0, 0])));
            assert_eq!(wanted(&scooter, Style::Enhanced, Options { pedals: 2, ..made() }), [l2, r2], "a motor: no pedals to get going");
            assert_eq!(wanted(&scooter, Style::Enhanced, Options { pedals: 0, bike_brake: 0, ..Options::default() }), [Some(FREE); 2]);
            // The pedals by the speed step: lighter with each step at every strength, and light at the last one.
            for (strength, first) in [(t::Intensity::Weak, 3), (t::Intensity::Medium, 4), (t::Intensity::Strong, 6)] {
                let o = Options { pedals: 2, strength: [strength; 3], ..Options::default() };
                let all = [0, 1, 2, 3].map(|rolling| wanted(&Now { kind: Kind::Bicycle, rolling, ..now }, Style::Enhanced, o));
                let force = |b: [Option<Bytes>; 2]| { let b = b[1].unwrap(); (b[0], u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> 27 & 7, u16::from_le_bytes([b[1], b[2]]).trailing_zeros()) };
                assert_eq!((force(all[0]), force(all[3])), ((0x21, first - 1, 1), (0x21, 0, 5)));
                assert!((0..3).all(|i| force(all[i]).1 > force(all[i + 1]).1 || force(all[i]).2 < force(all[i + 1]).2), "{all:?}");
                assert!(all.iter().all(|b| b[0] == all[0][0]), "the brake is not touched");
            }
        }
        let on_foot = Now { starting: None, in_vehicle: false, ..car };
        assert_eq!(enhanced(on_foot), [Some(t::encode(t::STARTING)); 2]);
    }

    /// Effects of every kind that the title can request, as a scene with a tool can have them; among them resistances
    /// with the shape of a brake, of a throttle's notch and of a start.
    fn of_scenes() -> Vec<Trigger> {
        vec![
            Trigger::Feedback { position: 2, strength: 8 },
            Trigger::Weapon { start: 2, end: 7, strength: 8 },
            Trigger::Weapon { start: 2, end: 6, strength: 3 },
            Trigger::Vibration { position: 0, amplitude: 7, frequency: 30 },
            Trigger::MultiFeedback([8, 8, 8, 8, 8, 8, 8, 8, 8, 8]),
            Trigger::MultiFeedback([0, 0, 0, 0, 4, 6, 8, 8, 8, 8]),
            Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 5, 0, 0]),
            t::STARTING,
            Trigger::Slope { start: 1, end: 8, start_strength: 1, end_strength: 8 },
            Trigger::MultiVibration { frequency: 45, amplitudes: [0, 1, 2, 3, 4, 5, 6, 7, 8, 8] },
        ]
    }

    /// On foot, without a gun in hand, an effect of the title for which this mod has none reaches the controller
    /// unchanged, whatever is configured and whatever else happens.
    #[test]
    fn the_effects_of_a_scene_are_passed_on() {
        use crate::trigger::Intensity::{Medium, Strong, Weak};
        const HELD: u32 = 0xc715_f939;
        let walks = Now { on_foot: true, ..Now::default() };
        let knock = Some(t::Knock { hard: 5, hz: 40 });
        let happens = [
            walks,
            Now { wheel: true, ..walks },
            Now { knocks: [knock; 2], ..walks },
            Now { hands: true, beat: true, ..walks },
            Now { nozzle: Some(t::Nozzle::Lever), pulls: [255; 2], ..walks },
            Now { nozzle: Some(t::Nozzle::Knocks), ..walks },
            Now { hit: true, ..walks },
            Now { empty: true, fires: true, kick: true, ..walks },
        ];
        let effects = of_scenes();
        let bytes = |titles: [Option<Trigger>; 2]| titles.map(|e| Some(e.map_or(FREE, t::encode)));
        // Nothing in the hand, a tool (its group is 0), a held item, a melee and a thrown weapon.
        for (hash, group) in [(0, 0), (1, 0), (2, HELD), (3, t::group::MELEE), (4, t::group::THROWN)] {
            for strength in [Weak, Medium, Strong] {
                for (aim, guns) in [(0, true), (1, true), (2, false), (t::INTO_THE_SIGHTS, true)] {
                    let o = Options { strength: [strength; 3], aim, guns, ..Options::default() };
                    for now in happens.map(|now| Now { hash, group, ..now }) {
                        for (i, &a) in effects.iter().enumerate() {
                            let b = effects[(i + 1) % effects.len()];
                            for titles in [[Some(a), Some(b)], [None, Some(a)], [Some(Trigger::Off), Some(a)], [Some(a), Some(Trigger::Off)]] {
                                let is = wanted(&Now { titles, ..now }, Style::Enhanced, o);
                                assert_eq!(is, bytes(titles), "{titles:?} {group:08X} {strength:?} aim {aim}");
                            }
                        }
                    }
                }
            }
        }
        // The other two styles are not affected.
        let titles = [Some(effects[0]); 2];
        assert_eq!(wanted(&Now { titles, ..walks }, Style::Off, made()), [Some(FREE); 2]);
        assert_eq!(wanted(&Now { titles, ..walks }, Style::Game, made()), [None; 2]);
    }

    /// The resistance of the wrench is replaced on R2 only, and only in the stage with it.
    #[test]
    fn the_resistance_of_the_wrench_is_replaced_on_r2_only() {
        let third = Some(Trigger::MultiFeedback([5; 10]));
        let turn = Now { titles: [third; 2], on_foot: true, sink: true, ..Now::default() };
        let o = || Options { strength: [t::Intensity::Weak; 3], ..Options::default() };
        assert_eq!(wanted(&turn, Style::Enhanced, o()), [third, third.map(crate::stage::nut)].map(|e| e.map(t::encode)));
        assert_ne!(third.map(crate::stage::nut), third);
        assert_eq!(wanted(&Now { sink: false, ..turn }, Style::Enhanced, o()), [third.map(t::encode); 2]);
    }

    /// The effects for which this mod has its own are replaced as before: those of a gun, of aiming, of a set in the
    /// gym, and of the pedals of a vehicle, also in a menu, where the title's vehicle part does not run.
    #[test]
    fn known_effects_are_not_those_of_a_scene() {
        let walks = Now { on_foot: true, ..Now::default() };
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::RIFLE, hash: 1, ..walks };
        let fires = Now { titles: [Some(AIM), Some(Trigger::Vibration { position: 0, amplitude: 5, frequency: 10 })], ..gun };
        let lifts = Some(crate::gym::Lifting { kind: crate::gym::Kind::Lift, level: 0, height: 0, struggle: false, tremble: false, gives_way: 0 });
        let lift = [Some(Trigger::MultiFeedback(crate::gym::LIFT)); 2];
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        for now in [
            gun, fires, Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::THROWN, ..gun }, Now { group: t::group::THROWN, ..gun },
            Now { titles: lift, chute: true, ..walks },
            Now { titles: lift, gym: lifts, ..walks }, Now { titles: lift, hit: true, ..walks },
            car, Now { held_up: true, ..car }, Now { in_vehicle: false, ..car }, Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car), ..car },
            Now { titles: [Some(Trigger::Off); 2], ..walks }, Now { titles: [None; 2], ..walks },
        ] {
            assert_eq!(passed(&now), [None; 2], "{now:?}");
        }
        // The same resistance without a set is not that of an exercise.
        assert_eq!(passed(&Now { titles: lift, ..walks }), lift);
        // In a vehicle the title's other effects belong to its pedals, unless a scene has disabled the controls. Without
        // a weapon in hand a resistance on L2 is not that of aiming.
        let load = Some(Trigger::MultiFeedback([3, 3, 4, 4, 5, 5, 6, 6, 7, 7]));
        let lifter = Now { titles: [load; 2], ..car };
        assert_eq!(passed(&lifter), [None; 2]);
        assert_eq!(wanted(&lifter, Style::Enhanced, made()), [load.map(t::encode); 2]);
        assert_eq!(wanted(&Now { held_up: true, ..lifter }, Style::Enhanced, Options { strength: [t::Intensity::Weak; 3], ..made() }), [load.map(t::encode); 2]);
        assert_eq!(wanted(&Now { held_up: true, ..car }, Style::Enhanced, made()), [Some(FREE); 2]);
    }

    #[test]
    fn the_minigame_is_the_titles_alone() {
        let play = Now { titles: [None, Some(t::HOTWIRE)], group: t::group::RIFLE, ..Now::default() };
        for now in [play, Now { in_vehicle: true, ..play }, Now { in_vehicle: true, slow: true, launch: true, starting: Some(Start::Car), ..play }] {
            let all = Options { throttle: 1, slow_throttle: true, ..Options::default() };
            assert_eq!(wanted(&now, Style::Enhanced, all), [None, Some(t::encode(t::HOTWIRE))]);
        }
    }

    #[test]
    fn a_hard_start_buzzes() {
        let go = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, launch: true, ..Now::default() };
        assert_eq!(enhanced(go), [Some(t::encode(t::THROTTLE)), Some(t::encode(t::LAUNCH))]);
        let light = Options { slow_throttle: true, throttle: 0, ..Options::default() };
        let gentle = Now { launch: false, slow: true, ..go };
        assert_eq!(enhanced(Now { slow: true, ..go })[1], Some(t::encode(t::LAUNCH)));
        // The throttle resistance only while pulling away: on L2 as well, where that is the throttle in reverse.
        let pedal = Some(t::encode(t::THROTTLE));
        assert_eq!(wanted(&gentle, Style::Enhanced, light), [pedal, pedal]);
        assert_eq!(wanted(&gentle, Style::Enhanced, Options { reverse: false, ..light }), [Some(FREE), pedal]);
        assert_eq!(wanted(&Now { slow: false, ..gentle }, Style::Enhanced, light), [Some(FREE); 2], "it rolls fast");
        let brakes = Now { titles: [Some(BRAKE), Some(NOTCH)], ..gentle };
        assert_eq!(wanted(&brakes, Style::Enhanced, light)[0], wanted(&brakes, Style::Enhanced, Options::default())[0], "L2 is the brake");
        for kind in [Kind::Motorcycle, Kind::Bicycle, Kind::Boat, Kind::Plane, Kind::Helicopter] {
            for o in [light, Options { bike_throttle: 0, boat_throttle: 0, levers: 0, heli: [0; 2], ..light }] {
                let now = Now { kind, ..gentle };
                assert_eq!(wanted(&now, Style::Enhanced, o), wanted(&now, Style::Enhanced, Options { slow_throttle: false, ..o }), "a car's only: {kind:?}");
            }
        }
        assert_eq!(wanted(&gentle, Style::Enhanced, Options { throttle: 0, ..Options::default() })[1], Some(FREE), "off by default");
        let off = Options { launch: 0, throttle: 0, ..Options::default() };
        assert_eq!(wanted(&go, Style::Enhanced, off)[1], Some(FREE));
        assert!(enhanced(Now { starting: Some(Start::Car), ..go })[1] != Some(t::encode(t::LAUNCH)));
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
        // The vibrations only depend on their own options, not on the strength.
        let pulse = |bike_abs, strength| {
            let o = Options { bike_abs, strength, ..Options::default() };
            wanted(&Now { abs: true, rolls: Rolls::Forward, ..bike }, Style::Enhanced, o)[0].unwrap()
        };
        let levels = [0, 1, 2, 3].map(|n| pulse(n, [Strong; 3]));
        assert!(!t::shakes(&levels[0]) && levels[1..].iter().all(|b| b[0] == 0x26));
        assert!(levels[1] != levels[2] && levels[2] != levels[3]);
        assert_eq!(levels[3], pulse(3, [Weak; 3]));
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        let r2 = [1, 2, 3].map(|launch| wanted(&go, Style::Enhanced, Options { launch, ..Options::default() })[1].unwrap());
        assert!(r2.iter().all(|b| b[0] == 0x26) && r2[0] != r2[1] && r2[1] != r2[2]);
        // A motorcycle's brake lever is one step lighter than a car's pedal: its medium equals a car's light.
        assert_eq!([2, 3].map(|l| t::brake(BRAKE, t::bike_brake(l), 0)), [1, 2].map(|l| t::brake(BRAKE, l, 0)));
        assert!(matches!(t::brake(Trigger::Off, t::bike_brake(1), 0), Trigger::Slope { end_strength: 2, .. }), "light: lighter than any car's");
        // The brakes of cars and motorcycles are separate options.
        let none = Options { bike_brake: 0, ..Options::default() };
        assert_eq!([car, bike].map(|n| wanted(&n, Style::Enhanced, none)[0] == Some(FREE)), [false, true]);
        // No strength affects the minigame.
        let play = Now { titles: [None, Some(t::HOTWIRE)], ..car };
        assert_eq!(get(&play, [Weak; 3]), [None, Some(t::encode(t::HOTWIRE))]);
    }

    /// [`t::GAMES`]: the throttle keeps the title's own effect.
    #[test]
    fn the_gas_can_be_the_games_own() {
        let game = Some(t::encode(NOTCH));
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let bike = Now { kind: Kind::Motorcycle, ..car };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let o = Options { throttle: t::GAMES, bike_throttle: t::GAMES, strength: [strength; 3], ..made() };
            let get = |now: &Now| wanted(now, Style::Enhanced, o);
            assert_eq!([car, bike].map(|now| get(&now)[1]), [game; 2], "as it is, whatever the strength");
            // Where the title sends no effect for R2, there is none.
            for title in [None, Some(Trigger::Off)] {
                assert!([car, bike].iter().all(|&now| get(&Now { titles: [now.titles[0], title], ..now })[1].is_none_or(|b| b[0] == FREE[0])));
            }
            // In reverse L2 is like R2, in a car and on a jet ski.
            let back = |kind, jetski| get(&Now { titles: [Some(Trigger::Off), Some(NOTCH)], rolls: Rolls::Back, kind, jetski, ..car })[0];
            assert_eq!((back(Kind::Other, false), back(Kind::Motorcycle, true)), (game, game));
            // The notch of the limiter replaces it, as on a free pedal.
            for notch in [1, 2] {
                let with = |throttle| Options { throttle, bike_throttle: throttle, notch, bike_notch: notch, reverse_notch: notch, ..o };
                for now in [car, bike, Now { titles: [Some(Trigger::Off), Some(NOTCH)], rolls: Rolls::Back, ..car }] {
                    assert_eq!(wanted(&now, Style::Enhanced, with(t::GAMES)), wanted(&now, Style::Enhanced, with(0)), "{now:?}");
                }
            }
        }
        // A boat has a lever of its own.
        let boat = Now { kind: Kind::Boat, ..car };
        assert_eq!(wanted(&boat, Style::Enhanced, Options { throttle: t::GAMES, ..made() }), enhanced(boat));
    }

    /// The driver fires with the bumpers.
    #[test]
    fn the_throttle_stays_while_shooting() {
        let o = made();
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
        // The title sends no effect, as in the Dodo.
        let plane = Now { titles: [None; 2], in_vehicle: true, kind: Kind::Plane, ..Now::default() };
        for titles in [[None; 2], [Some(Trigger::Off); 2], [Some(BRAKE), Some(NOTCH)]] {
            assert_eq!(get(&Now { titles, ..plane }, o), [lever(1); 2]);
        }
        assert_eq!(get(&Now { kind: Kind::Helicopter, ..plane }, o), [lever(1); 2], "light since 0.2.5");
        assert_eq!(get(&Now { kind: Kind::Helicopter, ..plane }, Options { heli: [1, 3], levers: 0, ..o }), [lever(1), lever(3)]);
        assert_eq!(get(&plane, Options { levers: 0, ..o }), [Some(FREE); 2]);
        let takes_off = Now { launch: true, slow: true, ..plane };
        let [l2, r2] = get(&takes_off, o);
        assert!(l2 == lever(1) && r2 == Some(t::encode(t::take_off(1))));
        assert_eq!(get(&takes_off, Options { plane_engine: 0, ..o }), [lever(1); 2]);
        // The rotor of a helicopter, which is rougher. In the range in which these vibrations are used (for a plane
        // from 70% of the travel on, for a helicopter from a quarter on), every level is perceptible and differs from
        // the next one.
        let heli = Now { kind: Kind::Helicopter, ..takes_off };
        for (now, from) in [(takes_off, 7), (heli, 2)] {
            for zone in from..10 {
                let [light, normal, strong] = [1, 2, 3].map(|plane_engine| {
                    let b = get(&now, Options { plane_engine, ..o })[1].unwrap();
                    assert!(b[0] == 0x26 && u16::from_le_bytes([b[1], b[2]]) >> zone & 1 == 1, "{b:?}");
                    (u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> (3 * zone) & 7) + 1
                });
                assert!(2 <= light && light < normal && normal < strong, "zone {zone}: {light} {normal} {strong}");
            }
        }
        assert_eq!(get(&heli, o), [lever(1), Some(t::encode(t::rotor(1)))]);
        assert_eq!(get(&heli, Options { plane_engine: 0, ..o }), [lever(1); 2]);
        let starts = Now { air_start: true, ..takes_off };
        assert_eq!(get(&starts, o), [lever(1), Some(t::encode(t::START_PLANE))]);
        assert_eq!(get(&Now { kind: Kind::Helicopter, switch: true, ..starts }, o), [lever(1), Some(t::encode(t::START_SWITCH))]);
        assert_eq!(get(&starts, Options { air_start: false, ..o }), get(&takes_off, o));
        let gun = Now { titles: [Some(Trigger::Off), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], ..plane };
        assert_ne!(get(&gun, o)[1], lever(1), "a weapon's own");
        assert_eq!(get(&Now { paused: true, titles: [Some(Trigger::Off); 2], ..plane }, o), [Some(FREE); 2]);
    }

    /// A jet ski: the brake lever while it moves forward, the spring of the throttle on L2 in reverse.
    #[test]
    fn a_jet_ski_reverses_on_its_gas_spring() {
        let ski = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, kind: Kind::Motorcycle, jetski: true, ..Now::default() };
        let o = made();
        let grip = Some(t::encode(t::bike_throttle(o).unwrap()));
        assert_eq!(wanted(&Now { rolls: Rolls::Back, ..ski }, Style::Enhanced, o)[0], grip);
        let lever = wanted(&Now { rolls: Rolls::Forward, jetski: false, ..ski }, Style::Enhanced, o)[0];
        assert!(lever != Some(FREE) && lever != grip);
        assert_eq!(wanted(&Now { rolls: Rolls::Forward, ..ski }, Style::Enhanced, o)[0], lever, "forward: a motorcycle's brake lever");
        assert_eq!(wanted(&Now { rolls: Rolls::Back, jetski: false, ..ski }, Style::Enhanced, o)[0], Some(FREE), "a motorcycle pushed back");
    }

    #[test]
    fn the_kayak_and_the_inflatables_are_paddled_and_the_airboat_has_a_long_lever() {
        let boat = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, kind: Kind::Boat, ..Now::default() };
        let (canoe, float) = (Now { kayak: true, pulls: [0, 200], ..boat }, Now { inflatable: true, pulls: [0, 200], ..boat });
        // An option for each of them: light from half of the travel on, light, medium, firm, on both triggers. Off: the
        // title's own effect, whatever is configured for the levers of boats.
        let push = |position, strength| [Some(t::encode(Trigger::Feedback { position, strength })); 2];
        let levels = [push(5, 1), push(1, 1), push(1, 3), push(1, 5)];
        let plain = Options { rubber: 0, ..made() };
        let game = [BRAKE, NOTCH].map(|title| Some(t::encode(title)));
        assert_eq!([canoe, float].map(|now| wanted(&now, Style::Enhanced, plain)), [levels[0]; 2], "light from half by default");
        for (level, both) in (1..).zip(levels) {
            let (one, other) = (Options { kayak: level, inflatable: 0, ..plain }, Options { inflatable: level, kayak: 0, ..plain });
            assert_eq!((wanted(&canoe, Style::Enhanced, one), wanted(&float, Style::Enhanced, one)), (both, game));
            assert_eq!((wanted(&canoe, Style::Enhanced, other), wanted(&float, Style::Enhanced, other)), (game, both));
        }
        let off = Options { kayak: 0, inflatable: 0, ..made() };
        assert_eq!(wanted(&Now { titles: [None; 2], ..canoe }, Style::Enhanced, off), [None; 2]);
        // The vibration for inflatables: on R2 while it is held, otherwise R2 is free; L2 has the title's effect.
        let throb = |level, now: &Now| wanted(now, Style::Enhanced, Options { inflatable: level, ..made() });
        assert_eq!([5, 6].map(|level| throb(level, &float)), [2, 3].map(|n| [game[0], Some(t::encode(t::buzz(t::PADDLE, n)))]));
        assert_eq!(throb(5, &Now { pulls: [0; 2], ..float }), [game[0], Some(FREE)]);
        // The strokes of the paddle are added to that resistance, and to none if the option for it is off.
        let stroke = Now { craft: [None, Some(crate::craft::Over::Beat(0, 5))], titles: [None; 2], ..canoe };
        let steps = |kayak| { let [l2, r2] = wanted(&stroke, Style::Enhanced, Options { kayak, ..made() }); (l2, r2.map(|b| t::strengths(&b))) };
        assert_eq!(steps(1), (levels[0][0], Some([0, 5, 5, 5, 5, 7, 7, 7, 7, 7])));
        assert_eq!(steps(0), (None, Some([0, 5, 5, 5, 5, 5, 5, 5, 5, 5])));
        // A weapon there: the same as in any boat.
        let gun = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let armed = Now { titles: [Some(AIM), Some(gun)], ..boat };
        // Also between two shots, when the title removes the pull on R2 while L2 aims.
        let between = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::SHOTGUN, pulls: [255, 200], ..boat };
        for (now, as_boat) in [armed, between].into_iter().flat_map(|now| [(Now { kayak: true, craft: stroke.craft, ..now }, Now { craft: [None; 2], ..now }), (Now { inflatable: true, ..now }, now)]) {
            assert_eq!(wanted(&now, Style::Enhanced, Options { kayak: 4, inflatable: 5, ..made() }), enhanced(as_boat));
        }
        // Without a gun in hand such an effect on L2 belongs to the kayak itself: the option replaces it.
        assert_eq!(enhanced(Now { titles: [Some(AIM), Some(Trigger::Off)], ..canoe }), levels[0]);
        let o = made();
        let r2 = wanted(&Now { airboat: true, ..boat }, Style::Enhanced, o)[1];
        assert_eq!(r2, Some(t::encode(t::long_lever(o.boat_throttle).unwrap())));
        assert_ne!(r2, wanted(&boat, Style::Enhanced, o)[1]);
        assert_eq!(t::long_lever(0), None);
    }

    /// The air in an inflatable is on R2 only, over each of the resistances and also over the title's own effect, but not
    /// in place of the vibration, with a gun, or in the pause menu.
    #[test]
    fn an_inflatable_has_air_in_r2() {
        let float = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, kind: Kind::Boat, inflatable: true, pulls: [0, 200], air: 3, ..Now::default() };
        let get = |now: &Now, inflatable: u8, rubber: u8| wanted(now, Style::Enhanced, Options { inflatable, rubber, ..made() });
        for level in 0..=4 {
            let [l2, r2] = get(&float, level, 2);
            assert_eq!((l2, r2), (get(&float, level, 0)[0], Some(crate::float::rubber(t::paddle(level), 2, 3))), "{level}");
            assert_ne!(r2, get(&Now { air: 0, ..float }, level, 2)[1], "{level}");
        }
        assert_eq!([5, 6].map(|level| get(&float, level, 2)), [5, 6].map(|level| get(&float, level, 0)));
        assert_ne!(enhanced(float), wanted(&float, Style::Enhanced, Options { rubber: 0, ..made() }), "on by default");
        let gun = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let armed = Now { titles: [Some(AIM), Some(gun)], ..float };
        let paused = Now { paused: true, titles: [Some(Trigger::Off); 2], ..float };
        for now in [armed, paused, Now { inflatable: false, kayak: true, ..float }, Now { in_vehicle: false, ..float }] {
            assert_eq!(get(&now, 1, 3), get(&now, 1, 0));
        }
    }

    #[test]
    fn boats_have_a_lever_and_no_brake() {
        let boat = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, kind: Kind::Boat, ..Now::default() };
        let get = |now: &Now, o| wanted(now, Style::Enhanced, o);
        assert_eq!(Options::default().boat_engine, 0, "off since 0.2.5");
        let o = Options { throttle: 1, slow_throttle: true, boat_engine: 2, ..Options::default() };
        let lever = Some(t::encode(Trigger::Feedback { position: 5, strength: 1 }));
        assert_eq!(t::boat_lever(1), Some(Trigger::Feedback { position: 1, strength: 1 }), "light");
        assert_eq!(t::boat_lever(3), Some(Trigger::Feedback { position: 1, strength: 2 }), "medium");
        // The lever on both triggers, by default light from half of the travel on: ahead on R2, astern on L2.
        for titles in [boat.titles, [Some(Trigger::Off); 2], [None; 2]] {
            let [l2, r2] = get(&Now { titles, slow: true, ..boat }, o);
            assert!(l2 == lever && r2 == lever, "{titles:?}");
        }
        let off = Options { boat_throttle: 0, boat_engine: 0, ..o };
        assert_eq!(get(&Now { launch: true, ..boat }, off), [Some(FREE); 2]);
        // Paddled by hand: no engine, and no lever.
        for now in [Now { inflatable: true, ..boat }, Now { kayak: true, ..boat }] {
            assert_eq!(get(&Now { launch: true, ..now }, Options { boat_throttle: 3, ..o }), get(&now, o));
        }
        let go = Now { launch: true, ..boat };
        assert_eq!(get(&go, Options { launch: 0, ..o })[1], Some(t::encode(t::BOAT_ENGINE)), "not the car's option");
        assert_eq!(get(&go, Options { boat_engine: 0, ..o })[1], lever);
        // Firing from the boat, and starting it.
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::PISTOL, ..boat };
        assert_eq!(get(&gun, o), [Some(t::encode(t::aim_of(gun.group))), Some(t::encode(t::weapon_profile(gun.group).unwrap().r2))]);
        assert_eq!(get(&Now { starting: Some(Start::Car), ..go }, o), [Some(t::encode(t::START_CAR)); 2]);
    }

    #[test]
    fn hands_are_held_softly() {
        let get = |now: Now, o: Options| wanted(&now, Style::Enhanced, o)[1];
        let o = Options::default();
        let held = Now { titles: [Some(Trigger::Off); 2], hands: true, pulls: [0, 255], ..Now::default() };
        let all = [1, 2, 3, 4, 5, 6].map(|hands| get(held, Options { hands, ..o }));
        assert_eq!((get(held, o), all[3]), (all[0], Some(t::encode(t::FROM_HALF))), "from 90% by default");
        assert_eq!([all[0], all[2]], [9, 7].map(|position| Some(t::encode(Trigger::Feedback { position, strength: 1 }))));
        assert!((0..6).all(|i| !all[..i].contains(&all[i])));
        assert_eq!(get(Now { beat: true, ..held }, o), get(held, o), "no heartbeat by default");
        let beats = [1, 2, 3].map(|hands_beat| get(Now { beat: true, ..held }, Options { hands_beat, ..o }));
        assert!(beats[0] != beats[1] && beats[1] != beats[2] && !beats.contains(&get(held, o)));
        assert_eq!(get(held, Options { hands_beat: 2, ..o }), get(held, o), "between two beats");
        assert_eq!(get(held, Options { hands: 0, hands_beat: 2, ..o }), Some(FREE));
        let none = Now { hands: false, ..held };
        assert_eq!(get(held, Options { hands: 0, ..o }), get(none, o), "off: as without it");
        let car = Now { in_vehicle: true, ..held };
        assert_eq!(get(car, o), get(Now { hands: false, ..car }, o));
        // The other character next to the player at the pump or in the gym, or an effect of the title's own:
        // that effect is applied, as it is without the other character.
        let lift = Trigger::MultiFeedback(crate::gym::LIFT);
        let set = crate::gym::Lifting { kind: crate::gym::Kind::Lift, level: 3, height: 0, struggle: false, tremble: false, gives_way: 0 };
        for with in [
            Now { nozzle: Some(t::Nozzle::Lever), ..held },
            Now { nozzle: Some(t::Nozzle::Knocks), ..held },
            Now { gym: Some(set), titles: [Some(lift); 2], ..held },
            Now { gym: Some(crate::gym::Lifting { struggle: true, ..set }), titles: [Some(lift); 2], ..held },
            Now { titles: [Some(Trigger::Off), Some(Trigger::Feedback { position: 3, strength: 4 })], ..held },
        ] {
            for refuel in [o.refuel, 0] {
                let both = |hands| wanted(&Now { hands, ..with }, Style::Enhanced, Options { hands_beat: 2, refuel, ..o });
                assert_eq!(both(true), both(false), "{with:?}");
                assert_ne!(both(true)[1], get(held, o), "{with:?}");
            }
        }
    }

    /// The nozzle at the pump on R2: a lever that is free at first and firmer towards the end, the same at each position of
    /// the finger, whether the fuel flows or not. As the valve closes there is no resistance, then one push, and then R2 is
    /// free. L2 is not affected.
    #[test]
    fn the_nozzle_is_a_lever_that_gives_way_when_the_tank_is_full() {
        use t::Nozzle::{GivesWay, Knocks, Lever};
        let o = made();
        let pump = Now { titles: [Some(Trigger::Off); 2], pulls: [0, 240], ..Now::default() };
        let r2 = |now: Now, refuel: u8| wanted(&now, Style::Enhanced, Options { refuel, ..o })[1];
        assert_eq!(o.refuel, 2);
        let mut last = [0; 10];
        for level in 1..=3 {
            let lever = r2(Now { nozzle: Some(Lever), ..pump }, level).unwrap();
            let zones = t::strengths(&lever);
            assert!(zones[..2] == [0; 2] && zones[2] >= 1 && zones[2..].is_sorted() && (1..=2).contains(&(zones[9] - zones[2])), "{level}: {zones:?}");
            assert!(zones[2..].iter().zip(&last[2..]).all(|(now, last)| now > last) && zones[9] <= 5, "{level}: {zones:?} after {last:?}");
            // The motors of the triggers keep their full power, and with them the actuators in the grips.
            assert!(!t::shakes(&lever) && t::settle([Some(FREE), Some(lever)], true) == ([Some(FREE), Some(lever)], 0));
            assert!([0, 60, 255].iter().all(|&pull| r2(Now { nozzle: Some(Lever), pulls: [0, pull], ..pump }, level) == Some(lever)));
            let knock = r2(Now { nozzle: Some(Knocks), ..pump }, level).unwrap();
            assert_eq!((r2(Now { nozzle: Some(GivesWay), ..pump }, level), t::shakes(&knock)), (Some(FREE), false));
            assert!(t::strengths(&knock).iter().all(|&s| s > zones[9] || s == 8), "{level}: {knock:?}");
            last = zones;
        }
        assert_eq!(last[9], 5);
        assert_eq!(t::strengths(&r2(Now { nozzle: Some(Lever), ..pump }, 2).unwrap()), [0, 0, 2, 2, 2, 2, 3, 3, 3, 3]);
        for nozzle in [Lever, GivesWay, Knocks] {
            let at = Now { nozzle: Some(nozzle), ..pump };
            assert_eq!(wanted(&at, Style::Enhanced, o)[0], wanted(&pump, Style::Enhanced, o)[0]);
            // Off: as without the pump. The menu of the station opens while the player still sits in the car, within the scene:
            // both triggers are free then.
            assert_eq!(wanted(&at, Style::Enhanced, Options { refuel: 0, ..o }), wanted(&pump, Style::Enhanced, Options { refuel: 0, ..o }));
            assert_eq!(wanted(&Now { held_up: true, ..at }, Style::Enhanced, o), [Some(FREE); 2]);
            let drives = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], ..at };
            assert_eq!(wanted(&drives, Style::Enhanced, o), wanted(&Now { nozzle: None, ..drives }, Style::Enhanced, o));
        }
    }

    /// The lines of a parachute: the left one on L2, the right one on R2, with a resistance that increases along the
    /// travel.
    #[test]
    fn a_parachute_has_two_lines() {
        let o = Options::default();
        let hangs = Now { titles: [Some(Trigger::Off); 2], chute: true, ..Now::default() };
        let get = |now: Now, o| wanted(&now, Style::Enhanced, o);
        assert_eq!(get(hangs, o), [Some(t::encode(t::FROM_HALF)); 2], "light from half by default");
        let o = Options { chute: 2, ..o };
        let lines = [2, 3, 4].map(|chute| get(hangs, Options { chute, ..o }));
        let force = |b: Bytes, zone: usize| if u16::from_le_bytes([b[1], b[2]]) >> zone & 1 == 0 { 0 } else { (u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> (3 * zone) & 7) + 1 };
        for (line, end) in lines.iter().zip([3, 6, 8]) {
            let b = line[0].unwrap();
            assert_eq!((line[0], b[0], force(b, 0), force(b, 1), force(b, 9)), (line[1], 0x21, 0, 0, end), "both alike, a little slack first");
            assert!((2..9).all(|z| force(b, z) <= force(b, z + 1)));
        }
        // The levels differ from the first zone with a resistance on, and by two of 8 or more from half of the travel
        // on.
        let at = |i: usize, zone| force(lines[i][0].unwrap(), zone);
        assert!((2..10).all(|z| at(0, z) < at(1, z) && at(1, z) < at(2, z)) && (5..10).all(|z| at(0, z) + 2 <= at(1, z) && at(1, z) + 2 <= at(2, z)), "{lines:?}");
        let jolts = [0, 1, 2, 3].map(|chute_jolt| get(Now { opens: true, ..hangs }, Options { chute_jolt, ..o }));
        assert_eq!((jolts[0], jolts[2]), (lines[0], [Some(t::encode(t::canopy(2))); 2]));
        assert!(jolts[1] != jolts[2] && jolts[2] != jolts[3] && jolts[1][0].unwrap()[0] == 0x26);
        // Regardless of the weapon in hand and of the strength configured for weapons.
        let gun = Now { titles: [None, Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, ..hangs };
        assert_eq!(get(gun, Options { strength: [t::Intensity::Weak; 3], ..o }), lines[0]);
        // Not in the pause menu, not in a vehicle and not if switched off. L1 does not open the weapon wheel there.
        let free = [Some(FREE); 2];
        assert_eq!(get(Now { wheel: true, ..hangs }, o), lines[0]);
        assert_eq!(get(Now { paused: true, opens: true, ..hangs }, o), free);
        assert_eq!(get(Now { opens: true, ..hangs }, Options { chute: 0, chute_jolt: 0, ..o }), free);
        assert_eq!(get(hangs, Options { chute: 0, ..o }), free);
        let asked = Now { titles: [Some(Trigger::Feedback { position: 2, strength: 4 }); 2], ..hangs };
        assert_eq!(get(asked, Options { chute: 0, ..o }), free, "switched off, whatever the title requests");
        assert_eq!(get(Now { group: t::group::SMG, ..asked }, Options { chute: 0, ..o }), free);
        assert_eq!(get(asked, o), lines[0]);
        let car = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], ..Now::default() };
        assert_eq!(get(Now { chute: true, opens: true, ..car }, o), get(car, o));
        assert_eq!(wanted(&hangs, Style::Off, o), free);
        assert_eq!(wanted(&hangs, Style::Game, o), [None; 2]);
    }

    /// The sticky bomb: R2 is a button, with a click when it is pressed and a resistance while it is held.
    #[test]
    fn the_sticky_bomb_is_a_button() {
        let bomb = Now { titles: [Some(Trigger::Off); 2], group: t::group::THROWN, hash: t::STICKY, ..Now::default() };
        let (up, down) = (enhanced(bomb), enhanced(Now { armed: true, ..bomb }));
        assert_eq!((up[1], down[1]), (Some(t::encode(t::sticky_r2(false))), Some(t::encode(t::sticky_r2(true)))));
        assert!(up[1] != down[1] && up[0] == down[0] && down[1] != Some(FREE));
        assert_eq!(wanted(&bomb, Style::Enhanced, Options { sticky: false, ..made() })[1], Some(FREE));
        assert_eq!(enhanced(Now { paused: true, armed: true, ..bomb }), [Some(FREE); 2]);
        assert_eq!(enhanced(Now { armed: true, wheel: true, ..bomb })[1], Some(FREE));
        // Pressed from the click on, until R2 is almost released.
        let mut held = false;
        let steps = [0, 200, 239, 250, 150, 40, 20, 200].map(|pull| { held = t::sticky_held(held, pull); held });
        assert_eq!(steps, [false, false, false, true, true, true, false, false]);
    }

    /// In the pause menu, where L2 and R2 zoom the map, both triggers are free, also with a grenade in hand and in a
    /// vehicle. If the title still requests an effect, it has only stalled, and nothing changes.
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
        assert_eq!(get(Some(Shake::Snip), Options { line_cut: false, ..o }), hold);
        assert_eq!(get(Some(Shake::Snip), o), [hold[0], Some(t::encode(t::SNIP))]);
        assert!([Shake::Nibble, Shake::Bite, Shake::Snip].iter().all(|&shake| get(Some(shake), o)[0] == hold[0]), "nothing vibrates in L2");
    }

    #[test]
    fn the_gym_has_its_own_options() {
        use crate::gym::{Kind as K, LIFT, Lifting, growing};
        let title = Trigger::MultiFeedback(LIFT);
        let get = |kind, level, o| {
            let titles = [Some(if kind == K::Kettlebell { Trigger::Off } else { title }); 2];
            wanted(&Now { titles, gym: Some(Lifting { kind, level, height: 1, struggle: false, tremble: false, gives_way: 0 }), ..Now::default() }, Style::Enhanced, o)
        };
        let o = Options { gym_strength: t::Intensity::Strong, ..Options::default() };
        let hard = Lifting { kind: K::Lift, level: 12, height: 0, struggle: false, tremble: false, gives_way: 0 };
        assert_eq!(get(K::Lift, 0, o), [Some(t::encode(title)); 2], "starts as the title's");
        assert_eq!(Options::default().gym_strength, t::Intensity::Medium, "by default");
        // Off: free, except for the vibrations and jolts.
        let off = Options { gym_strength: t::Intensity::Off, ..Options::default() };
        for kind in [K::Lift, K::Kettlebell] {
            assert_eq!(get(kind, 12, off), [Some(FREE); 2]);
            assert_eq!(get(kind, 12, Options { gym: 1, ..off }), [Some(FREE); 2]);
            let tired = Now { titles: [Some(title); 2], gym: Some(Lifting { kind, level: 12, height: 1, struggle: true, tremble: false, gives_way: 0 }), ..Now::default() };
            assert_eq!(wanted(&tired, Style::Enhanced, off), wanted(&tired, Style::Enhanced, o));
        }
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
        let empty = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::SHOTGUN, empty: true, ..Now::default() };
        let click = Some(t::encode(t::EMPTY));
        let with = |empty_click| wanted(&empty, Style::Enhanced, Options { empty_click, ..Options::default() })[1];
        assert_eq!([with(false), with(true)], [Some(FREE), click]);
        assert_eq!(enhanced(empty), [Some(t::encode(t::aim_of(empty.group))), click]);
        assert!(enhanced(Now { empty: false, ..empty })[1] == Some(FREE));
        assert!(enhanced(Now { group: t::group::MELEE, ..empty })[1] == Some(FREE), "no gun");
        assert!(enhanced(Now { in_vehicle: true, ..empty })[1] != click);
        assert_eq!(enhanced(Now { wheel: true, ..empty }), [Some(FREE); 2]);
        let loaded = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], ..empty };
        assert!(enhanced(loaded)[1] != click);
    }

    /// The light level of every vibration is perceptible and differs from the normal one. An amplitude of 1 of 8 is not
    /// perceptible (pull-ups).
    #[test]
    fn light_can_be_felt_and_is_not_normal() {
        use crate::fishing::{Fishing, STRIKE, Shake};
        use crate::gym::{Kind as K, Lifting};
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, revs: true, pulls: [0, 255], ..Now::default() };
        let set = Lifting { kind: K::Lift, level: 6, height: 1, struggle: false, tremble: false, gives_way: 0 };
        let gym = |set| Now { titles: [Some(Trigger::Off); 2], gym: Some(set), ..Now::default() };
        let fish = |shake| Now { titles: [Some(Trigger::Off), Some(STRIKE)], fishing: Some(Fishing { hold: [Trigger::Off, STRIKE], shake: Some(shake) }), ..Now::default() };
        // The amplitude at the end of the travel, and the frequency.
        let felt = |now: &Now, slot: usize, level: u8| {
            let o = Options { burnout: level, landing: level, boat_engine: level, gym_buzz: level, gym_hit: level, bite: level, ..Options::default() };
            let b = wanted(now, Style::Enhanced, o)[slot].unwrap();
            assert!(b[0] == 0x26 && b[2] & 2 != 0, "{b:?}");
            ((u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> 27 & 7) + 1, b[9])
        };
        for (what, now, slot, light, normal) in [
            ("burnout", Now { burnout: true, ..car }, 1, (2, 18), (3, 28)),
            ("a landing", Now { landed: true, ..car }, 1, (3, 9), (4, 9)),
            ("a boat's engine", Now { launch: true, kind: Kind::Boat, ..car }, 1, (2, 14), (2, 22)),
            ("too heavy", gym(Lifting { struggle: true, ..set }), 0, (2, 20), (3, 30)),
            ("nothing left", gym(Lifting { gives_way: 2, ..set }), 0, (3, 12), (5, 12)),
            ("tired", gym(Lifting { tremble: true, ..set }), 0, (2, 13), (2, 20)),
            ("the bar", Now { titles: [Some(Trigger::Off); 2], hit: true, ..Now::default() }, 0, (4, 14), (7, 14)),
            ("a nibble", fish(Shake::Nibble), 1, (2, 20), (2, 20)),
            ("a bite", fish(Shake::Bite), 1, (4, 12), (7, 12)),
        ] {
            let all = [1, 2, 3].map(|level| felt(&now, slot, level));
            assert_eq!((all[0], all[1]), (light, normal), "{what}");
            assert!(all[0].0 >= 2 && all[1].0 < all[2].0 && (all[0] != all[1] || what == "a nibble"), "{what}: {all:?}");
        }
        // In no zone is the light level stronger than the normal one, or zero where that is not.
        for effect in [t::BURNOUT, t::STRUGGLE, t::JERK, t::TREMBLE, t::HIT, t::BITE, t::NIBBLE, t::BOAT_ENGINE] {
            let zones = |level| if let Trigger::MultiVibration { amplitudes, .. } = t::buzz(effect, level) { amplitudes } else { unreachable!() };
            assert!(zones(1).iter().zip(zones(2)).all(|(&l, n)| l <= n && (l > 0) == (n > 0) && (n < 2 || l >= 2)), "{effect:?}");
        }
    }

    /// The effect sequence of a gun (magic.rs) is applied unscaled, whatever strength is configured, and replaces the
    /// wall, the vibration and the push of a round. The clicks of a reload remain where it leaves a trigger free. It is
    /// not applied while the weapon wheel is open, and only on foot.
    #[test]
    fn the_effect_sequence_of_a_gun_replaces_its_other_effects() {
        let wall = Trigger::MultiFeedback([0, 0, 1, 1, 1, 5, 5, 0, 0, 0]);
        let kick = Trigger::Feedback { position: 0, strength: 7 };
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::PISTOL, kick: true, pulls: [255, 0], ..Now::default() };
        let tells = |on, now: Now| Now { tale: crate::magic::Tale { on, ..Default::default() }, ..now };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let o = Options { strength: [strength; 3], bursts: t::KICKS, reload: 2, ..made() };
            let without = wanted(&gun, Style::Enhanced, o);
            let click = t::Knock { hard: 5, hz: 9 };
            for now in [gun, Now { knocks: [Some(click); 2], ..gun }, Now { fires: true, rate: Some(15), ..gun }] {
                assert_eq!(wanted(&tells([None, Some(wall)], now), Style::Enhanced, o)[1], Some(t::encode(wall)), "{strength:?}");
                let free = now.knocks[1].map_or(FREE, |_| t::encode(click.under_a_finger(0).unwrap()));
                assert_eq!(wanted(&tells([Some(kick), Some(Trigger::Off)], now), Style::Enhanced, o), [Some(t::encode(kick)), Some(free)], "{strength:?}");
            }
            assert_eq!(wanted(&tells([None, Some(wall)], gun), Style::Enhanced, o)[0], without[0], "L2 as it is");
            assert_eq!(wanted(&tells([Some(kick), Some(wall)], Now { wheel: true, ..gun }), Style::Enhanced, o), [Some(FREE); 2]);
            for now in [Now { in_vehicle: true, ..gun }, Now { paused: true, titles: [Some(Trigger::Off); 2], ..gun }, Now { chute: true, ..gun }] {
                assert_eq!(wanted(&tells([Some(kick), Some(wall)], now), Style::Enhanced, o), wanted(&now, Style::Enhanced, o));
            }
            assert_eq!(wanted(&tells([Some(kick), Some(wall)], gun), Style::Enhanced, Options { guns: false, ..o }), [None; 2]);
        }
    }

    /// The barrel in the supporting hand is felt on L2 at the strength of its own options, together with the pulses of the gun's sequence.
    /// R2 keeps its wall.
    #[test]
    fn the_barrel_is_felt_on_l2_only() {
        let push = |strength| Trigger::Feedback { position: 5, strength };
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::RIFLE, pulls: [255, 0], ..Now::default() };
        let hand = |on: Option<Trigger>, now: Now| Now { barrel: crate::barrel::Hand { on }, ..now };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let o = Options { strength: [strength; 3], ..made() };
            let without = wanted(&gun, Style::Enhanced, o);
            assert_eq!(wanted(&hand(Some(push(4)), gun), Style::Enhanced, o), [Some(t::encode(push(4))), without[1]]);
            let beat = Now { tale: crate::magic::Tale { on: [Some(Trigger::Feedback { position: 8, strength: 3 }), None], ..Default::default() }, ..gun };
            assert_eq!(wanted(&hand(Some(push(4)), beat), Style::Enhanced, o)[0], Some(t::encode(push(6))));
            for now in [gun, beat] {
                assert_eq!(wanted(&hand(None, now), Style::Enhanced, o), wanted(&now, Style::Enhanced, o));
                assert_eq!(wanted(&hand(Some(push(4)), Now { wheel: true, ..now }), Style::Enhanced, o), [Some(FREE); 2]);
            }
        }
    }

    /// Without an effect sequence, the last rounds of a magazine make the wall lighter, a new magazine makes it
    /// heavier, and a silencer halves the push of a round. This applies to every kind of wall and changes nothing else.
    #[test]
    fn magazine_and_silencer_change_the_effects_of_a_gun_without_a_sequence() {
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 6 })], group: t::group::PISTOL, ..Now::default() };
        let tale = |pull, quiet| crate::magic::Tale { pull, quiet, ..Default::default() };
        for weapons in 1..=t::AT_THE_SHOT {
            let o = Options { weapons, bursts: t::KICKS, ..made() };
            let r2 = |now: Now| t::strengths(&wanted(&now, Style::Enhanced, o)[1].unwrap());
            let most = |now: Now| r2(now).into_iter().max().unwrap();
            let is = r2(gun);
            assert_eq!([r2(Now { tale: tale(0, true), ..gun }), r2(Now { tale: tale(100, false), ..gun })], [is; 2]);
            let [light, heavy] = [45, 150].map(|pull| Now { tale: tale(pull, false), ..gun });
            assert!(most(light) < most(gun) && most(gun) < most(heavy), "{weapons}: {is:?}");
            assert!(r2(light).iter().zip(is).zip(r2(heavy)).all(|((l, s), h)| (*l > 0) == (s > 0) && (h > 0) == (s > 0)), "in the same place");
            let kick = Now { kick: true, ..gun };
            assert_eq!([most(kick), most(Now { tale: tale(45, true), ..kick })], [4, 2]);
        }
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

    /// A drowned engine leaves both pedals free, unless the vehicle's triggers are the title's own or the pause menu zooms with them. The
    /// gun of a passenger keeps its wall.
    #[test]
    fn the_pedals_of_a_drowned_car_are_free() {
        let brake = Trigger::MultiFeedback([0, 0, 0, 0, 0, 2, 2, 2, 1, 1]);
        let gas = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        for kind in [Kind::Other, Kind::Motorcycle] {
            let car = Now { in_vehicle: true, kind, titles: [Some(brake), Some(gas)], rolls: Rolls::Forward, pulls: [255, 255], ..Now::default() };
            let (dry, sunk) = (wanted(&car, Style::Enhanced, Options::default()), wanted(&Now { sunk: true, ..car }, Style::Enhanced, Options::default()));
            assert!(dry[0].is_some_and(|b| b != FREE), "{dry:?}");
            assert_eq!(sunk, [Some(FREE); 2]);
            let theirs = Options { vehicles: [1; 4], ..Options::default() };
            assert_eq!(wanted(&Now { sunk: true, ..car }, Style::Enhanced, theirs), wanted(&car, Style::Enhanced, theirs));
            let paused = Now { paused: true, ..car };
            assert_eq!(wanted(&Now { sunk: true, ..paused }, Style::Enhanced, Options::default()), wanted(&paused, Style::Enhanced, Options::default()));
        }
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, in_vehicle: true, pulls: [255, 120], ..Now::default() };
        let (dry, sunk) = (wanted(&gun, Style::Enhanced, Options::default()), wanted(&Now { sunk: true, ..gun }, Style::Enhanced, Options::default()));
        assert!(sunk == dry && sunk.iter().all(|e| e.is_some_and(|b| b != FREE)), "{sunk:?}");
    }
}
