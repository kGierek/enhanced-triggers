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
        self.at.is_some_and(|at| ms.wrapping_sub(at) < KICK_MS)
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
    /// The gun's catalog firing mode (None: not a gun).
    pub fire_mode: Option<crate::weapon_catalog::FireMode>,
    /// The measured fire rate of a full-auto gun (0: use the group preset).
    pub fire_hz: u8,
    /// A semi-auto shot's single kick is on now.
    pub shot_pulse: bool,
    /// A three-round burst's 10 Hz kick is on now.
    pub burst_pulse: bool,
    /// A full-auto gun fired just now.
    pub auto_firing: bool,
    /// The car slows down hard with L2 down.
    pub hard_brake: bool,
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
    /// The modified R2 kick's frequency (0: the author's LIMIT, fixed 45 Hz).
    pub limit_hz: u8,
    /// The vehicle is being refuelled: the pump is in his hand.
    pub refuel: bool,
    /// The tank has just filled up: the nozzle shuts off.
    pub shut_off: bool,
    /// The vehicle stands and the title has taken the controls away (a menu, a scene).
    pub held_up: bool,
    /// A gear change in progress: its phase, and whether it went up.
    pub shift: Option<(crate::ride::Phase, bool)>,
    /// Pulling away hard with L2, backwards (a fast car).
    pub launch_back: bool,
}

/// `bytes` with the first `percent` of the trigger's travel left free: the pad
/// has ten zones of 10% each, so any other share rounds up to the next tenth.
fn free_travel(mut bytes: Bytes, percent: u8) -> Bytes {
    let start = usize::from((percent.min(100) + 9) / 10);
    if start == 0 {
        return bytes;
    }
    if start >= 10 {
        return FREE;
    }
    if !matches!(bytes[0], 0x21 | 0x26) {
        return bytes;
    }
    let cleared = (1u16 << start) - 1;
    let active = u16::from_le_bytes([bytes[1], bytes[2]]) & !cleared;
    if active == 0 {
        return FREE;
    }
    let keep = !((1u32 << (3 * start)) - 1);
    let force = u32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]) & keep;
    bytes[1..3].copy_from_slice(&active.to_le_bytes());
    bytes[3..7].copy_from_slice(&force.to_le_bytes());
    bytes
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
            Some(Shake::Nibble) if options.bite > 0 => [buzz(t::NIBBLE); 2],
            Some(Shake::Bite) if options.bite > 0 => [buzz(t::BITE); 2],
            Some(Shake::Pull) if options.bite > 0 => [buzz(t::PULL), Some(FREE)],
            Some(Shake::Snip) if options.line_cut => [Some(t::encode(t::SNIP)); 2],
            _ if options.rod => fishing.hold.map(|effect| Some(t::encode(effect))),
            _ => now.titles.map(|title| title.map(t::encode)),
        };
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
    let options = if two_wheels {
        Options {
            brake: t::bike_brake(options.bike_brake),
            brake_buzz: options.bike_brake_buzz,
            gear_shift: options.bike_gear_shift,
            gear_brake: options.bike_gear_brake,
            ..options
        }
    } else {
        options
    };
    // A boat has no brake, and its own throttle.
    let options = if boat { Options { throttle: 0, slow_throttle: false, launch: options.boat_engine, ..options } } else { options };
    let options = if boat && options.boat_free { Options { brake: 0, reverse: false, ..options } } else { options };
    // A truck or a bus brakes heavier, if chosen; never more than the pad has.
    let options = if now.heavy && now.kind == Kind::Other && options.brake > 0 { Options { brake: options.brake + options.heavy_brake, ..options } } else { options };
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
            let grip = t::bike_throttle(options);
            let notch = t::grip_notch(grip, Options { notch: options.bike_notch, notch_zone: options.bike_zone, ..options });
            raw[1] = Some(notch.or(grip).map_or(FREE, t::encode));
        } else if boat && idle(&raw[1]) {
            let lever = t::bike_throttle(Options { bike_throttle: options.boat_throttle, ..options });
            raw[1] = Some(lever.map_or(FREE, t::encode));
        } else if idle(&raw[1]) && let Some(pedal) = t::throttle(options) {
            raw[1] = Some(t::encode(pedal));
        }
        // The PS5 speed limiter's notch on a car's R2, where R2 is a pedal.
        let pedal = t::throttle(options).map(t::encode);
        if now.in_vehicle && now.kind == Kind::Other && (idle(&raw[1]) || raw[1] == pedal)
            && let Some(notch) = t::limit_notch(options, pedal.is_some())
        {
            raw[1] = Some(t::encode(if now.kickdown && options.kickdown > 0 { t::kickdown(options.kickdown) } else { notch }));
        }
        // A motorcycle at full gas: the same tap, without a notch.
        if bike && now.kickdown && options.bike_kickdown > 0 && now.starting.is_none() && now.titles[1] != Some(t::STARTING) {
            raw[1] = Some(t::encode(t::kickdown(options.bike_kickdown)));
        }
        if !braking && !bike && options.reverse && idle(&raw[0]) && let Some(pedal) = t::throttle(options) {
            raw[0] = Some(t::encode(pedal));
        }
        // L2 driving a car backwards: a notch too, if chosen.
        let back_pedal = t::throttle(options).map(t::encode);
        if !braking && options.reverse && now.in_vehicle && now.kind == Kind::Other && (idle(&raw[0]) || raw[0] == back_pedal)
            && let Some(notch) = t::limit_notch(Options { notch: options.reverse_notch, notch_zone: options.reverse_zone, ..options }, back_pedal.is_some())
        {
            raw[0] = Some(t::encode(notch));
        }
        // The brake kick: my preset comes from the car's own slowdown (12 Hz)
        // with its own strength, the author's from L2 held at its end (30 Hz).
        // A motorcycle pushed back or standing has none.
        let mine_brake = if bike { options.bike_kick_mine } else { options.car_kick_mine };
        let (brake_kick, brake_effect, brake_level) = if mine_brake {
            (now.hard_brake, t::BRAKE_END_MOD, if bike { options.bike_l2_kick } else { options.car_l2_kick })
        } else {
            (now.brake_at_end, t::BRAKE_END, options.brake_buzz)
        };
        // My preset does not depend on the title sending a brake effect (a
        // motorcycle may not), only on the car actually slowing hard with L2.
        let could_kick = if mine_brake {
            now.in_vehicle && matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none()
        } else {
            braking
        };
        let bike_blocked = if mine_brake { bike && now.rolls == Rolls::Back } else { bike && now.rolls != Rolls::Forward };
        if could_kick && options.brake > 0 && brake_level > 0 && brake_kick && !bike_blocked {
            raw[0] = Some(t::encode(t::buzz(brake_effect, brake_level)));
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
        // A bus or a truck hardly spins its wheels: no buzz for pulling away there.
        let launch = if bike { options.bike_launch } else { options.launch };
        if now.launch && launch > 0 && now.starting.is_none() && !(now.heavy && now.kind == Kind::Other) {
            raw[1] = Some(t::encode(t::buzz(if boat { t::BOAT_ENGINE } else { t::LAUNCH }, launch)));
        }
        // Pulling away hard backwards: L2, as the gas then.
        if now.launch_back && options.back_launch > 0 && now.starting.is_none() && !braking && now.kind == Kind::Other && !now.heavy {
            raw[0] = Some(t::encode(t::buzz(t::LAUNCH, options.back_launch)));
        }
        // Off the ground: the wheels turn free, and nothing brakes. Down again: a jolt.
        // Cars only: a motorcycle's wheelie has a wheel off the ground too.
        if now.kind == Kind::Other && now.starting.is_none() {
            if now.airborne && options.air_free {
                raw = [Some(FREE); 2];
            }
            if now.landed && options.landing > 0 {
                raw = [Some(t::encode(t::buzz(t::LANDING, options.landing))); 2];
            }
        }
        // Wheels spinning in place: the pedal that spins them shakes, L2 when reversing.
        if now.burnout && options.burnout > 0 && matches!(now.kind, Kind::Other | Kind::Motorcycle) && now.starting.is_none() {
            let slot = if !bike && !braking && now.pulls[0] > now.pulls[1] { 0 } else { 1 };
            raw[slot] = Some(t::encode(t::buzz(t::BURNOUT, options.burnout)));
        }
        // A gear change: R2 shifting up; shifting down, the pedal held deeper.
        if let Some((phase, _)) = now.shift
            && matches!(now.kind, Kind::Other | Kind::Motorcycle)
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
            if now.limit_hz > 0 {
                let level = if bike { options.bike_r2_kick } else { options.car_r2_kick };
                if level > 0 && let Trigger::MultiVibration { amplitudes, .. } = t::LIMIT {
                    let bounce = Trigger::MultiVibration { frequency: now.limit_hz, amplitudes };
                    raw[1] = Some(t::encode(t::buzz(bounce, level)));
                }
            } else {
                raw[1] = Some(t::encode(t::LIMIT));
            }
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
    } else {
        // Fire rate from the live magazine: a full-auto gun's continuous buzz
        // takes the measured frequency; a semi-auto gun kicks once per shot
        // instead of buzzing for as long as the title keeps the vibration on.
        if let Some(mode) = now.fire_mode {
            if mode.automatic() {
                // Dynamic measurement wins when it has a value; otherwise the
                // per-weapon preset, else the weapon-group preset.
                let preset = if options.weapon_fire_preset { crate::weapon_catalog::full_auto_hz(now.hash) } else { None };
                let target_hz = if now.fire_hz != 0 { now.fire_hz } else { preset.unwrap_or(0) };
                let mut has_vibration = false;
                if let Some(bytes) = raw[1].as_mut()
                    && bytes[0] == 0x26
                {
                    has_vibration = true;
                    if target_hz != 0 {
                        bytes[9] = target_hz;
                    }
                }
                if !has_vibration
                    && now.auto_firing
                    && let Some(kick) = t::auto_kick(options, target_hz, now.group)
                {
                    raw[1] = Some(t::encode(kick));
                }
            } else if t::weapon_profile(now.group).is_some() {
                let burst = mode == crate::weapon_catalog::FireMode::Burst;
                if burst && now.burst_pulse && options.weapon_fire_preset {
                    if let Some(kick) = t::burst_kick(options) {
                        raw[1] = Some(t::encode(kick));
                    } else if options.weapon_fire_preset && options.weapons != 3 && raw[1].is_some_and(|b| b[0] == 0x26) {
                        raw[1] = Some(t::encode(t::pull_for(now.group, options)));
                    }
                } else if !burst && now.shot_pulse && options.bursts > 0 {
                    if let Some(kick) = t::single_kick(options, now.group) {
                        raw[1] = Some(t::encode(kick));
                    }
                } else if (options.weapon_fire_preset || options.fire_rate_kick) && options.weapons != 3 && raw[1].is_some_and(|b| b[0] == 0x26) {
                    raw[1] = Some(t::encode(t::pull_for(now.group, options)));
                }
            }
        }
        if options.throw_click && idle(&raw[1]) && let Some(click) = t::idle_r2(now.group, now.hash) {
            raw[1] = Some(t::encode(click));
        }
        // Nothing left at all; loading stays free, as the title has it.
        if options.empty_click && now.empty && idle(&raw[1]) && t::weapon_profile(now.group).is_some() {
            raw[1] = Some(t::encode(t::EMPTY));
        }
        if options.wheel_free && now.wheel {
            raw = [Some(FREE); 2];
        }
    }
    // The minigame that starts a car is the title's alone: it is played by feel.
    if now.titles[1] == Some(t::HOTWIRE) {
        raw = now.titles.map(|title| title.map(t::encode));
    }
    // Free travel before anything engages, per trigger, while driving a car or
    // a motorcycle (never during its start).
    if now.in_vehicle && now.starting.is_none() && now.titles[1] != Some(t::HOTWIRE) {
        let (l2, r2) = match now.kind {
            Kind::Motorcycle => (options.bike_l2_free, options.bike_r2_free),
            Kind::Other => (options.car_l2_free, options.car_r2_free),
            _ => (0, 0),
        };
        if l2 > 0 && let Some(bytes) = raw[0] {
            raw[0] = Some(free_travel(bytes, l2));
        }
        if r2 > 0 && let Some(bytes) = raw[1] {
            raw[1] = Some(free_travel(bytes, r2));
        }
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
        wanted(&now, Style::Enhanced, Options { throttle: 1, ..made() })
    }

    /// The options with every strength at full: the effects as they are made (cars are a
    /// third lighter by default).
    fn made() -> Options {
        Options { strength: [t::Intensity::Strong; 3], ..Options::default() }
    }

    /// The title's effects as his probe logged them in game.
    #[test]
    fn the_logged_game_gets_the_pull_requests_triggers() {
        let o = made();
        let pedal = Some(t::encode(t::THROTTLE));
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        assert_eq!(enhanced(car), [Some(t::encode(t::brake(BRAKE, o.brake))), pedal]);
        assert_eq!(enhanced(Now { hard_brake: true, ..car })[0], Some(t::encode(t::BRAKE_END_MOD)));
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
        let on = Options { notch: 1, ..made() };
        assert_eq!(wanted(&car, Style::Enhanced, on)[1], Some(t::encode(t::LIMIT_NOTCH)));
        let pedal = wanted(&car, Style::Enhanced, Options { throttle: 1, ..on })[1];
        assert_eq!(pedal, Some(t::encode(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm_at_80 = Options { notch: 2, notch_zone: 8, ..on };
        assert_eq!(wanted(&car, Style::Enhanced, firm_at_80)[1], Some(t::encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 0, 3, 0]))));
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, on)[1], Some(t::encode(t::LIMIT_NOTCH)), "no tap by default");
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, Options { kickdown: 1, ..on })[1], Some(t::encode(t::kickdown(1))));
        assert_eq!(wanted(&Now { kickdown: true, ..car }, Style::Enhanced, Options { kickdown: 0, ..on })[1], Some(t::encode(t::LIMIT_NOTCH)));
        // Whether it rolls or stands.
        for rolls in [Rolls::Back, Rolls::Unknown] {
            assert_eq!(wanted(&Now { rolls, ..car }, Style::Enhanced, on)[1], Some(t::encode(t::LIMIT_NOTCH)), "{rolls:?}");
        }
        // L2 reversing: its notch only when chosen, never while it brakes.
        let back = Now { titles: [Some(Trigger::Off); 2], ..car };
        assert_eq!(wanted(&back, Style::Enhanced, on)[0], Some(FREE));
        let l2 = Options { reverse_notch: 2, reverse_zone: 4, ..on };
        assert_eq!(wanted(&back, Style::Enhanced, l2)[0], Some(t::encode(Trigger::MultiFeedback([0, 0, 0, 0, 3, 0, 0, 0, 0, 0]))));
        assert_ne!(wanted(&car, Style::Enhanced, l2)[0], wanted(&back, Style::Enhanced, l2)[0], "braking: the brake");
        assert_eq!(wanted(&back, Style::Enhanced, Options { reverse: false, ..l2 })[0], Some(FREE));
        assert_eq!(wanted(&back, Style::Enhanced, l2)[1], wanted(&back, Style::Enhanced, on)[1], "R2 keeps its own zone");
        // A motorcycle's grip gets the notch when chosen: on its grip resistance.
        let ride = Now { kind: Kind::Motorcycle, ..car };
        let d = Options::default();
        let grip_notch = wanted(&ride, Style::Enhanced, Options { bike_notch: 1, ..d })[1];
        // The grip (light: from zone 1 at 1) kept, the bump at 70% two steps above it.
        assert_eq!(grip_notch, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 1, 1, 1, 3, 1, 1]))));
        let firm = wanted(&ride, Style::Enhanced, Options { bike_notch: 2, bike_throttle: 2, ..d })[1];
        assert_eq!(firm, Some(t::encode(Trigger::MultiFeedback([0, 2, 2, 2, 2, 2, 2, 6, 2, 2]))));
        let at_40 = wanted(&ride, Style::Enhanced, Options { bike_notch: 1, bike_zone: 4, ..d })[1];
        assert_eq!(at_40, Some(t::encode(Trigger::MultiFeedback([0, 1, 1, 1, 3, 1, 1, 1, 1, 1]))));
        assert_ne!(wanted(&ride, Style::Enhanced, d)[1], grip_notch, "off by default");
        // A motorcycle at full gas taps, notch or not; not while it starts.
        let bike = Now { kind: Kind::Motorcycle, kickdown: true, ..car };
        let tap = Options { bike_kickdown: 1, ..Options::default() };
        assert_eq!(wanted(&bike, Style::Enhanced, tap)[1], Some(t::encode(t::kickdown(1))));
        assert_ne!(wanted(&bike, Style::Enhanced, Options::default())[1], Some(t::encode(t::kickdown(1))), "none by default without a notch");
        assert_ne!(wanted(&Now { starting: Some(Start::Bike), ..bike }, Style::Enhanced, tap)[1], Some(t::encode(t::kickdown(1))));
        assert_eq!(wanted(&car, Style::Enhanced, Options::default())[1], Some(FREE), "off by default");
        for kind in [Kind::Motorcycle, Kind::Boat, Kind::Plane, Kind::Helicopter, Kind::Bicycle] {
            assert_ne!(wanted(&Now { kind, ..car }, Style::Enhanced, on)[1], Some(t::encode(t::LIMIT_NOTCH)), "{kind:?}");
        }
        assert_ne!(wanted(&Now { launch: true, ..car }, Style::Enhanced, on)[1], Some(t::encode(t::LIMIT_NOTCH)), "pulling away hard");
        assert_eq!(wanted(&Now { in_vehicle: false, titles: [None; 2], ..car }, Style::Enhanced, on), [None; 2]);
        assert_eq!(t::encode(t::LIMIT_NOTCH), [0x21, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0], "VODKA's bytes");
    }

    #[test]
    fn heavy_vehicles_brake_firmer_when_chosen() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let truck = Now { heavy: true, ..car };
        let o = Options { heavy_brake: 1, ..made() };
        let l2 = |now: &Now, o: Options| wanted(now, Style::Enhanced, o)[0];
        assert_eq!(l2(&truck, made()), l2(&truck, o), "firmer by default");
        assert_eq!(l2(&truck, o), Some(t::encode(t::brake(BRAKE, o.brake + 1))));
        assert_eq!(l2(&truck, Options { heavy_brake: 2, ..o }), Some(t::encode(t::brake(BRAKE, o.brake + 2))));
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
        // A motorcycle: burnout on R2 even when L2 is deeper; no brake buzz pushed back.
        let bike_spin = Now { kind: Kind::Motorcycle, burnout: true, pulls: [255, 200], ..car };
        assert_eq!(wanted(&bike_spin, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::BURNOUT, 2))));
        let bike_back = Now { kind: Kind::Motorcycle, brake_at_end: true, rolls: Rolls::Back, ..car };
        assert_ne!(wanted(&bike_back, Style::Enhanced, o)[0], Some(t::encode(t::buzz(t::BRAKE_END, o.bike_brake_buzz))));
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
        // 0.1.113: the station's menu comes up while he still sits in the car, in the
        // scene ("on foot" to the title): both let go, whatever the pump would do.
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
        assert_eq!(wanted(&down, Style::Enhanced, o), [Some(t::encode(t::buzz(t::LANDING, 2))); 2]);
        assert_ne!(wanted(&down, Style::Enhanced, Options { landing: 0, ..o })[0], Some(t::encode(t::buzz(t::LANDING, 2))));
        assert_ne!(wanted(&Now { kind: Kind::Motorcycle, ..air }, Style::Enhanced, o), [Some(FREE); 2], "a wheelie is no flight");
        assert_ne!(wanted(&Now { kind: Kind::Boat, ..down }, Style::Enhanced, o)[1], Some(t::encode(t::buzz(t::LANDING, 2))), "not a boat");
        // Pulling away hard: a car buzzes, a bus does not.
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        assert_eq!(wanted(&go, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        assert_ne!(wanted(&Now { heavy: true, ..go }, Style::Enhanced, o)[1], Some(t::encode(t::LAUNCH)));
        // The firmest there is: strengths stay within the pad's 8.
        for b in 0..=5 {
            if let Trigger::Slope { start_strength, end_strength, .. } = t::brake(BRAKE, b) {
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
        assert_eq!(enhanced(coasting)[0], Some(t::encode(t::brake(Trigger::Off, t::bike_brake(2)))), "the lever is there without the title's");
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
        let at_end = |kind, car_l2, bike_l2, strength| {
            let o = Options { car_l2_kick: car_l2, bike_l2_kick: bike_l2, strength, ..Options::default() };
            wanted(&Now { kind, hard_brake: true, rolls: Rolls::Forward, ..car }, Style::Enhanced, o)[0].unwrap()
        };
        let levels = [0, 1, 2, 3].map(|n| at_end(Kind::Other, n, 0, [Strong; 3]));
        assert!(levels[0][0] == 0x21 && levels[1..].iter().all(|b| b[0] == 0x26));
        assert!(levels[1] != levels[2] && levels[2] != levels[3]);
        assert_eq!(levels[1..], [1, 2, 3].map(|n| at_end(Kind::Motorcycle, 0, n, [Strong; 3])), "the buzz alike; the lever is lighter");
        assert_eq!(levels[2], t::encode(t::BRAKE_END_MOD));
        assert_eq!(levels[3], at_end(Kind::Other, 3, 0, [Weak; 3]));
        let go = Now { titles: [Some(Trigger::Off); 2], launch: true, ..car };
        let r2 = [1, 2, 3].map(|launch| wanted(&go, Style::Enhanced, Options { launch, ..Options::default() })[1].unwrap());
        assert!(r2.iter().all(|b| b[0] == 0x26) && r2[0] != r2[1] && r2[1] != r2[2]);
        // A motorcycle's lever a step lighter than a car's pedal: his medium a car's light.
        assert_eq!([2, 3].map(|l| t::brake(BRAKE, t::bike_brake(l))), [1, 2].map(|l| t::brake(BRAKE, l)));
        assert!(matches!(t::brake(Trigger::Off, t::bike_brake(1)), Trigger::Slope { end_strength: 2, .. }), "light: lighter than any car's");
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
        // Nothing from the title, as in his Dodo.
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

    /// He had a grenade in hand and zoomed the map: its click was there.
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

    #[test]
    fn fire_rate_drives_the_buzz_and_semi_auto_kicks_once() {
        use crate::weapon_catalog::FireMode;
        let o = Options::default();
        let semi = Now {
            titles: [Some(AIM), Some(Trigger::Vibration { position: 0, amplitude: 5, frequency: 13 })],
            group: t::group::PISTOL,
            hash: 0x5875_B5DC,
            fire_mode: Some(FireMode::SemiAuto),
            ..Now::default()
        };
        let between = wanted(&semi, Style::Enhanced, o)[1].unwrap();
        assert_ne!(between[0], 0x26, "no continuous buzz between semi-auto shots");
        let kicked = wanted(&Now { shot_pulse: true, ..semi }, Style::Enhanced, o)[1].unwrap();
        assert_eq!((kicked[0], kicked[9]), (0x26, 14), "one kick on the shot");
        let auto = Now {
            titles: [Some(AIM), Some(Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 })],
            group: t::group::RIFLE,
            hash: 0x298D_4E30,
            fire_mode: Some(FireMode::FullAuto),
            fire_hz: 9,
            ..Now::default()
        };
        let buzz = wanted(&auto, Style::Enhanced, o)[1].unwrap();
        assert_eq!((buzz[0], buzz[9]), (0x26, 9), "measured fire rate replaces the preset");
    }

    #[test]
    fn a_full_auto_gun_with_no_title_vibration_gets_a_measured_buzz() {
        use crate::weapon_catalog::FireMode;
        let o = Options::default();
        let k17 = Now {
            group: t::group::PISTOL,
            hash: 0x58A6_DAA2,
            fire_mode: Some(FireMode::FullAuto),
            auto_firing: true,
            ..Now::default()
        };
        let buzz = wanted(&k17, Style::Enhanced, o)[1].unwrap();
        assert_eq!((buzz[0], buzz[9]), (0x26, 15), "per-weapon preset before measured");
        let buzz = wanted(&Now { fire_hz: 16, ..k17 }, Style::Enhanced, o)[1].unwrap();
        assert_eq!((buzz[0], buzz[9]), (0x26, 16), "measured rate wins");
        let off = Options { weapon_fire_preset: false, ..o };
        let buzz = wanted(&k17, Style::Enhanced, off)[1].unwrap();
        assert_eq!((buzz[0], buzz[9]), (0x26, 14), "group preset when per-weapon presets are off");
        // Its pull stays a pistol's: the old SMG preset is gone.
        let pull = Trigger::Weapon { start: 3, end: 5, strength: 5 };
        let drawn = Now { titles: [Some(AIM), Some(pull)], group: t::group::PISTOL, hash: 0x58A6_DAA2, fire_mode: Some(FireMode::FullAuto), ..Now::default() };
        assert_eq!(wanted(&drawn, Style::Enhanced, o)[1], Some(t::encode(t::weapon_profile(t::group::PISTOL).unwrap().r2)));
    }

    #[test]
    fn semi_auto_and_burst_feedback_follow_the_preset_switch() {
        use crate::weapon_catalog::FireMode;
        let o = Options::default();
        let vibe = Some(Trigger::Vibration { position: 0, amplitude: 5, frequency: 13 });
        let burst = Now {
            titles: [Some(AIM), vibe],
            group: t::group::PISTOL,
            hash: 0xB46F_4EFE,
            fire_mode: Some(FireMode::Burst),
            burst_pulse: true,
            ..Now::default()
        };
        let kicked = wanted(&burst, Style::Enhanced, o)[1].unwrap();
        assert_eq!((kicked[0], kicked[9]), (0x26, 10), "three-round burst kick at 10 Hz");
        let between = wanted(&Now { burst_pulse: false, ..burst }, Style::Enhanced, o)[1].unwrap();
        assert_ne!(between[0], 0x26, "no continuous buzz between burst kicks");
        let off = Options { weapon_fire_preset: false, ..o };
        let kept = wanted(&burst, Style::Enhanced, off)[1].unwrap();
        assert_eq!(kept[0], 0x26, "preset off: the title's vibration stays");
        let semi = Now {
            titles: [Some(AIM), vibe],
            group: t::group::RIFLE,
            hash: 0xACBF_3E81,
            fire_mode: Some(FireMode::SemiAuto),
            shot_pulse: true,
            ..Now::default()
        };
        let kicked = wanted(&semi, Style::Enhanced, o)[1].unwrap();
        assert_eq!(kicked[0], 0x26, "semi-auto single kick");
        let between = wanted(&Now { shot_pulse: false, ..semi }, Style::Enhanced, o)[1].unwrap();
        assert_ne!(between[0], 0x26, "no continuous buzz between semi-auto shots");
        let manual = Now { fire_mode: Some(FireMode::Manual), group: t::group::SHOTGUN, hash: 0x73C0_E6BD, ..semi };
        assert_eq!(wanted(&manual, Style::Enhanced, o)[1].unwrap()[0], 0x26, "single-shot kick");
    }

    #[test]
    fn free_travel_leaves_the_start_of_the_pull_free() {
        // Feedback from the start: zones 0-9 at strength 1.
        let all = t::encode(Trigger::Feedback { position: 0, strength: 1 });
        assert_eq!(all[..3], [0x21, 0xFF, 0x03]);
        assert_eq!(free_travel(all, 0), all);
        assert_eq!(free_travel(all, 10)[..3], [0x21, 0xFE, 0x03], "one zone");
        assert_eq!(free_travel(all, 20)[..3], [0x21, 0xFC, 0x03], "two zones");
        assert_eq!(free_travel(all, 50)[..3], [0x21, 0xE0, 0x03]);
        assert_eq!(free_travel(all, 90)[..3], [0x21, 0x00, 0x02], "only the last zone");
        assert_eq!(free_travel(all, 100), FREE);
        assert_eq!(free_travel(all, 5), free_travel(all, 10), "other shares round up to the next tenth");
        // A slope keeps its strengths above the free travel, none below it.
        let slope = t::encode(Trigger::Slope { start: 2, end: 8, start_strength: 2, end_strength: 6 });
        let cut = free_travel(slope, 30);
        assert_eq!(u16::from_le_bytes([cut[1], cut[2]]) & 0x7, 0, "zones 0 to 2 free");
        assert_eq!((cut[3], cut[4] & 1), (0, 0), "zones 0 to 2 strengths cleared");
        assert_eq!(u16::from_le_bytes([cut[1], cut[2]]) & !0x7, u16::from_le_bytes([slope[1], slope[2]]) & !0x7);
        // L2 and R2 independently, per kind; author or modified both get it.
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, rolls: Rolls::Forward, ..Now::default() };
        let o = Options { throttle: 1, ..Options::default() };
        let [l2, r2] = wanted(&car, Style::Enhanced, o);
        assert_ne!(l2, Some(FREE));
        assert_eq!(r2, Some(t::encode(t::THROTTLE)));
        let dead = Options { car_l2_free: 100, car_r2_free: 100, ..o };
        assert_eq!(wanted(&car, Style::Enhanced, dead), [Some(FREE); 2]);
        let half = Options { car_l2_free: 50, car_r2_free: 0, ..o };
        assert_eq!(wanted(&car, Style::Enhanced, half)[1], Some(t::encode(t::THROTTLE)), "only L2 freed");
        // A motorcycle follows its own settings.
        let bike = Now { kind: Kind::Motorcycle, ..car };
        let bike_dead = Options { bike_l2_free: 100, bike_r2_free: 100, ..o };
        assert_eq!(wanted(&bike, Style::Enhanced, bike_dead), [Some(FREE); 2]);
        assert_ne!(wanted(&bike, Style::Enhanced, dead)[1], Some(FREE), "car settings leave the bike alone");
    }

    #[test]
    fn a_hard_stop_buzzes_the_brake_pedal() {
        let car = Now { titles: [Some(BRAKE), Some(NOTCH)], in_vehicle: true, ..Now::default() };
        let o = made();
        assert_eq!(wanted(&car, Style::Enhanced, o)[0], Some(t::encode(t::brake(BRAKE, o.brake))));
        // The modified brake kick: the car's own strength; only a hard stop brings it on.
        assert_eq!(wanted(&Now { hard_brake: true, ..car }, Style::Enhanced, o)[0], Some(t::encode(t::BRAKE_END_MOD)));
        assert_eq!(wanted(&Now { hard_brake: true, ..car }, Style::Enhanced, Options { car_l2_kick: 1, ..o })[0], Some(t::encode(t::buzz(t::BRAKE_END_MOD, 1))));
        assert_ne!(wanted(&Now { hard_brake: true, ..car }, Style::Enhanced, Options { car_l2_kick: 0, ..o })[0], Some(t::encode(t::BRAKE_END_MOD)));
        // A motorcycle's modified kick has its own strength.
        let bike_fwd = Now { kind: Kind::Motorcycle, rolls: Rolls::Forward, hard_brake: true, ..car };
        assert_eq!(wanted(&bike_fwd, Style::Enhanced, Options { car_l2_kick: 3, bike_l2_kick: 1, ..o })[0], Some(t::encode(t::buzz(t::BRAKE_END_MOD, 1))));
        // Pushed back by foot on a motorcycle: no buzz, hard stop or not.
        let bike = Now { kind: Kind::Motorcycle, rolls: Rolls::Back, hard_brake: true, ..car };
        assert_ne!(wanted(&bike, Style::Enhanced, o)[0], Some(t::encode(t::BRAKE_END_MOD)));
        // The author's preset: L2 at its end, at 30 Hz, deceleration ignored; mine ignores L2's end alone.
        let author = Options { car_kick_mine: false, ..o };
        let at_end = Now { brake_at_end: true, ..car };
        assert_eq!(wanted(&at_end, Style::Enhanced, author)[0], Some(t::encode(t::buzz(t::BRAKE_END, o.brake_buzz))));
        assert_eq!(wanted(&Now { hard_brake: true, ..car }, Style::Enhanced, author)[0], Some(t::encode(t::brake(BRAKE, o.brake))));
        assert_eq!(wanted(&at_end, Style::Enhanced, o)[0], Some(t::encode(t::brake(BRAKE, o.brake))));
        // The author's preset for a car leaves a motorcycle's own preset alone.
        let bike_author = Options { bike_kick_mine: false, ..o };
        assert_eq!(wanted(&bike_fwd, Style::Enhanced, bike_author)[0], Some(t::encode(t::brake(BRAKE, t::bike_brake(o.bike_brake)))));
        assert_eq!(wanted(&Now { hard_brake: true, ..car }, Style::Enhanced, bike_author)[0], Some(t::encode(t::BRAKE_END_MOD)));
        // A motorcycle's modified kick does not wait for the title's brake
        // effect, nor for its direction to be known; only rolling back blocks it.
        let bike_unknown = Now { titles: [Some(Trigger::Off); 2], in_vehicle: true, kind: Kind::Motorcycle, rolls: Rolls::Unknown, hard_brake: true, ..Now::default() };
        assert_eq!(wanted(&bike_unknown, Style::Enhanced, o)[0], Some(t::encode(t::BRAKE_END_MOD)));
        let bike_back = Now { rolls: Rolls::Back, ..bike_unknown };
        assert_ne!(wanted(&bike_back, Style::Enhanced, o)[0], Some(t::encode(t::BRAKE_END_MOD)));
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
