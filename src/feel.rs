//! What the triggers are to feel like now: the Enhanced style of the VODKA
//! pull request #2443 (`enhance` in its `playstation.rs`), from the title's own
//! effects, the weapon in hand, the vehicle and the menu's options.

use crate::ride::{Kind, Rolls};
use crate::trigger::{self as t, Options, Style, Trigger};

/// How long a kickdown's tap lasts.
const KICK_MS: u64 = 120;

/// R2 against the speed limiter's notch: where it was, and when it was last
/// pushed past it.
#[derive(Default)]
pub(crate) struct Kick {
    seen: bool,
    above: bool,
    at: Option<u64>,
}

impl Kick {
    /// R2 at `pull` (0 to 255) at `ms`, with the notch in `zone` (`None`: no
    /// notch, not in a car): whether the kickdown's tap is on.
    pub(crate) fn step(&mut self, pull: u8, zone: Option<u8>, ms: u64) -> bool {
        let Some(zone) = zone else {
            *self = Kick::default();
            return false;
        };
        let pull = u32::from(pull) * 100 / 255;
        // Past the notch's zone; with it at 90%, nearly to the end.
        let past = pull >= (u32::from(zone) * 10 + 13).min(97);
        // Getting in with R2 down already is no kickdown.
        if !self.seen {
            (self.seen, self.above) = (true, past);
            return false;
        }
        if past && !self.above {
            self.above = true;
            self.at = Some(ms);
        } else if pull < u32::from(zone) * 10 {
            self.above = false;
        }
        // Another thread may have stepped with a newer time: no age, not a huge one.
        self.at.is_some_and(|at| ms.saturating_sub(at) < KICK_MS)
    }
}

pub(crate) static KICK: std::sync::Mutex<Kick> = std::sync::Mutex::new(Kick { seen: false, above: false, at: None });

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
    /// A car's or a motorcycle's wheel is about to lock (see abs.rs).
    pub abs: bool,
    /// L1, which holds the weapon wheel open.
    pub wheel: bool,
    /// Nothing left at all: the title has let R2 go while L2 aims, and no
    /// rounds are carried or being loaded.
    pub empty: bool,
    pub starting: Option<Start>,
    /// A plane or a helicopter waits for R2 to start it.
    pub air_start: bool,
    /// By a switch, not a lever.
    pub switch: bool,
    /// R2 has just been pushed past the speed limiter's notch.
    pub kickdown: bool,
    /// A heavy vehicle: a truck, a bus, a tank...
    pub heavy: bool,
    /// Its wheels spin where it stands.
    pub burnout: bool,
    /// Off the ground for a while, and just come down.
    pub airborne: bool,
    pub landed: bool,
    /// How far L2 and R2 are pressed (0 to 255).
    pub pulls: [u8; 2],
    /// A damaged engine coughs now; the engine at its limit at full gas.
    pub cough: bool,
    pub limit: bool,
    /// The vehicle is being refuelled: the pump nozzle is in the player's hand.
    pub refuel: bool,
    /// The tank has just filled up: the nozzle shuts off.
    pub shut_off: bool,
    /// The vehicle stands and the title has taken the controls away (a menu, a scene).
    pub held_up: bool,
    /// A gear change in progress: its phase, and whether it went up.
    pub shift: Option<(crate::ride::Phase, bool)>,
    /// Pulling away hard with L2, backwards (a fast car).
    pub launch_back: bool,
    /// The engine held at its redline with the gas down, and whether that gas is L2
    /// (reversing).
    pub rev_limit: bool,
    pub rev_back: bool,
    /// The engine's own revolutions are read: the rev limiter, where chosen, takes
    /// the place of the buzz for pulling away hard.
    pub revs: bool,
    /// An automatic weapon the title sends no burst for fires now (the K17).
    pub fires: bool,
    /// The sticky bomb's button is held down.
    pub armed: bool,
    /// How many rounds a second the weapon in hand fires while R2 is held, where known.
    pub rate: Option<u8>,
    /// It has stopped although R2 is held: another mod has it fire in bursts, or once per pull.
    pub still: bool,
    /// How fast the gun in hand fires in slow motion, in percent of its pace (0: not known, as 100).
    pub pace: u8,
    /// The player is loading: a speargun's band pulled back.
    pub loading: bool,
    /// In the kayak (paddled by hand), in the airboat (one long lever).
    pub kayak: bool,
    pub airboat: bool,
    /// In an inflatable, paddled by hand.
    pub inflatable: bool,
    /// A jet ski, ridden as a motorcycle: backwards (or standing) L2 is its throttle.
    pub jetski: bool,
    /// Among the bicycles, but with a motor: an electric scooter.
    pub scooter: bool,
    /// How far a bicycle is on its way: 0 as it sets off, to 3 once it rolls.
    pub rolling: u8,
    /// Under a parachute: L2 and R2 pull its lines; it has just caught the air.
    pub chute: bool,
    pub opens: bool,
    /// R2 is used for holding hands (see hands.rs): side by side, player's hands empty; a heartbeat occurs now.
    pub hands: bool,
    pub beat: bool,
}

/// What the triggers are to be: as [`made_for`] says, but in a vehicle whose kind is left to the layer or is to have them
/// free, that. A gun fired from it stays a gun's, and what is no pedal goes on: fishing from a boat, the pause menu, the
/// minigame that starts a car.
pub(crate) fn wanted(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    let is = made_for(now, style, options);
    let whose = options.vehicles[match now.kind {
        _ if now.kayak || now.inflatable => 2,
        Kind::Other => 0,
        Kind::Motorcycle | Kind::Bicycle => 1,
        Kind::Boat => 2,
        Kind::Plane | Kind::Helicopter => 3,
    }];
    let drives = now.in_vehicle || now.titles[0].is_some_and(t::is_vehicle_brake);
    if style != Style::Enhanced || whose >= 2 || !drives || now.paused || now.fishing.is_some() || now.titles[1] == Some(t::HOTWIRE) {
        return is;
    }
    let starts = now.starting.is_some() || now.titles.contains(&Some(t::STARTING));
    let aims = t::weapon_profile(now.group).is_some() && now.titles[0].is_some_and(|e| matches!(e, Trigger::MultiFeedback(_)) && !t::is_vehicle_brake(e));
    let shoots = matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    let rest = (whose == 0).then_some(FREE);
    [if aims && !starts { is[0] } else { rest }, if shoots && !starts { is[1] } else { rest }]
}

/// L2's and R2's bytes; `None` leaves that trigger to the layer.
fn made_for(now: &Now, style: Style, options: Options) -> [Option<Bytes>; 2] {
    match style {
        Style::Game => return [None; 2],
        Style::Off => return [Some(FREE); 2],
        Style::Enhanced => {}
    }
    // Craft paddled by hand: each has its own option; off keeps the game's behaviour (the game's own
    // effects, as the layer may send none). A resistance on both triggers; or, in the inflatables, R2
    // pulses while held, as the water is pushed. Not with a gun that is aimed or firing, nor in the
    // pause menu (the triggers are free there).
    let aims = t::weapon_profile(now.group).is_some() && now.titles[0].is_some_and(|e| matches!(e, Trigger::MultiFeedback(_)) && !t::is_vehicle_brake(e));
    let paddled = now.in_vehicle && !now.paused && !aims && !matches!(now.titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
    if paddled && (now.kayak || now.inflatable) {
        let own = now.titles.map(|title| title.map(t::encode));
        return match if now.kayak { options.kayak } else { options.inflatable } {
            0 => own,
            level @ 1..=4 => [Some(t::encode(t::paddle(level))); 2],
            level if now.pulls[1] > 20 => [own[0], Some(t::encode(t::buzz(t::PADDLE, level - 3)))],
            _ => [own[0], Some(FREE)],
        };
    }
    // The title has let go of both there. With an effect of its own it only hangs for a
    // moment: no change then.
    if now.paused && now.titles.iter().all(|t| t.is_none_or(|t| t == Trigger::Off)) {
        return now.titles.map(|title| title.map(t::encode));
    }
    // Standing with the gas taken away (the station's services menu): both let go. Not
    // while it starts: R2 is the start's then.
    if now.held_up && now.starting.is_none() && !now.air_start {
        return [Some(FREE); 2];
    }
    if now.hit && options.gym_hit > 0 && !now.in_vehicle {
        return [Some(t::encode(t::buzz(t::HIT, options.gym_hit))); 2];
    }
    if let Some(fishing) = now.fishing && !now.wheel {
        use crate::fishing::Shake;
        let buzz = |effect| Some(t::encode(t::buzz(effect, options.bite)));
        return match fishing.shake {
            // Light has the normal one: it is the lightest there is, and no bite.
            Some(Shake::Nibble) if options.bite > 0 => [Some(t::encode(t::buzz(t::NIBBLE, options.bite.max(2)))); 2],
            Some(Shake::Bite) if options.bite > 0 => [buzz(t::BITE); 2],
            Some(Shake::Pull) if options.bite > 0 => [buzz(t::PULL), Some(FREE)],
            Some(Shake::Snip) if options.line_cut => [Some(t::encode(t::SNIP)); 2],
            _ if options.rod => fishing.hold.map(|effect| Some(t::encode(effect))),
            _ => now.titles.map(|title| title.map(t::encode)),
        };
    }
    // Under a parachute L2 and R2 act as its lines and nothing else: with the lines off both triggers
    // are free, whatever other effect would apply (a resistance was observed there with the option
    // off). L1 does not open the weapon wheel there.
    if now.chute && !now.in_vehicle {
        if now.opens && options.chute_jolt > 0 {
            return [Some(t::encode(t::canopy(options.chute_jolt))); 2];
        }
        return [Some(t::line(options.chute).map_or(FREE, t::encode)); 2];
    }
    // The tank is full: the nozzle shuts off with a knock.
    if now.shut_off && !now.in_vehicle && (options.refuel > 0 || options.refuel_lever > 0) {
        let level = if options.refuel_lever > 0 { options.refuel_lever } else { options.refuel };
        return [now.titles[0].map(t::encode), Some(t::encode(t::shut_off(level)))];
    }
    // Refuelling, refuel chosen at the pump: R2, held, buzzes with the pump; or, chosen
    // instead, it pushes back like the nozzle's spring (a trigger has one or the other).
    if now.refuel && !now.in_vehicle && (options.refuel > 0 || options.refuel_lever > 0) {
        let pump = match options.refuel_lever {
            0 if now.pulls[1] > 20 => t::buzz(t::PUMP, options.refuel),
            0 => Trigger::Off,
            lever => t::lever(lever),
        };
        return [now.titles[0].map(t::encode), Some(t::encode(pump))];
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
    let free = !now.in_vehicle && !now.paused && !now.refuel && !now.shut_off && now.titles[1].is_none_or(|t| t == Trigger::Off);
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
    // A boat has no brake (L2 is its throttle backwards), and its own throttle.
    let options = if boat { Options { throttle: 0, slow_throttle: false, launch: options.boat_engine, ..options } } else { options };
    let options = if boat { Options { brake: 0, reverse: false, ..options } } else { options };
    // A truck or a bus brakes heavier, if chosen; never more than the pad has.
    let options = if now.heavy && now.kind == Kind::Other && options.brake > 0 { Options { brake: options.brake + options.heavy_brake, ..options } } else { options };
    // The gas only while the car pulls away, if chosen so: light then, on R2, and on L2 where
    // that is the gas backwards.
    let pulls_away = now.slow && options.slow_throttle && now.kind == Kind::Other && now.starting.is_none();
    let options = if pulls_away { Options { throttle: 1, ..options } } else { options };
    // L2's and R2's effect where it is made for the strength chosen already.
    let mut fit = [None; 2];
    // R2 for what the title gives a weapon; while it fires on, a buzz at its own pace.
    let r2 = |effect: Trigger| {
        // The gun has stopped, and only the title does not know: its pull, as without a buzz.
        let options = if now.still { Options { bursts: 0, ..options } } else { options };
        let mut b = t::encode(t::enhance_on(effect, false, t::r2_group(now.group, now.hash), options));
        if let (Trigger::Vibration { .. }, 0x26, Some(rate)) = (effect, b[0], now.rate) {
            b[9] = rate;
        }
        b
    };
    let mut raw: [Option<Bytes>; 2] = [now.titles[0].map(|effect| t::encode(t::enhance_on(effect, true, now.group, options))), now.titles[1].map(r2)];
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
            raw[1] = Some(t::encode(if now.kind == Kind::Plane { t::take_off(options.plane_engine) } else { t::rotor(options.plane_engine) }));
        }
    } else if now.in_vehicle && now.kind == Kind::Bicycle {
        // Pedals push back a little; the brake is a light lever, not while it
        // stands or is pushed back. Lighter still where there is nothing to pedal.
        let brake = if now.scooter { t::SCOOTER_BRAKE } else { t::brake(Trigger::Off, 1, 0) };
        let pedals = match options.pedals {
            0 => Trigger::Off,
            _ if now.scooter => t::FROM_HALF,
            1 => t::THROTTLE,
            _ => t::pedals(now.rolling, options.strength[2]),
        };
        let lever = options.brake > 0 && now.rolls != Rolls::Back;
        raw = [Some(if lever { t::encode(brake) } else { FREE }), Some(t::encode(pedals))];
        fit[1] = raw[1];
    } else if braking || now.in_vehicle {
        // R2 is a pedal even when the title sends it nothing; so is L2 while
        // it reverses. Or it is the title's own, where it sends one.
        let own = now.titles[1].filter(|&e| t::is_throttle_notch(e));
        let gas = if options.throttle == t::GAMES { own } else { t::throttle(options) };
        let grip = if options.bike_throttle == t::GAMES { own } else { t::bike_throttle(options) };
        // A motorcycle's grip takes the place of the title's notch.
        if bike && now.titles[1] != Some(t::STARTING) {
            let notch = t::notch(grip, Options { notch: options.bike_notch, notch_zone: options.bike_zone, ..options });
            raw[1] = Some(notch.or(grip).map_or(FREE, t::encode));
            fit[1] = raw[1];
        } else if boat {
            // One lever, pushed for ahead and pulled for astern: the same on both.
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
        // The PS5 speed limiter's notch on a car's R2, where R2 is a pedal.
        let pedal = gas.map(t::encode);
        if now.in_vehicle && now.kind == Kind::Other && now.titles[1] != Some(t::STARTING) && (idle(&raw[1]) || raw[1] == pedal)
            && let Some(notch) = t::notch(gas, options)
        {
            raw[1] = Some(t::encode(if now.kickdown && options.kickdown > 0 { t::kickdown(options.kickdown) } else { notch }));
            fit[1] = raw[1];
        }
        // A motorcycle at full gas: the same tap, without a notch.
        if bike && now.kickdown && options.bike_kickdown > 0 && now.starting.is_none() && now.titles[1] != Some(t::STARTING) {
            raw[1] = Some(t::encode(t::kickdown(options.bike_kickdown)));
        }
        if !braking && !bike && options.reverse && idle(&raw[0]) && let Some(pedal) = gas {
            raw[0] = Some(t::encode(pedal));
        }
        // L2 driving a car backwards: a notch too, if chosen.
        if !braking && options.reverse && now.in_vehicle && now.kind == Kind::Other && now.titles[0] != Some(t::STARTING) && (idle(&raw[0]) || raw[0] == pedal)
            && let Some(notch) = t::notch(gas, Options { notch: options.reverse_notch, notch_zone: options.reverse_zone, ..options })
        {
            raw[0] = Some(t::encode(notch));
            fit[0] = raw[0];
        }
        // A wheel about to lock: a car's pedal or a motorcycle's lever pulses, instead of its
        // resistance. A gear change, a jump and its landing are felt over it (below).
        let (brakes, abs) = if bike { (now.rolls == Rolls::Forward && !now.jetski, options.bike_abs) } else { (braking && now.kind == Kind::Other, options.abs) };
        if brakes && now.abs && abs > 0 && now.starting.is_none() {
            raw[0] = Some(t::encode(t::abs(abs)));
        }
        // A motorcycle's brake lever is there as long as it goes forward. Pushed
        // back by foot there is none, where the title keeps its brake's.
        if bike && now.rolls == Rolls::Forward && now.starting.is_none() && idle(&raw[0]) {
            raw[0] = Some(t::encode(t::brake(Trigger::Off, options.brake, options.brake_from)));
        } else if bike && (now.rolls == Rolls::Back || now.jetski && now.rolls == Rolls::Unknown) && now.titles[0] != Some(t::STARTING) {
            // A jet ski reverses with L2 under power: the same spring as its gas.
            raw[0] = Some(if now.jetski { grip.map_or(FREE, t::encode) } else { FREE });
            fit[0] = raw[0];
        }
        // A bus or a truck hardly spins its wheels: no buzz for pulling away there.
        let launch = if bike { options.bike_launch } else { options.launch };
        // The rev limiter, where chosen and read, instead of pulling away hard's guess by the speed.
        let by_revs = now.revs && matches!(now.kind, Kind::Other | Kind::Motorcycle) && (if bike { options.bike_rev_limit } else { options.rev_limit }) > 0;
        if now.launch && launch > 0 && now.starting.is_none() && !(now.heavy && now.kind == Kind::Other) && !by_revs {
            raw[1] = Some(t::encode(t::buzz(if boat { t::BOAT_ENGINE } else { t::LAUNCH }, launch)));
        }
        // Pulling away hard backwards: L2, as the gas then.
        if now.launch_back && options.back_launch > 0 && now.starting.is_none() && !braking && now.kind == Kind::Other && !now.heavy && !by_revs {
            raw[0] = Some(t::encode(t::buzz(t::LAUNCH, options.back_launch)));
        }
        // Off the ground: the wheels turn free, and nothing brakes. Down again: a jolt.
        // Cars only: a motorcycle's wheelie has a wheel off the ground too.
        if now.kind == Kind::Other && now.starting.is_none() {
            if now.airborne && options.air_free {
                raw = [Some(FREE); 2];
            }
            if now.landed && options.landing > 0 {
                raw = [Some(t::encode(t::landing(options.landing))); 2];
            }
        }
        // Wheels spinning in place: the pedal that spins them shakes, L2 when reversing.
        let burns = now.burnout && options.burnout > 0 && matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none();
        let burns = burns.then_some(usize::from(bike || braking || now.pulls[0] <= now.pulls[1]));
        if let Some(slot) = burns {
            raw[slot] = Some(t::encode(t::buzz(t::BURNOUT, options.burnout)));
        }
        // A gear change: R2 shifting up; shifting down, the pedal held deeper.
        if let Some((phase, _)) = now.shift
            && matches!(now.kind, Kind::Other | Kind::Motorcycle)
            && !now.jetski
            && now.starting.is_none()
            && !(now.airborne && options.air_free)
        {
            // Braking: L2 pressed deeper than the gas; else the gas.
            let brakes = now.pulls[0] > now.pulls[1] && now.pulls[0] > 25;
            let (slot, level) = if brakes { (0, options.gear_brake) } else { (1, options.gear_shift) };
            if level > 0 {
                raw[slot] = Some(t::encode(t::shift(phase, level)));
            }
        }
        // The engine at its limit, or coughing when damaged: on the gas.
        // Not in the air, where the triggers are free.
        let engine = matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none() && !(now.airborne && options.air_free);
        if engine && now.limit {
            raw[1] = Some(t::encode(t::LIMIT));
        }
        // The engine held at its redline: on the gas, L2 when it reverses with it.
        let rev = if bike { options.bike_rev_limit } else { options.rev_limit };
        // A gear change, a landing, spinning wheels (the engine is at its redline then too) and
        // the top speed's own buzz are felt over it.
        let slot = usize::from(!now.rev_back);
        let over = now.shift.is_some() || now.landed || burns == Some(slot) || now.limit || now.jetski;
        if engine && now.rev_limit && rev > 0 && !over && (!now.rev_back || options.reverse && !bike) {
            raw[slot] = Some(t::encode(t::buzz(t::REV_LIMIT, rev)));
        }
        if engine && now.cough {
            raw[1] = Some(t::encode(t::COUGH));
        }
        match now.starting {
            // Either trigger starts it.
            Some(Start::Car(second)) if options.start_car => raw = second.map(|s| Some(t::encode(t::START_CAR[usize::from(s)]))),
            Some(Start::Bike) if options.start_bike => raw = [Some(t::encode(t::START_BIKE)); 2],
            _ => {}
        }
    } else if !options.guns {
        // On foot with nothing of the above: the layer's, whatever it has set there for a gun.
        raw = [None; 2];
    } else {
        // An automatic pistol: the title sends no burst, so the mod makes the SMG's.
        if now.fires && !matches!(now.titles[1], Some(Trigger::Vibration { .. })) {
            raw[1] = Some(r2(t::MADE_BURST));
        }
        // The speargun: its own trigger where the title gives none; loading, free.
        // (Light: the light pull every weapon gets; unchanged: the title's, nothing.)
        if now.hash == t::BULLHEAD && idle(&raw[1]) && !now.loading && matches!(options.weapons, 1 | 2) {
            raw[1] = Some(t::encode(if options.weapons == 1 { t::LIGHT_PULL } else { t::SPEARGUN }));
        }
        // L2 only aims with it: a heavy weapon's aim, as the aiming option asks.
        if now.hash == t::BULLHEAD && idle(&raw[0]) && options.aim > 0 {
            raw[0] = Some(t::encode(if options.aim == 1 { t::AIM } else { t::aim_of(t::group::LAUNCHER) }));
        }
        if options.throw_click && idle(&raw[1]) && let Some(click) = t::idle_r2(now.group, now.hash) {
            raw[1] = Some(t::encode(click));
        }
        if options.sticky && now.group == t::group::THROWN && now.hash == t::STICKY && idle(&raw[1]) {
            raw[1] = Some(t::encode(t::sticky_r2(now.armed)));
        }
        // Nothing left at all; loading stays free, as the title has it.
        if options.empty_click && now.empty && idle(&raw[1]) && t::weapon_profile(now.group).is_some() {
            raw[1] = Some(t::encode(t::EMPTY));
        }
        if options.wheel_free && now.wheel {
            raw = [Some(FREE); 2];
        }
    }
    // Beside the driver too: a gun's own are the layer's then, a vehicle's stay the mod's (what
    // starts one is on L2 too, and like an aim).
    if !options.guns {
        if aims && now.starting.is_none() && now.titles[0] != Some(t::STARTING) {
            raw[0] = None;
        }
        if shoots {
            raw[1] = None;
        }
    }
    // Slow motion: fewer rounds a second, and so the buzz while it fires.
    if (now.fires || matches!(now.titles[1], Some(Trigger::Vibration { .. })))
        && let Some(r2) = raw[1].as_mut().filter(|r| r[0] == 0x26)
    {
        r2[9] = crate::pace::slowed(r2[9], now.pace);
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
        raw[i].map(|b| if b[0] == 0x26 || Some(b) == fit[i] { b } else { t::scale_encoded(b, strength) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
    const NOTCH: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    const AIM: Trigger = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);

    fn enhanced(now: Now) -> [Option<Bytes>; 2] {
        wanted(&now, Style::Enhanced, Options { throttle: 1, ..made() })
    }

    /// The options with every strength at full: the effects as they are made (cars are a
    /// third lighter by default).
    fn made() -> Options {
        // Pulling away hard is gone from the settings (0.2.5), its code kept for
        // these tests and the boat's engine.
        Options { strength: [t::Intensity::Strong; 3], gym_strength: t::Intensity::Strong, launch: 2, bike_launch: 2, back_launch: 2, ..Options::default() }
    }

    /// The title's effects as logged in game by the probe.
    #[test]
    fn the_logged_game_gets_the_pull_requests_triggers() {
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

    #[test]
    fn the_limiters_notch_only_in_a_car_when_chosen() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let car = Now { rolls: Rolls::Forward, ..car };
        let on = Options { notch: 1, throttle: 0, ..made() };
        let bump = |zones| Some(t::encode(Trigger::MultiFeedback(zones)));
        // On a free pedal: two of 8. The PS5's one of 8 there is not felt.
        let alone = bump([0, 0, 0, 0, 0, 0, 0, 2, 0, 0]);
        assert_eq!(wanted(&car, Style::Enhanced, on)[1], alone);
        let pedal = wanted(&car, Style::Enhanced, Options { throttle: 1, ..on })[1];
        assert_eq!(pedal, Some(t::encode(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm_at_80 = Options { notch: 2, notch_zone: 8, ..on };
        assert_eq!(wanted(&car, Style::Enhanced, firm_at_80)[1], bump([0, 0, 0, 0, 0, 0, 0, 0, 4, 0]));
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, on)[1], alone, "no tap by default");
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, Options { kickdown: 1, ..on })[1], Some(t::encode(t::kickdown(1))));
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, Options { kickdown: 0, ..on })[1], alone);
        // On the resistance while it pulls away too, then on a free pedal; backwards on L2 as well.
        let away = Options { slow_throttle: true, reverse_notch: 2, reverse_zone: 4, ..on };
        assert_eq!(wanted(&Now { slow: true, ..car }, Style::Enhanced, away)[1], pedal);
        assert_eq!(wanted(&car, Style::Enhanced, away)[1], alone);
        let back = Now { titles: [Some(Trigger::Off); 2], ..car };
        assert_eq!(wanted(&Now { slow: true, ..back }, Style::Enhanced, away), [bump([1, 1, 1, 1, 5, 1, 1, 1, 1, 1]), pedal]);
        assert_eq!(wanted(&back, Style::Enhanced, away)[0], bump([0, 0, 0, 0, 4, 0, 0, 0, 0, 0]));
        // Whatever the cars' strength is: the same step, on the resistance and without it, on L2 too.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let of = |now: &Now, throttle, n| wanted(now, Style::Enhanced, Options { throttle, notch: n, reverse_notch: n, strength: [strength; 3], ..on });
            assert_eq!([1, 2].map(|n| of(&car, 1, n)[1]), [3, 5].map(|z| bump([1, 1, 1, 1, 1, 1, 1, z, 1, 1])), "{strength:?}");
            assert_eq!([1, 2].map(|n| of(&car, 2, n)[1]), [3, 5].map(|z| bump([0, 0, 0, 0, 0, 1, 1, z, 1, 1])), "{strength:?}");
            assert_eq!([1, 2].map(|n| of(&back, 0, n)), [2, 4].map(|z| [bump([0, 0, 0, 0, 0, 0, 0, z, 0, 0]); 2]), "{strength:?}");
        }
        // Whether it rolls or stands.
        for rolls in [Rolls::Back, Rolls::Unknown] {
            assert_eq!(wanted(&Now { rolls, ..car }, Style::Enhanced, on)[1], alone, "{rolls:?}");
        }
        // L2 reversing: its notch only when chosen, never while it brakes.
        let back = Now { titles: [Some(Trigger::Off); 2], ..car };
        assert_eq!(wanted(&back, Style::Enhanced, on)[0], Some(FREE));
        let l2 = Options { reverse_notch: 2, reverse_zone: 4, ..on };
        assert_eq!(wanted(&back, Style::Enhanced, l2)[0], bump([0, 0, 0, 0, 4, 0, 0, 0, 0, 0]));
        assert_ne!(wanted(&car, Style::Enhanced, l2)[0], wanted(&back, Style::Enhanced, l2)[0], "braking: the brake");
        assert_eq!(wanted(&back, Style::Enhanced, Options { reverse: false, ..l2 })[0], Some(FREE));
        assert_eq!(wanted(&back, Style::Enhanced, l2)[1], wanted(&back, Style::Enhanced, on)[1], "R2 keeps its own zone");
        // A motorcycle's grip gets the notch when chosen: on its grip resistance.
        let ride = Now { kind: Kind::Motorcycle, ..car };
        let d = Options { bike_throttle: 1, ..Options::default() };
        let grip_notch = wanted(&ride, Style::Enhanced, Options { bike_notch: 1, ..d })[1];
        // The grip (light: from zone 1 at 1) kept, the bump at 70% two steps above it.
        assert_eq!(grip_notch, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm = wanted(&ride, Style::Enhanced, Options { bike_notch: 2, bike_throttle: 2, ..d })[1];
        assert_eq!(firm, Some(t::encode(Trigger::MultiFeedback([0, 2, 2, 2, 2, 2, 2, 6, 2, 2]))));
        // Whatever the strength, the bump is felt; from half, and on a free grip.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let r2 = |bike_throttle, bike_notch| wanted(&ride, Style::Enhanced, Options { bike_throttle, bike_notch, strength: [strength; 3], ..d })[1];
            assert_eq!((r2(1, 1), r2(2, 2)), (grip_notch, firm), "{strength:?}");
            assert_eq!(r2(4, 1), Some(t::encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 3, 1, 1]))));
            assert_eq!([r2(0, 1), r2(0, 2)], [2, 4].map(|s| bump([0, 0, 0, 0, 0, 0, 0, s, 0, 0])));
        }
        let at_40 = wanted(&ride, Style::Enhanced, Options { bike_notch: 1, bike_zone: 4, ..d })[1];
        assert_eq!(at_40, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 3, 1, 1, 1, 1, 1]))));
        assert_ne!(wanted(&ride, Style::Enhanced, d)[1], grip_notch, "off by default");
        // A motorcycle at full gas taps, notch or not; not while it starts.
        let bike = Now { kind: Kind::Motorcycle, kickdown: true, ..car };
        let tap = Options { bike_kickdown: 1, ..Options::default() };
        assert_eq!(wanted(&bike, Style::Enhanced, tap)[1], Some(t::encode(t::kickdown(1))));
        assert_ne!(wanted(&bike, Style::Enhanced, Options::default())[1], Some(t::encode(t::kickdown(1))), "none by default without a notch");
        assert_ne!(wanted(&Now { starting: Some(Start::Bike), ..bike }, Style::Enhanced, tap)[1], Some(t::encode(t::kickdown(1))));
        assert_eq!(wanted(&car, Style::Enhanced, Options::default())[1], Some(t::encode(t::throttle(Options::default()).unwrap())), "no notch by default: the pedal");
        for kind in [Kind::Motorcycle, Kind::Boat, Kind::Plane, Kind::Helicopter, Kind::Bicycle] {
            assert_ne!(wanted(&Now { kind, ..car }, Style::Enhanced, on)[1], alone, "{kind:?}");
        }
        assert_ne!(wanted(&Now { launch: true, ..car }, Style::Enhanced, on)[1], alone, "pulling away hard");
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
        // For a moment: a gear change, the air, a landing.
        for phase in [crate::ride::Phase::Release, crate::ride::Phase::Snap, crate::ride::Phase::Buzz] {
            let shifts = Now { shift: Some((phase, false)), ..car };
            assert_eq!(l2(shifts, o), l2(Now { abs: false, ..shifts }, o));
            assert_ne!(l2(shifts, o), pulse);
            assert_eq!(l2(shifts, Options { gear_brake: 0, ..o }), pulse);
        }
        assert_eq!((l2(Now { airborne: true, ..car }, o), l2(Now { airborne: true, ..car }, Options { air_free: false, ..o })), (Some(FREE), pulse));
        assert_eq!(l2(Now { landed: true, ..car }, o), Some(t::encode(t::landing(o.landing))));
        // Reversing L2 is the gas, whatever that has; the station's menu, a start and a pause.
        for now in [
            Now { titles: [Some(Trigger::Off), Some(Trigger::Off)], rolls: Rolls::Back, ..car },
            Now { titles: [Some(Trigger::Off), Some(Trigger::Off)], rev_limit: true, rev_back: true, ..car },
            Now { held_up: true, ..car },
            Now { starting: Some(Start::Car([true, false])), ..car },
            Now { titles: [Some(Trigger::Off); 2], paused: true, ..car },
        ] {
            assert_eq!(l2(now, Options { reverse_notch: 1, ..o }), l2(Now { abs: false, ..now }, Options { reverse_notch: 1, ..o }), "{now:?}");
            assert_ne!(l2(now, o), pulse, "{now:?}");
        }
        for kind in [Kind::Bicycle, Kind::Boat, Kind::Plane, Kind::Helicopter] {
            assert_ne!(l2(Now { kind, ..car }, o), pulse, "{kind:?}");
        }
        // A motorcycle has its own option, whether the title gives its brake or not; not
        // pushed back, on a jet ski, or as it starts, and a gear change over it.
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
        // R2 has nothing of it.
        for now in [car, Now { burnout: true, ..car }, Now { rev_limit: true, revs: true, ..car }, Now { cough: true, ..car }] {
            assert_eq!(wanted(&now, Style::Enhanced, o)[1], wanted(&Now { abs: false, ..now }, Style::Enhanced, o)[1]);
        }
    }

    /// A longer free travel: only where a car's brake pushes back, as firm as before at its end.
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
        // Not where L2 is something else.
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
        // A motorcycle has its own (asked for in issue #1), with the title's brake and without; a
        // bicycle's lever stays.
        let ride = Now { kind: Kind::Motorcycle, ..car };
        for now in [ride, Now { titles: [Some(Trigger::Off); 2], ..ride }] {
            for bike_brake in 1..4 {
                let all = [0, 1, 2, 3].map(|bike_brake_from| wanted(&now, Style::Enhanced, Options { bike_brake, bike_brake_from, brake_from: 3, ..made() }));
                assert_eq!(all.map(|b| first(b[0].unwrap())), [(0x21, 2), (0x21, 3), (0x21, 4), (0x21, 5)]);
                assert!(all.iter().all(|b| last(b[0].unwrap()) == last(all[0][0].unwrap()) && b[1] == all[0][1]));
            }
        }
        let wheel = Now { kind: Kind::Bicycle, ..car };
        assert_eq!(wanted(&wheel, Style::Enhanced, Options { bike_brake_from: 3, ..made() }), wanted(&wheel, Style::Enhanced, made()));
    }

    #[test]
    fn the_rev_limiter_buzzes_the_gas() {
        let car = Now { titles: [Some(Trigger::Off), Some(NOTCH)], in_vehicle: true, rev_limit: true, ..Now::default() };
        let o = Options { rev_limit: 2, ..made() };
        let buzz = Some(t::encode(t::buzz(t::REV_LIMIT, 2)));
        assert_eq!(wanted(&car, Style::Enhanced, o)[1], buzz);
        assert_eq!(wanted(&car, Style::Enhanced, made())[1], buzz, "on by default");
        assert_ne!(wanted(&car, Style::Enhanced, Options { rev_limit: 0, ..made() })[1], buzz);
        assert_ne!(wanted(&Now { rev_limit: false, ..car }, Style::Enhanced, o)[1], buzz);
        // Reversing: L2, where it is the gas.
        let back = Now { rev_back: true, ..car };
        assert_eq!(wanted(&back, Style::Enhanced, Options { reverse: true, ..o })[0], buzz);
        assert_ne!(wanted(&back, Style::Enhanced, Options { reverse: false, ..o })[0], buzz);
        assert_ne!(wanted(&back, Style::Enhanced, Options { reverse: true, ..o })[1], buzz);
        // A motorcycle: its own option.
        let bike = Now { kind: Kind::Motorcycle, ..car };
        assert_ne!(wanted(&bike, Style::Enhanced, Options { bike_rev_limit: 0, ..o })[1], buzz);
        assert_eq!(wanted(&bike, Style::Enhanced, Options { bike_rev_limit: 2, ..o })[1], buzz);
        // Not while it starts; a cough over it.
        assert_ne!(wanted(&Now { starting: Some(Start::Car([false; 2])), ..car }, Style::Enhanced, o)[1], buzz);
        assert_eq!(wanted(&Now { cough: true, ..car }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        // Chosen and read, it takes the place of pulling away hard;
        // without the engine's numbers, those stay.
        let go = Now { rev_limit: false, launch: true, revs: true, ..car };
        let launch = Some(t::encode(t::buzz(t::LAUNCH, made().launch)));
        assert_ne!(wanted(&go, Style::Enhanced, o)[1], launch);
        assert_eq!(wanted(&Now { revs: false, ..go }, Style::Enhanced, o)[1], launch);
        assert_eq!(wanted(&go, Style::Enhanced, Options { rev_limit: 0, ..made() })[1], launch, "the limiter off");
        // Top speed keeps its own buzz: the rev limiter is not felt in the top gear.
        let top = Now { launch: false, limit: true, ..go };
        assert_eq!(wanted(&top, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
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

    /// Each automatic weapon's buzz goes at its own pace, and slower in slow motion; its
    /// strength, its pull and everything that is no burst stay.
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
            // Its pull; with the buzz off, that; the title's own style.
            let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
            for (titles, o) in [([Some(AIM), Some(pull)], made()), (gun.titles, Options { bursts: 0, ..made() })] {
                assert_eq!(wanted(&Now { titles, ..rated }, Style::Enhanced, o), wanted(&Now { titles, ..gun }, Style::Enhanced, o));
            }
            // A driver's R2 stays the throttle, with its engine's buzzes.
            let drives = Now { in_vehicle: true, rev_limit: true, revs: true, ..gun };
            for kind in [Kind::Other, Kind::Motorcycle] {
                let [with, without] = [Some(12), None].map(|rate| wanted(&Now { rate, kind, ..drives }, Style::Enhanced, made())[1].unwrap());
                assert_eq!(with, without, "{kind:?}");
            }
        }
        // Another mod's burst is over with R2 still held: the pull, as before it and as without a buzz.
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
                let gun = Now { titles, group, rate: Some(12), pulls: [255; 2], ..Now::default() };
                for now in [gun, Now { fires: true, hash: t::K17, ..gun }, Now { still: true, ..gun }, Now { empty: true, ..gun }, Now { wheel: true, ..gun }, Now { armed: true, hash: t::STICKY, ..gun }, Now { hash: t::BULLHEAD, ..gun }, Now { loading: true, hash: t::BULLHEAD, ..gun }] {
                    assert_eq!(get(&now, theirs), [None; 2], "on foot: {now:?}");
                }
                // In a vehicle only what the title gives the gun itself.
                for kind in [Kind::Other, Kind::Motorcycle, Kind::Boat, Kind::Helicopter, Kind::Plane] {
                    let rides = Now { in_vehicle: true, kind, ..gun };
                    let (with, own) = (get(&rides, ours), get(&rides, theirs));
                    let aims = titles[0] == Some(AIM) && t::weapon_profile(group).is_some();
                    let shoots = matches!(titles[1], Some(Trigger::Weapon { .. } | Trigger::Vibration { .. }));
                    assert_eq!(own, [if aims { None } else { with[0] }, if shoots { None } else { with[1] }], "{rides:?}");
                }
            }
        }
        // All that has a page of its own, with a gun in hand or not.
        let gun = Now { group: t::group::RIFLE, titles: [Some(Trigger::Off); 2], pulls: [255; 2], ..Now::default() };
        let drives = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], ..gun };
        let others = [
            Now { hands: true, ..gun },
            Now { refuel: true, ..gun },
            Now { shut_off: true, ..gun },
            Now { chute: true, ..gun },
            Now { chute: true, opens: true, ..gun },
            Now { hit: true, ..gun },
            Now { paused: true, ..gun },
            drives,
            Now { abs: true, rolls: Rolls::Forward, ..drives },
            Now { launch: true, slow: true, ..drives },
            Now { rev_limit: true, revs: true, ..drives },
            Now { kind: Kind::Motorcycle, rolls: Rolls::Forward, ..drives },
            Now { kind: Kind::Bicycle, ..drives },
            Now { kind: Kind::Boat, ..drives },
            Now { kayak: true, kind: Kind::Boat, ..drives },
            Now { titles: [Some(t::HOTWIRE); 2], ..drives },
            Now { titles: [Some(t::STARTING); 2], ..drives },
            Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car([false; 2])), ..drives },
            Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car([true; 2])), ..drives },
            Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Bike), kind: Kind::Motorcycle, ..drives },
        ];
        for now in others {
            assert_eq!(get(&now, theirs), get(&now, ours), "{now:?}");
            assert!(get(&now, ours).iter().any(Option::is_some), "{now:?}");
        }
        // The other two styles go before it.
        assert_eq!([Style::Game, Style::Off].map(|style| wanted(&gun, style, theirs)), [[None; 2], [Some(FREE); 2]]);
    }

    /// Each kind of vehicle on its own: the layer's, or free, or this mod's.
    #[test]
    fn a_kind_of_vehicle_may_stay_the_layers() {
        let get = |now: &Now, vehicles: [u8; 4]| wanted(now, Style::Enhanced, Options { vehicles, ..made() });
        let car = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], pulls: [255; 2], ..Now::default() };
        let all = [(Kind::Other, 0), (Kind::Motorcycle, 1), (Kind::Bicycle, 1), (Kind::Boat, 2), (Kind::Plane, 3), (Kind::Helicopter, 3)];
        for (kind, which) in all {
            let one = |is: u8| std::array::from_fn(|i| if i == which { is } else { 2 });
            for now in [Now { kind, rolls: Rolls::Forward, ..car }, Now { kind, launch: true, rev_limit: true, revs: true, ..car }, Now { kind, landed: true, ..car }, Now { kind, titles: [None; 2], ..car }] {
                assert_eq!((get(&now, one(1)), get(&now, one(0))), ([None; 2], [Some(FREE); 2]), "{now:?}");
                // The others' switches do nothing here.
                let but: [u8; 4] = std::array::from_fn(|i| if i == which { 2 } else { 1 });
                assert_eq!(get(&now, but), get(&now, [2; 4]), "{now:?}");
            }
            // Beside the driver with a gun: that stays a gun's.
            let gun = Now { kind, titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, ..car };
            assert_eq!(get(&gun, one(1)), get(&gun, [2; 4]), "{gun:?}");
            assert!(get(&gun, one(0)).iter().all(|b| b.is_some_and(|b| b != FREE)), "{gun:?}");
        }
        let starts = Now { titles: [Some(t::STARTING); 2], starting: Some(Start::Car([false; 2])), ..car };
        assert_eq!(get(&starts, [1, 2, 2, 2]), [None; 2]);
        assert_eq!(get(&Now { kayak: true, kind: Kind::Boat, ..car }, [2, 2, 1, 2]), [None; 2]);
        // What is no pedal is as before.
        for now in [Now { paused: true, ..car }, Now { titles: [Some(t::HOTWIRE); 2], ..car }, Now { in_vehicle: false, titles: [Some(Trigger::Off); 2], chute: true, ..car }, Now { in_vehicle: false, titles: [Some(Trigger::Off); 2], refuel: true, ..car }] {
            assert_eq!(get(&now, [0; 4]), get(&now, [2; 4]), "{now:?}");
        }
    }

    /// The K17 fires on while R2 is held: an SMG's pull and burst, a pistol's aim.
    /// The speargun: the title gives its trigger nothing; the mod gives a taut band's,
    /// free while it is loaded again.
    #[test]
    fn the_speargun_has_a_trigger() {
        let gun = Now { titles: [Some(Trigger::Off); 2], group: t::group::LAUNCHER, hash: t::BULLHEAD, ..Now::default() };
        assert_eq!(enhanced(gun), [Some(t::encode(t::aim_of(t::group::LAUNCHER))), Some(t::encode(t::SPEARGUN))]);
        assert_eq!(wanted(&gun, Style::Enhanced, Options { aim: 0, ..made() })[0], Some(FREE));
        assert_eq!(enhanced(Now { loading: true, ..gun })[1], Some(FREE));
        assert_eq!(wanted(&gun, Style::Enhanced, Options { weapons: 0, ..made() })[1], Some(FREE));
        assert_eq!(wanted(&gun, Style::Enhanced, Options { weapons: 1, ..made() })[1], Some(t::encode(t::LIGHT_PULL)));
        // The title's own, where it gives one: as a launcher's.
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off), Some(pull)], ..gun })[1], Some(t::encode(t::weapon_profile(t::group::LAUNCHER).unwrap().r2)));
    }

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
        // Bursts off: the pull stays.
        assert_eq!(wanted(&firing, Style::Enhanced, Options { bursts: 0, ..made() })[1], Some(t::encode(smg.r2)));
        // Any gun whose title says nothing of its burst (a mod for fire modes): at its own pace.
        let smg = Now { group: t::group::SMG, hash: 0x5EA6_E528, rate: Some(16), ..firing };
        let r2 = |titles, o| wanted(&Now { titles, ..smg }, Style::Enhanced, o)[1].unwrap();
        let own = r2([Some(AIM), Some(burst)], made());
        assert_eq!((own[0], own[9]), (0x26, 16));
        assert_eq!([Some(pull), Some(Trigger::Off), None].map(|title| r2([Some(AIM), title], made())), [own; 3]);
        // Any other pistol: as it was.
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
        // Burnout: R2 shakes, as strong as chosen, a motorcycle's too; not while it starts.
        let spin = Now { titles: [Some(BRAKE), Some(NOTCH)], burnout: true, ..car };
        assert_eq!(wanted(&spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_eq!(wanted(&spin, Style::Enhanced, Options { burnout: 3, ..o })[1], Some(t::encode(t::buzz(t::BURNOUT, 3))));
        assert_ne!(wanted(&spin, Style::Enhanced, Options { burnout: 0, ..o })[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..spin }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_ne!(wanted(&Now { starting: Some(Start::Car([false; 2])), ..spin }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // Burnout reversing: L2 shakes, not R2.
        let back_spin = Now { titles: [Some(Trigger::Off); 2], burnout: true, pulls: [255, 0], ..car };
        assert_eq!(wanted(&back_spin, Style::Enhanced, o)[0], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        assert_ne!(wanted(&back_spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // The engine is at its redline then too: the wheels' shake stays; the rev limiter's
        // comes where they do not spin, or where their shake is off.
        let held = |now: Now| Now { rev_limit: true, revs: true, ..now };
        let limiter = Some(t::encode(t::buzz(t::REV_LIMIT, 2)));
        for now in [spin, Now { kind: Kind::Motorcycle, ..spin }] {
            assert_eq!(wanted(&held(now), Style::Enhanced, o), wanted(&now, Style::Enhanced, o));
            assert_eq!(wanted(&held(now), Style::Enhanced, Options { burnout: 0, ..o })[1], limiter);
            assert_eq!(wanted(&held(Now { burnout: false, ..now }), Style::Enhanced, o)[1], limiter);
        }
        assert_eq!(wanted(&Now { rev_back: true, ..held(back_spin) }, Style::Enhanced, o), wanted(&back_spin, Style::Enhanced, o), "backwards on L2");
        // Engine: the limit's buzz and the cough on R2, a cough over the buzz; never while starting.
        let limit = Now { titles: [Some(BRAKE), Some(NOTCH)], limit: true, ..car };
        assert_eq!(wanted(&limit, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_eq!(wanted(&Now { cough: true, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_ne!(wanted(&Now { kind: Kind::Boat, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::LIMIT)));
        assert_eq!(wanted(&Now { airborne: true, cough: true, ..limit }, Style::Enhanced, o), [Some(FREE); 2], "free in the air");
        assert_ne!(wanted(&Now { starting: Some(Start::Car([false; 2])), cough: true, ..limit }, Style::Enhanced, o)[1], Some(t::encode(t::COUGH)));
        // Backwards at full L2 from standing (a fast car): L2 buzzes; not when it brakes.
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
        // A motorcycle: burnout on R2 even when L2 is deeper.
        let bike_spin = Now { kind: Kind::Motorcycle, burnout: true, pulls: [255, 200], ..car };
        assert_eq!(wanted(&bike_spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        // Refuelling, refuel chosen: the pump's buzz while R2 is held; the nozzle's spring
        // instead when chosen.
        let fill = Now { titles: [Some(Trigger::Off); 2], refuel: true, in_vehicle: false, pulls: [0, 240], ..car };
        assert_eq!(wanted(&fill, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::PUMP, 2))), "the buzz by default");
        assert_eq!(wanted(&Now { pulls: [0, 10], ..fill }, Style::Enhanced, o)[1], Some(t::encode(Trigger::Off)), "only while R2 is held");
        assert_ne!(wanted(&Now { in_vehicle: true, ..fill }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::PUMP, 2))), "not while driving");
        assert_ne!(wanted(&fill, Style::Enhanced, Options { refuel: 0, ..o })[1], Some(t::encode(t::buzz(t::PUMP, 2))), "off");
        assert_eq!(wanted(&fill, Style::Enhanced, Options { refuel_lever: 2, ..o })[1], Some(t::encode(t::lever(2))), "the spring instead");
        assert_eq!(wanted(&Now { pulls: [0, 0], ..fill }, Style::Enhanced, Options { refuel_lever: 2, ..o })[1], Some(t::encode(t::lever(2))));
        assert!(matches!(t::lever(2), Trigger::Feedback { .. }), "one strength along the pull: no step to click");
        // Standing with the controls taken away: both pedals let go.
        assert_eq!(wanted(&Now { held_up: true, ..car }, Style::Enhanced, o), [Some(FREE); 2]);
        // 0.1.113: the station's menu opens while the player still sits in the car, within the scene
        // ("on foot" for the title): both triggers are free, regardless of the pump effect.
        for options in [o, Options { refuel_lever: 2, ..o }] {
            assert_eq!(wanted(&Now { held_up: true, ..fill }, Style::Enhanced, options), [Some(FREE); 2], "the menu in the car");
        }
        // The tank full: a knock, not while driving, and none with both off.
        let full = Now { titles: [Some(Trigger::Off); 2], shut_off: true, in_vehicle: false, pulls: [0, 255], ..car };
        assert_eq!(wanted(&full, Style::Enhanced, o)[1], Some(t::encode(t::shut_off(2))));
        assert_ne!(wanted(&Now { in_vehicle: true, ..full }, Style::Enhanced, o)[1], Some(t::encode(t::shut_off(2))));
        assert_ne!(wanted(&full, Style::Enhanced, Options { refuel: 0, refuel_lever: 0, ..o })[1], Some(t::encode(t::shut_off(2))));
        // A gear change: up on R2, down on the pedal held deeper; off when chosen.
        use crate::ride::Phase;
        let up = Now { titles: [Some(BRAKE), Some(NOTCH)], shift: Some((Phase::Snap, true)), pulls: [0, 200], ..car };
        assert_eq!(wanted(&up, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))), "light by default");
        assert_eq!(wanted(&Now { shift: Some((Phase::Release, true)), ..up }, Style::Enhanced, o)[1], Some(t::encode(Trigger::Off)));
        let down = Now { shift: Some((Phase::Buzz, false)), pulls: [200, 0], ..up };
        assert_ne!(wanted(&down, Style::Enhanced, o)[0], Some(t::encode(t::shift(Phase::Buzz, 1))), "braking: off by default");
        assert_eq!(wanted(&down, Style::Enhanced, Options { gear_brake: 3, ..o })[0], Some(t::encode(t::shift(Phase::Buzz, 3))));
        assert_ne!(wanted(&up, Style::Enhanced, Options { gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        // A motorcycle's (0.1.114): its own levels, light on the gas by default.
        let ride_up = Now { kind: Kind::Motorcycle, ..up };
        assert_eq!(wanted(&ride_up, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        assert_eq!(wanted(&ride_up, Style::Enhanced, Options { gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))), "the cars' off is not the motorcycle's");
        assert_ne!(wanted(&ride_up, Style::Enhanced, Options { bike_gear_shift: 0, ..o })[1], Some(t::encode(t::shift(Phase::Snap, 1))));
        assert_ne!(wanted(&Now { kind: Kind::Motorcycle, ..down }, Style::Enhanced, o)[0], Some(t::encode(t::shift(Phase::Buzz, 1))), "braking: off by default");
        assert_eq!(wanted(&Now { kind: Kind::Motorcycle, ..down }, Style::Enhanced, Options { bike_gear_brake: 3, ..o })[0], Some(t::encode(t::shift(Phase::Buzz, 3))));
        assert_ne!(wanted(&Now { kind: Kind::Bicycle, ..up }, Style::Enhanced, o)[1], Some(t::encode(t::shift(Phase::Snap, 1))), "no gears on a bicycle");
        // A jump: free in the air, a thump on landing; neither when switched off.
        let air = Now { titles: [Some(BRAKE), Some(NOTCH)], airborne: true, ..car };
        assert_eq!(wanted(&air, Style::Enhanced, o), [Some(FREE); 2]);
        assert_ne!(wanted(&air, Style::Enhanced, Options { air_free: false, ..o }), [Some(FREE); 2]);
        let down = Now { titles: [Some(BRAKE), Some(NOTCH)], landed: true, ..car };
        assert_eq!(wanted(&down, Style::Enhanced, o), [Some(t::encode(t::landing(2))); 2]);
        assert_ne!(wanted(&down, Style::Enhanced, Options { landing: 0, ..o })[0], Some(t::encode(t::landing(2))));
        assert_ne!(wanted(&Now { kind: Kind::Motorcycle, ..air }, Style::Enhanced, o), [Some(FREE); 2], "a wheelie is no flight");
        assert_ne!(wanted(&Now { kind: Kind::Boat, ..down }, Style::Enhanced, o)[1], Some(t::encode(t::landing(2))), "not a boat");
        // Pulling away hard: a car buzzes, a bus does not.
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        assert_eq!(wanted(&go, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        assert_ne!(wanted(&Now { heavy: true, ..go }, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        // The firmest there is: strengths stay within the pad's 8.
        for b in 0..=5 {
            if let Trigger::Slope { start_strength, end_strength, .. } = t::brake(BRAKE, b, 0) {
                assert!(start_strength <= 8 && end_strength <= 8 && start_strength <= end_strength, "{b}");
            }
        }
    }

    #[test]
    fn a_kickdown_taps_once_per_push_past_the_notch() {
        let mut k = Kick::default();
        let at = |p: f32| (p * 255.0 / 100.0).round() as u8;
        // Resting at the notch (70%, zone 7), then pushed through.
        assert!(!k.step(at(72.0), Some(7), 0));
        assert!(k.step(at(90.0), Some(7), 10));
        assert!(k.step(at(95.0), Some(7), 100));
        assert!(!k.step(at(95.0), Some(7), 140), "only a moment");
        assert!(!k.step(at(84.0), Some(7), 500), "held down: no more");
        // Back below the notch, then through again: once more.
        assert!(!k.step(at(50.0), Some(7), 600));
        assert!(k.step(at(88.0), Some(7), 700));
        // No notch, or out of the car: nothing, and it starts afresh.
        assert!(!k.step(at(100.0), None, 710));
        assert!(!k.step(at(100.0), Some(7), 720), "from full gas on getting in: no tap");
        // The notch at 90%: the very end of the pull is past it.
        let mut k = Kick::default();
        assert!(!k.step(at(92.0), Some(9), 0));
        assert!(k.step(at(100.0), Some(9), 10));
    }

    #[test]
    fn by_default_the_gas_is_free_for_half() {
        let off = Some(Trigger::Off);
        let pedal = Some(t::encode(Trigger::Feedback { position: 5, strength: 1 }));
        for titles in [[Some(BRAKE), Some(NOTCH)], [off, Some(NOTCH)], [off, off]] {
            let now = Now { titles, in_vehicle: true, ..Now::default() };
            // L2: the brake, or the same pedal backwards.
            let [l2, r2] = wanted(&now, Style::Enhanced, Options::default());
            assert_eq!((l2 != Some(FREE), r2), (true, pedal));
            let [_, r2] = wanted(&now, Style::Enhanced, Options { throttle: 0, ..Options::default() });
            assert_eq!(r2, Some(FREE), "off: free");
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
        assert_eq!(enhanced(ride)[1], grip(4), "light from half by default");
        assert_eq!(grip(1), Some(t::encode(Trigger::Feedback { position: 1, strength: 1 })));
        // Light, medium, strong, light from half: each another one at every strength.
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let all = [0, 1, 2, 3, 4].map(|bike_throttle| wanted(&ride, Style::Enhanced, Options { bike_throttle, strength: [strength; 3], ..Options::default() })[1].unwrap());
            assert_eq!((all[0], all[1], all[4]), (FREE, grip(1).unwrap(), t::encode(Trigger::Feedback { position: 5, strength: 1 })));
            assert!((0..5).all(|i| (0..i).all(|j| all[i] != all[j])), "{strength:?}: {all:?}");
        }
        assert_eq!(enhanced(Now { titles: [Some(Trigger::Off); 2], ..ride })[1], grip(4), "always there, not only with the notch");
        assert!(enhanced(ride)[0] != Some(FREE));
        let pushed = Now { rolls: Rolls::Back, ..ride };
        assert_eq!(enhanced(pushed), [Some(FREE), grip(4)], "no resistance backwards");
        assert!(enhanced(Now { kind: Kind::Other, ..pushed })[0] != Some(FREE), "a car's brake stays the title's matter");
        let coasting = Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Forward, ..ride };
        assert_eq!(enhanced(coasting)[0], Some(t::encode(t::brake(Trigger::Off, t::bike_brake(1), 0))), "the lever is there without the title's");
        for (now, lever) in [(ride, true), (coasting, true), (car, true), (pushed, false)] {
            let [l2, r2] = enhanced(Now { kind: Kind::Bicycle, ..now });
            assert_eq!((l2 != Some(FREE), r2), (lever, Some(t::encode(t::THROTTLE))), "a brake and pedals");
            let off = Options { pedals: 0, ..made() };
            assert_eq!(wanted(&Now { kind: Kind::Bicycle, ..now }, Style::Enhanced, off), [l2, Some(FREE)]);
            // An electric scooter: both free to half, then lighter than a car's.
            let scooter = Now { kind: Kind::Bicycle, scooter: true, ..now };
            let [l2, r2] = enhanced(scooter);
            assert_eq!(l2, Some(if lever { [0x21, 0xE0, 3, 0, 0, 0x20, 0x09, 0, 0, 0, 0] } else { FREE }));
            assert_eq!((l2 != Some(FREE), r2), (lever, Some([0x21, 0xE0, 3, 0, 0, 0, 0, 0, 0, 0, 0])));
            assert_eq!(wanted(&scooter, Style::Enhanced, Options { pedals: 2, ..made() }), [l2, r2], "a motor: no pedals to get going");
            assert_eq!(wanted(&scooter, Style::Enhanced, Options { pedals: 0, bike_brake: 0, ..Options::default() }), [Some(FREE); 2]);
            // The pedals by its speed: lighter with each step, at any strength; light at last.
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
        let light = Options { slow_throttle: true, throttle: 0, ..Options::default() };
        let gentle = Now { launch: false, slow: true, ..go };
        assert_eq!(enhanced(Now { slow: true, ..go })[1], Some(t::encode(t::LAUNCH)));
        // The gas only while pulling away: L2 too, where that is the gas backwards.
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
        assert_eq!(wanted(&gentle, Style::Enhanced, Options { throttle: 0, ..Options::default() })[1], Some(FREE), "off unless asked for");
        let off = Options { launch: 0, throttle: 0, ..Options::default() };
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
        let pulse = |bike_abs, strength| {
            let o = Options { bike_abs, strength, ..Options::default() };
            wanted(&Now { abs: true, rolls: Rolls::Forward, ..bike }, Style::Enhanced, o)[0].unwrap()
        };
        let levels = [0, 1, 2, 3].map(|n| pulse(n, [Strong; 3]));
        assert!(levels[0][0] == 0x21 && levels[1..].iter().all(|b| b[0] == 0x26));
        assert!(levels[1] != levels[2] && levels[2] != levels[3]);
        assert_eq!(levels[3], pulse(3, [Weak; 3]));
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        let r2 = [1, 2, 3].map(|launch| wanted(&go, Style::Enhanced, Options { launch, ..Options::default() })[1].unwrap());
        assert!(r2.iter().all(|b| b[0] == 0x26) && r2[0] != r2[1] && r2[1] != r2[2]);
        // A motorcycle's brake lever is one step lighter than a car's pedal: its medium equals a car's light.
        assert_eq!([2, 3].map(|l| t::brake(BRAKE, t::bike_brake(l), 0)), [1, 2].map(|l| t::brake(BRAKE, l, 0)));
        assert!(matches!(t::brake(Trigger::Off, t::bike_brake(1), 0), Trigger::Slope { end_strength: 2, .. }), "light: lighter than any car's");
        // The brakes apart.
        let none = Options { bike_brake: 0, ..Options::default() };
        assert_eq!([car, bike].map(|n| wanted(&n, Style::Enhanced, none)[0] == Some(FREE)), [false, true]);
        // The minigame is not touched by any strength.
        let play = Now { titles: [None, Some(t::HOTWIRE)], ..car };
        assert_eq!(get(&play, [Weak; 3]), [None, Some(t::encode(t::HOTWIRE))]);
    }

    /// The driver shoots with the bumpers.
    #[test]
    fn the_gas_can_be_the_games_own() {
        let game = Some(t::encode(NOTCH));
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let bike = Now { kind: Kind::Motorcycle, ..car };
        for strength in [t::Intensity::Weak, t::Intensity::Medium, t::Intensity::Strong] {
            let o = Options { throttle: t::GAMES, bike_throttle: t::GAMES, strength: [strength; 3], ..made() };
            let get = |now: &Now| wanted(now, Style::Enhanced, o);
            assert_eq!([car, bike].map(|now| get(&now)[1]), [game; 2], "as it is, whatever the strength");
            // Where the title sends R2 nothing there is nothing; its start stays its start.
            for title in [None, Some(Trigger::Off)] {
                assert!([car, bike].iter().all(|&now| get(&Now { titles: [now.titles[0], title], ..now })[1].is_none_or(|b| b[0] == FREE[0])));
            }
            // L2 driving backwards is as R2, a car's and a jet ski's.
            let back = |kind, jetski| get(&Now { titles: [Some(Trigger::Off), Some(NOTCH)], rolls: Rolls::Back, kind, jetski, ..car })[0];
            assert_eq!((back(Kind::Other, false), back(Kind::Motorcycle, true)), (game, game));
            // The limiter's notch takes its place, as over a free pedal.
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
        // No effect from the title, as observed in the Dodo.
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
        // A helicopter's rotor, rougher. Wherever they play (a plane's from 70% of the pull, a
        // helicopter's from a quarter) each level is felt, and is another one than the next.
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

    /// A jet ski: the brake lever going forward, the gas's spring on L2 backwards.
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
        // Each its own option: light from half, light, medium, firm, on both; off is the game's
        // own, whatever the boats' lever is.
        let push = |position, strength| [Some(t::encode(Trigger::Feedback { position, strength })); 2];
        let levels = [push(5, 1), push(1, 1), push(1, 3), push(1, 5)];
        let game = [BRAKE, NOTCH].map(|title| Some(t::encode(title)));
        assert_eq!([canoe, float].map(enhanced), [levels[0]; 2], "light from half by default");
        for (level, both) in (1..).zip(levels) {
            let (one, other) = (Options { kayak: level, inflatable: 0, ..made() }, Options { inflatable: level, kayak: 0, ..made() });
            assert_eq!((wanted(&canoe, Style::Enhanced, one), wanted(&float, Style::Enhanced, one)), (both, game));
            assert_eq!((wanted(&canoe, Style::Enhanced, other), wanted(&float, Style::Enhanced, other)), (game, both));
        }
        let off = Options { kayak: 0, inflatable: 0, ..made() };
        assert_eq!(wanted(&Now { titles: [None; 2], ..canoe }, Style::Enhanced, off), [None; 2]);
        // The inflatables' buzz: R2 held throbs, let go it is free; L2 the game's.
        let throb = |level, now: &Now| wanted(now, Style::Enhanced, Options { inflatable: level, ..made() });
        assert_eq!([5, 6].map(|level| throb(level, &float)), [2, 3].map(|n| [game[0], Some(t::encode(t::buzz(t::PADDLE, n)))]));
        assert_eq!(throb(5, &Now { pulls: [0; 2], ..float }), [game[0], Some(FREE)]);
        // A weapon there: as in any boat.
        let gun = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let armed = Now { titles: [Some(AIM), Some(gun)], ..boat };
        // Also between two shots, when the title lets R2 go but L2 aims.
        let between = Now { titles: [Some(AIM), Some(Trigger::Off)], group: t::group::SHOTGUN, pulls: [255, 200], ..boat };
        for (now, as_boat) in [armed, between].into_iter().flat_map(|now| [(Now { kayak: true, ..now }, now), (Now { inflatable: true, ..now }, now)]) {
            assert_eq!(wanted(&now, Style::Enhanced, Options { kayak: 4, inflatable: 5, ..made() }), enhanced(as_boat));
        }
        // With no gun in hand such an effect on L2 is the kayak's own: the option goes over it.
        assert_eq!(enhanced(Now { titles: [Some(AIM), Some(Trigger::Off)], ..canoe }), levels[0]);
        let o = made();
        let r2 = wanted(&Now { airboat: true, ..boat }, Style::Enhanced, o)[1];
        assert_eq!(r2, Some(t::encode(t::long_lever(o.boat_throttle).unwrap())));
        assert_ne!(r2, wanted(&boat, Style::Enhanced, o)[1]);
        assert_eq!(t::long_lever(0), None);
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
        // The lever on both, light from half by default: ahead on R2, astern on L2.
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
        // Shooting from it, and its start.
        let gun = Now { titles: [Some(AIM), Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::PISTOL, ..boat };
        assert_eq!(get(&gun, o), [Some(t::encode(t::aim_of(gun.group))), Some(t::encode(t::weapon_profile(gun.group).unwrap().r2))]);
        assert_eq!(get(&Now { starting: Some(Start::Car([false; 2])), ..go }, o), [Some(t::encode(t::START_CAR[0])); 2]);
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
            Now { refuel: true, ..held },
            Now { shut_off: true, ..held },
            Now { gym: Some(set), titles: [Some(lift); 2], ..held },
            Now { gym: Some(crate::gym::Lifting { struggle: true, ..set }), titles: [Some(lift); 2], ..held },
            Now { titles: [Some(Trigger::Off), Some(Trigger::Feedback { position: 3, strength: 4 })], ..held },
        ] {
            for refuel in [o.refuel, 0] {
                let both = |hands| wanted(&Now { hands, ..with }, Style::Enhanced, Options { hands_beat: 2, refuel, refuel_lever: 0, ..o });
                assert_eq!(both(true), both(false), "{with:?}");
                assert_ne!(both(true)[1], get(held, o), "{with:?}");
            }
        }
    }

    /// A parachute's lines: L2 the left one, R2 the right one, heavier the further.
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
        // From the first zone on each is another one, by halfway by two of eight.
        let at = |i: usize, zone| force(lines[i][0].unwrap(), zone);
        assert!((2..10).all(|z| at(0, z) < at(1, z) && at(1, z) < at(2, z)) && (5..10).all(|z| at(0, z) + 2 <= at(1, z) && at(1, z) + 2 <= at(2, z)), "{lines:?}");
        let jolts = [0, 1, 2, 3].map(|chute_jolt| get(Now { opens: true, ..hangs }, Options { chute_jolt, ..o }));
        assert_eq!((jolts[0], jolts[2]), (lines[0], [Some(t::encode(t::canopy(2))); 2]));
        assert!(jolts[1] != jolts[2] && jolts[2] != jolts[3] && jolts[1][0].unwrap()[0] == 0x26);
        // Regardless of the weapon in hand and of the strength configured for weapons.
        let gun = Now { titles: [None, Some(Trigger::Weapon { start: 2, end: 6, strength: 3 })], group: t::group::SMG, ..hangs };
        assert_eq!(get(gun, Options { strength: [t::Intensity::Weak; 3], ..o }), lines[0]);
        // Not in the pause menu, nor in a vehicle, nor when off; L1 is no weapon wheel there.
        let free = [Some(FREE); 2];
        assert_eq!(get(Now { wheel: true, ..hangs }, o), lines[0]);
        assert_eq!(get(Now { paused: true, opens: true, ..hangs }, o), free);
        assert_eq!(get(Now { opens: true, ..hangs }, Options { chute: 0, chute_jolt: 0, ..o }), free);
        assert_eq!(get(hangs, Options { chute: 0, ..o }), free);
        let asked = Now { titles: [Some(Trigger::Feedback { position: 2, strength: 4 }); 2], ..hangs };
        assert_eq!(get(asked, Options { chute: 0, ..o }), free, "off is off, whatever the title asks");
        assert_eq!(get(Now { group: t::group::SMG, ..asked }, Options { chute: 0, ..o }), free);
        assert_eq!(get(asked, o), lines[0]);
        let car = Now { in_vehicle: true, titles: [Some(BRAKE), Some(NOTCH)], ..Now::default() };
        assert_eq!(get(Now { chute: true, opens: true, ..car }, o), get(car, o));
        assert_eq!(wanted(&hangs, Style::Off, o), free);
        assert_eq!(wanted(&hangs, Style::Game, o), [None; 2]);
    }

    /// The sticky bomb: a button under R2, down with a click and up with a push.
    #[test]
    fn the_sticky_bomb_is_a_button() {
        let bomb = Now { titles: [Some(Trigger::Off); 2], group: t::group::THROWN, hash: t::STICKY, ..Now::default() };
        let (up, down) = (enhanced(bomb), enhanced(Now { armed: true, ..bomb }));
        assert_eq!((up[1], down[1]), (Some(t::encode(t::sticky_r2(false))), Some(t::encode(t::sticky_r2(true)))));
        assert!(up[1] != down[1] && up[0] == down[0] && down[1] != Some(FREE));
        assert_eq!(wanted(&bomb, Style::Enhanced, Options { sticky: false, ..made() })[1], Some(FREE));
        assert_eq!(enhanced(Now { paused: true, armed: true, ..bomb }), [Some(FREE); 2]);
        assert_eq!(enhanced(Now { armed: true, wheel: true, ..bomb })[1], Some(FREE));
        // Down from the click on, up when nearly let go.
        let mut held = false;
        let steps = [0, 200, 239, 250, 150, 40, 20, 200].map(|pull| { held = t::sticky_held(held, pull); held });
        assert_eq!(steps, [false, false, false, true, true, true, false, false]);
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
        let o = Options { gym_strength: t::Intensity::Strong, ..Options::default() };
        let hard = Lifting { kind: K::Lift, level: 12, height: 0, struggle: false, tremble: false, gives_way: 0 };
        assert_eq!(get(K::Lift, 0, o), [Some(t::encode(title)); 2], "starts as the title's");
        assert_eq!(Options::default().gym_strength, t::Intensity::Medium, "by default");
        // Off: free, but for the shakes and jolts.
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

    /// Light was 1 of 8 in all of these, which is not perceptible (the pump, pull-ups).
    #[test]
    fn light_can_be_felt_and_is_not_normal() {
        use crate::fishing::{Fishing, STRIKE, Shake};
        use crate::gym::{Kind as K, Lifting};
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, revs: true, pulls: [0, 255], ..Now::default() };
        let set = Lifting { kind: K::Lift, level: 6, height: 1, struggle: false, tremble: false, gives_way: 0 };
        let gym = |set| Now { titles: [Some(Trigger::Off); 2], gym: Some(set), ..Now::default() };
        let fish = |shake| Now { titles: [Some(Trigger::Off), Some(STRIKE)], fishing: Some(Fishing { hold: [Trigger::Off, STRIKE], shake: Some(shake) }), ..Now::default() };
        // How strong it is at the end of the pull, and how fast.
        let felt = |now: &Now, slot: usize, level: u8| {
            let o = Options { burnout: level, landing: level, rev_limit: level, bike_rev_limit: level, boat_engine: level, gym_buzz: level, gym_hit: level, bite: level, ..Options::default() };
            let b = wanted(now, Style::Enhanced, o)[slot].unwrap();
            assert!(b[0] == 0x26 && b[2] & 2 != 0, "{b:?}");
            ((u32::from_le_bytes([b[3], b[4], b[5], b[6]]) >> 27 & 7) + 1, b[9])
        };
        for (what, now, slot, light, normal) in [
            ("burnout", Now { burnout: true, ..car }, 1, (2, 18), (3, 28)),
            ("a landing", Now { landed: true, ..car }, 1, (3, 9), (4, 9)),
            ("the rev limiter", Now { rev_limit: true, ..car }, 1, (2, 13), (3, 20)),
            ("a motorcycle's", Now { rev_limit: true, kind: Kind::Motorcycle, ..car }, 1, (2, 13), (3, 20)),
            ("a boat's engine", Now { launch: true, kind: Kind::Boat, ..car }, 1, (2, 14), (2, 22)),
            ("too heavy", gym(Lifting { struggle: true, ..set }), 0, (2, 20), (3, 30)),
            ("nothing left", gym(Lifting { gives_way: 2, ..set }), 0, (3, 12), (5, 12)),
            ("tired", gym(Lifting { tremble: true, ..set }), 0, (2, 13), (2, 20)),
            ("the bar", Now { titles: [Some(Trigger::Off); 2], hit: true, ..Now::default() }, 0, (4, 14), (7, 14)),
            ("a nibble", fish(Shake::Nibble), 0, (2, 20), (2, 20)),
            ("a bite", fish(Shake::Bite), 0, (4, 12), (7, 12)),
            ("a fish that pulls", fish(Shake::Pull), 0, (4, 8), (7, 8)),
        ] {
            let all = [1, 2, 3].map(|level| felt(&now, slot, level));
            assert_eq!((all[0], all[1]), (light, normal), "{what}");
            assert!(all[0].0 >= 2 && all[1].0 < all[2].0 && (all[0] != all[1] || what == "a nibble"), "{what}: {all:?}");
        }
        // Nowhere in the pull is a light one stronger than a normal, or gone where that is.
        for effect in [t::BURNOUT, t::REV_LIMIT, t::STRUGGLE, t::JERK, t::TREMBLE, t::HIT, t::BITE, t::PULL, t::NIBBLE, t::BOAT_ENGINE] {
            let zones = |level| if let Trigger::MultiVibration { amplitudes, .. } = t::buzz(effect, level) { amplitudes } else { unreachable!() };
            assert!(zones(1).iter().zip(zones(2)).all(|(&l, n)| l <= n && (l > 0) == (n > 0) && (n < 2 || l >= 2)), "{effect:?}");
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
}
