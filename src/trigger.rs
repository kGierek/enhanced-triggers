//! The PS5 build's trigger effects as the title builds them, and the
//! DualSense's 11 bytes for each. The kinds and their values (bytes from the
//! object's +0x10) are the PS5 handler's; the encodings are the pad's own.
//! Ported from lobomfz/VIctory-xmem#273 (`pad_effects.rs`, `dualsense.rs`).

/// PS5-style adaptive trigger effect intensity (`LARP_DS_TRIGGER_STRENGTH` and
/// live F10 setting): scales resistance and vibration amplitude while keeping
/// active zones non-zero on `Weak`/`Medium` and cleanly releasing on `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Intensity {
    Strong = 0,
    Medium = 1,
    Weak = 2,
    Off = 3,
}

#[allow(dead_code)] // as in the pull request
impl Intensity {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        let Some(val) = raw.map(str::trim) else {
            return Self::Strong;
        };
        if val.eq_ignore_ascii_case("off")
            || val == "0"
            || val.eq_ignore_ascii_case("false")
            || val.eq_ignore_ascii_case("none")
        {
            return Self::Off;
        }
        if val.eq_ignore_ascii_case("weak") || val.eq_ignore_ascii_case("low") {
            return Self::Weak;
        }
        if val.eq_ignore_ascii_case("medium") || val.eq_ignore_ascii_case("mid") {
            return Self::Medium;
        }
        Self::Strong
    }

    pub(crate) fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Medium,
            2 => Self::Weak,
            3 => Self::Off,
            _ => Self::Strong,
        }
    }

    fn scale_strength(self, strength: u8) -> u8 {
        let s = strength.clamp(1, 8);
        match self {
            Self::Strong => s,
            Self::Medium => ((u16::from(s) * 2 + 1) / 3).clamp(1, 8) as u8,
            Self::Weak => ((u16::from(s) + 1) / 3).clamp(1, 8) as u8,
            Self::Off => 0,
        }
    }
}

/// Scales an encoded 11-byte DualSense trigger payload (`0x21` Feedback,
/// `0x25` Weapon, `0x26` Vibration) by `intensity`.
///
/// - `Strong` returns `effect` unchanged.
/// - `Off` returns `[0; 11]` so the pad loop releases any active trigger (`0x05`).
/// - `Medium` and `Weak` scale each active zone's 1..=8 strength while keeping
///   every active zone >= 1 so active effects never accidentally latch at 0.
pub(crate) fn scale_encoded(mut effect: [u8; 11], intensity: Intensity) -> [u8; 11] {
    if intensity == Intensity::Strong || effect[0] == 0 {
        return effect;
    }
    if intensity == Intensity::Off {
        return [0u8; 11];
    }
    match effect[0] {
        0x21 | 0x26 => {
            let active = u16::from_le_bytes([effect[1], effect[2]]);
            let packed = u32::from_le_bytes([effect[3], effect[4], effect[5], effect[6]]);
            let mut scaled = 0u32;
            for zone in 0..10 {
                if active & (1u16 << zone) != 0 {
                    let s = (((packed >> (3 * zone)) & 7) as u8) + 1;
                    let next = intensity.scale_strength(s);
                    scaled |= u32::from(next.saturating_sub(1) & 7) << (3 * zone);
                }
            }
            effect[3..7].copy_from_slice(&scaled.to_le_bytes());
        }
        0x25 => {
            let s = (effect[3] & 7) + 1;
            effect[3] = intensity.scale_strength(s).saturating_sub(1) & 7;
        }
        _ => {}
    }
    effect
}

/// A trigger effect, as the title describes it (the PS5 build's modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Off,
    /// Resistance from `position` (0-9) on, `strength` 1-8.
    Feedback {
        position: u8,
        strength: u8,
    },
    /// Resistance between `start` (2-7) and `end` (start+1..=8) that gives way.
    Weapon {
        start: u8,
        end: u8,
        strength: u8,
    },
    /// Vibration from `position` (0-9) on.
    Vibration {
        position: u8,
        amplitude: u8,
        frequency: u8,
    },
    /// Resistance per zone, 0-8 each.
    MultiFeedback([u8; 10]),
    /// Vibration per zone, amplitude 0-8 each, at `frequency` Hz.
    MultiVibration {
        frequency: u8,
        amplitudes: [u8; 10],
    },
    /// Resistance rising (or falling) from `start` to `end`.
    Slope {
        start: u8,
        end: u8,
        start_strength: u8,
        end_strength: u8,
    },
}

/// The controller's 11 bytes for `effect`.
pub(crate) fn encode(effect: Trigger) -> [u8; 11] {
    let mut out = [0u8; 11];
    let zones = |out: &mut [u8; 11], mode: u8, strengths: &[u8; 10]| {
        let (mut active, mut force) = (0u16, 0u32);
        for (i, &s) in strengths.iter().enumerate() {
            if s > 0 {
                active |= 1 << i;
                force |= u32::from((s.min(8) - 1) & 7) << (3 * i);
            }
        }
        if active == 0 {
            out[0] = 0x05;
            return;
        }
        out[0] = mode;
        out[1..3].copy_from_slice(&active.to_le_bytes());
        out[3..7].copy_from_slice(&force.to_le_bytes());
    };
    match effect {
        Trigger::Off => out[0] = 0x05,
        Trigger::Feedback { position, strength } => {
            let mut s = [0u8; 10];
            for z in s.iter_mut().skip(usize::from(position.min(9))) {
                *z = strength;
            }
            zones(&mut out, 0x21, &s);
        }
        Trigger::Weapon {
            start,
            end,
            strength,
        } => {
            let (start, end) = (start.clamp(2, 7), end.clamp(start.clamp(2, 7) + 1, 8));
            if strength == 0 {
                out[0] = 0x05;
            } else {
                let mask: u16 = (1 << start) | (1 << end);
                out[0] = 0x25;
                out[1..3].copy_from_slice(&mask.to_le_bytes());
                out[3] = (strength.min(8) - 1) & 7;
            }
        }
        Trigger::Vibration {
            position,
            amplitude,
            frequency,
        } => {
            let mut s = [0u8; 10];
            for z in s.iter_mut().skip(usize::from(position.min(9))) {
                *z = amplitude;
            }
            if frequency == 0 {
                out[0] = 0x05;
            } else {
                zones(&mut out, 0x26, &s);
                if out[0] == 0x26 {
                    out[9] = frequency;
                }
            }
        }
        Trigger::MultiFeedback(s) => zones(&mut out, 0x21, &s),
        Trigger::MultiVibration {
            frequency,
            amplitudes,
        } => {
            if frequency == 0 {
                out[0] = 0x05;
            } else {
                zones(&mut out, 0x26, &amplitudes);
                if out[0] == 0x26 {
                    out[9] = frequency;
                }
            }
        }
        Trigger::Slope {
            start,
            end,
            start_strength,
            end_strength,
        } => {
            let (start, end) = (start.min(8), end.clamp(start.min(8) + 1, 9));
            let slope =
                (f32::from(end_strength) - f32::from(start_strength)) / f32::from(end - start);
            let mut s = [0u8; 10];
            for (i, z) in s.iter_mut().enumerate() {
                let i = i as u8;
                if i >= start {
                    *z = if i <= end {
                        (f32::from(start_strength) + slope * f32::from(i - start)).round() as u8
                    } else {
                        end_strength
                    };
                }
            }
            zones(&mut out, 0x21, &s);
        }
    }
    out
}

/// How the title's trigger effects reach the pad (`LARP_DS_TRIGGER_STYLE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// No trigger effects at all: both triggers free.
    Off,
    /// As the title builds them.
    Game,
    /// A vehicle's L2 and R2 as pedals, and each known weapon's triggers its
    /// own (see [`enhance_on`]); the rest as the title builds it.
    Enhanced,
}

#[allow(dead_code)]
impl Style {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("enhanced") || v == "1" => Self::Enhanced,
            Some(v) if v.eq_ignore_ascii_case("off") => Self::Off,
            _ => Self::Game,
        }
    }
}

/// The title's brake in a vehicle: L2 resistance only past its first zones
/// (the free travel first; the title starts it at zone 5 to 7). Aiming has
/// resistance from the first zone.
pub(crate) fn is_vehicle_brake(effect: Trigger) -> bool {
    matches!(effect, Trigger::MultiFeedback(z)
        if z[..3].iter().all(|&s| s == 0) && z[3..].iter().any(|&s| s > 0))
}

/// [`Options::throttle`] and [`Options::bike_throttle`]: the title's own R2 (requested by YFTX04,
/// issue #1), two stages: free, then 1 of 8 at 70%, then free.
pub(crate) const GAMES: u8 = 9;

/// The R2 notch in a vehicle: one bump in one zone past the middle.
pub(crate) fn is_throttle_notch(effect: Trigger) -> bool {
    matches!(effect, Trigger::MultiFeedback(z)
        if z.iter().filter(|&&s| s > 0).count() == 1 && z[..5].iter().all(|&s| s == 0))
}

/// The [`Style::Enhanced`] options (F10, Triggers page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    /// The triggers with a weapon in hand are this mod's; false: the layer's, as without it.
    pub guns: bool,
    /// Whose triggers cars, motorcycles and bicycles, boats, and aircraft have: 0 free, 1 the layer's, 2 this mod's.
    pub vehicles: [u8; 4],
    /// The weapons' R2 pull: 0 off, 1 light (the same for all), 2 adaptive
    /// (each group its own).
    pub weapons: u8,
    /// Firing vibration: 0 off, 1 light, 2 normal, 3 strong.
    pub bursts: u8,
    /// L2 while aiming: 0 off, 1 light (the same for all), 2 adaptive (heavier
    /// with heavier weapons).
    pub aim: u8,
    /// How strong the resistance and clicks are: of weapons, of cars and all that
    /// is not a two-wheeler, of motorcycles and bicycles. Buzzes have their own.
    pub strength: [Intensity; 3],
    /// A car's brake (L2): 0 off, 1 light, 2 medium, 3 firm; and a two-wheeler's.
    pub brake: u8,
    pub bike_brake: u8,
    /// How many zones more of L2 are free before the brake pushes back (0 to 3), a car's and a
    /// motorcycle's: the first two always are.
    pub brake_from: u8,
    pub bike_brake_from: u8,
    /// L2 pulses while a wheel is about to lock ([`abs`]), a car's and a motorcycle's: 0 off,
    /// 1 light, 2 normal, 3 strong.
    pub abs: u8,
    pub bike_abs: u8,
    /// A vehicle's throttle (R2): 0 off, 1 the lightest resistance all the way, 2 the
    /// same from half its travel; [`GAMES`].
    pub throttle: u8,
    /// A grenade's R2 clicks at its very end ([`idle_r2`]).
    pub throw_click: bool,
    /// The sticky bomb's R2 is its button ([`sticky_r2`]).
    pub sticky: bool,
    /// Both triggers are free while the weapon wheel is held open (L1).
    pub wheel_free: bool,
    /// A vehicle's L2 while it reverses (the title gives it no brake then)
    /// feels like the throttle ([`throttle`]).
    pub reverse: bool,
    /// R2 clicks emptily ([`EMPTY`]) while the aimed weapon has nothing left.
    pub empty_click: bool,
    /// Both triggers while a car starts ([`START_CAR`]) and a motorcycle ([`START_BIKE`]).
    pub start_car: bool,
    pub start_bike: bool,
    /// A motorcycle's throttle (R2): 0 off, 1 light, 2 medium, 3 strong, 4 light from half
    /// its travel ([`bike_throttle`]); [`GAMES`].
    pub bike_throttle: u8,
    /// R2 buzzes ([`LAUNCH`]) while a car pulls away at full gas: 0 off, 1 light, 2 normal,
    /// 3 strong.
    pub launch: u8,
    /// The lightest resistance on the gas, only while a car pulls away: instead of `throttle`.
    pub slow_throttle: bool,
    /// A boat's throttle lever (R2) as [`boat_lever`] has it, its engine at
    /// full throttle ([`BOAT_ENGINE`]) as [`Options::launch`], and the same lever astern on L2.
    pub boat_throttle: u8,
    pub boat_engine: u8,
    /// A parachute's lines on L2 and R2 ([`line`]): 0 off, 1 light from half, 2 light, 3
    /// medium, 4 firm; the
    /// canopy opens ([`canopy`]): 0 off to 3 strong.
    pub chute: u8,
    pub chute_jolt: u8,
    /// Holding hands ([`hand`]): 0 off to 6 medium; a heartbeat ([`HEART`]): 0 off to 3 strong.
    pub hands: u8,
    pub hands_beat: u8,
    /// Planes: both levers, 0 off, 1 light, 2 medium; the engine as one takes off (0 to
    /// 3). Helicopters: L2 (down) and R2 (up), 0 to 3.
    pub levers: u8,
    pub heli: [u8; 2],
    /// A car's R2 has the PS5 speed limiter's notch: 0 off, 1 on, 2 firm;
    /// in zone `notch_zone` (3 to 9: 30% to 90%); a tap past it.
    pub notch: u8,
    pub notch_zone: u8,
    /// L2's notch while it reverses: 0 off, 1 on, 2 firm.
    pub reverse_notch: u8,
    /// Its zone (3 to 9).
    pub reverse_zone: u8,
    /// The kickdown's tap: 0 off, 1 light, 2 strong; on a motorcycle at full gas.
    pub kickdown: u8,
    pub bike_kickdown: u8,
    /// A heavy vehicle's brake: 0 as any car's, 1 firmer, 2 much firmer.
    pub heavy_brake: u8,
    /// R2's buzz while the wheels spin in place: 0 off, 1 light, 2 normal, 3 strong.
    pub burnout: u8,
    /// In the air: both free. Down again: a jolt, 0 off to 3 strong.
    pub air_free: bool,
    /// A damaged engine's coughs: 0 off, 1 rarely, 2 normally, 3 often. The limit's buzz:
    /// 0 off, 1 a short pulse, 2 constant.
    pub cough: u8,
    /// A motorcycle's notch on its throttle grip: 0 off, 1 on, 2 firm (as the car's, or set).
    pub bike_notch: u8,
    /// A fast motorcycle pulling away hard: R2's buzz, 0 off to 3 strong.
    pub bike_launch: u8,
    /// A fast car pulling away hard backwards: L2's buzz, 0 off to 3 strong.
    pub back_launch: u8,
    /// A gear change on the gas (R2) and while braking (L2): 0 off, 1 light, 2 normal, 3 strong.
    pub gear_shift: u8,
    pub gear_brake: u8,
    /// Refuelling: pulsing vibration on R2, 0 off, 2 normal, 3 strong (1, light, is not offered
    /// because it is not perceptible).
    pub refuel: u8,
    /// [`lever`] at the pump instead of the pump's buzz: 0 off, 1-3.
    pub refuel_lever: u8,
    /// A motorcycle's gear change on the gas and while braking, as `gear_shift`.
    pub bike_gear_shift: u8,
    pub bike_gear_brake: u8,
    pub bike_zone: u8,
    pub limit: u8,
    /// The engine held at its redline (its own revolutions): R2's buzz, cars and
    /// motorcycles, 0 off, 1-3 as [`buzz`].
    pub rev_limit: u8,
    pub bike_rev_limit: u8,
    /// The kayak and the inflatables, paddled by hand: 0 as the title has them, 1-4 a
    /// resistance on both ([`paddle`]); the inflatables also 5-6, R2 throbs while it is held.
    pub kayak: u8,
    pub inflatable: u8,
    pub landing: u8,
    pub plane_engine: u8,
    pub air_start: bool,
    /// Weights in the gym: 0 free, 1 as the title has them, 2 harder and harder
    /// ([`crate::gym::growing`]); kettlebells, which the title gives nothing.
    pub gym: u8,
    pub kettlebell: bool,
    pub gym_strength: Intensity,
    /// Both buzz while cross has to be pressed to get a weight up, as [`Options::launch`].
    pub gym_buzz: u8,
    /// Both jolt when a weight falls on the player, as [`Options::launch`].
    pub gym_hit: u8,
    /// A leg machine let go jolts too.
    pub gym_legs: bool,
    /// Fishing: the rod's resistance; nibbles and bites (0 to 3); the line cut.
    pub rod: bool,
    pub bite: u8,
    pub line_cut: bool,
    /// R2 while pedalling a bicycle: 0 off, 1 the lightest resistance, 2 heavier as it sets
    /// off and light once it rolls ([`pedals`]).
    pub pedals: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            guns: true,
            vehicles: [2; 4],
            weapons: 2,
            bursts: 2,
            aim: 2,
            // Cars: one third below the design strength of the effects.
            // Motorcycles and bicycles: the lightest strength available.
            strength: [Intensity::Strong, Intensity::Medium, Intensity::Weak],
            brake: 2,
            // Light by default since 0.2.5.
            bike_brake: 1,
            brake_from: 0,
            bike_brake_from: 0,
            // Light: takes the place of the vibration at the end of the brake travel.
            abs: 1,
            bike_abs: 1,
            // Light from half of the travel: the first part is free, then the pedal resistance starts.
            throttle: 2,
            throw_click: true,
            sticky: true,
            wheel_free: true,
            reverse: true,
            empty_click: true,
            start_car: true,
            start_bike: true,
            bike_throttle: 4,
            launch: 0,
            slow_throttle: false,
            // Light from half of the travel, same as the car's gas pedal: lighter resistance for boats.
            boat_throttle: 2,
            // Off by default since 0.2.5.
            boat_engine: 0,
            chute: 1,
            chute_jolt: 2,
            // Default level of the hand-holding effect: resistance from 70% of the travel is still excessive.
            hands: 1,
            hands_beat: 0,
            levers: 1,
            // Light by default since 0.2.5.
            heli: [1; 2],
            notch: 0,
            notch_zone: 7,
            reverse_notch: 0,
            reverse_zone: 7,
            kickdown: 0,
            bike_kickdown: 0,
            heavy_brake: 1,
            burnout: 2,
            air_free: true,
            cough: 0,
            bike_notch: 0,
            bike_launch: 0,
            back_launch: 0,
            gear_shift: 1,
            gear_brake: 0,
            refuel: 2,
            refuel_lever: 0,
            bike_gear_shift: 1,
            bike_gear_brake: 0,
            bike_zone: 7,
            limit: 0,
            rev_limit: 2,
            bike_rev_limit: 2,
            // Both light from half of the travel.
            kayak: 1,
            inflatable: 1,
            landing: 2,
            plane_engine: 1,
            air_start: true,
            gym: 2,
            kettlebell: true,
            // Medium by default since 0.2.5; previously at maximum strength.
            gym_strength: Intensity::Medium,
            gym_buzz: 2,
            gym_hit: 2,
            gym_legs: true,
            rod: true,
            bite: 2,
            line_cut: true,
            pedals: 1,
        }
    }
}

/// What the title gives both triggers while the player starts a vehicle.
pub(crate) const STARTING: Trigger = Trigger::MultiFeedback([1; 10]);

/// What the title gives R2 in the minigame that starts a car: a faint buzz.
pub(crate) const HOTWIRE: Trigger = Trigger::Vibration {
    position: 0,
    amplitude: 3,
    frequency: 50,
};

/// [`Options::launch`]: a rough engine and tyres, in the last part of the pull.
pub(crate) const LAUNCH: Trigger = Trigger::MultiVibration {
    frequency: 35,
    amplitudes: [0, 0, 0, 0, 0, 0, 1, 2, 2, 2],
};

/// [`Options::gym_hit`]: rough, and wherever the triggers are: they were just let go.
/// Wheels spinning in place: a rough, fast shake through the whole pull.
pub(crate) const BURNOUT: Trigger = Trigger::MultiVibration {
    frequency: 28,
    amplitudes: [1, 1, 1, 2, 2, 2, 2, 3, 3, 3],
};

/// The engine at its limit: a light, fast buzz at the end of the pull.
pub(crate) const LIMIT: Trigger = Trigger::MultiVibration {
    frequency: 45,
    amplitudes: [0, 0, 0, 0, 0, 0, 1, 2, 2, 2],
};

/// The engine held at its redline, the fuel cut in and out: a rough, slower
/// stutter at the end of the pull.
pub(crate) const REV_LIMIT: Trigger = Trigger::MultiVibration {
    frequency: 20,
    amplitudes: [0, 0, 0, 0, 0, 0, 1, 2, 3, 3],
};

/// A damaged engine's cough: one short, hard knock.
pub(crate) const COUGH: Trigger = Trigger::MultiVibration {
    frequency: 7,
    amplitudes: [5; 10],
};

/// Coming down from a jump: one short, heavy thump, 1 light to 3 strong. Light is 3 of 8, as
/// the other short knocks' (a gear change, the kickdown): 2 is little for so short a time.
pub(crate) fn landing(level: u8) -> Trigger {
    Trigger::MultiVibration { frequency: 9, amplitudes: [[0, 3, 4, 8][usize::from(level.min(3))]; 10] }
}

/// Another character's hand held by the player, on R2: 1 light from 90% of the travel, 2 from 80%,
/// 3 from 70% (a hand is squeezed at the end), 4 light from half, 5 light, 6 medium.
pub(crate) fn hand(level: u8) -> Option<Trigger> {
    match level {
        0 => None,
        1..=3 => Some(Trigger::Feedback { position: 10 - level, strength: 1 }),
        4 => Some(FROM_HALF),
        level => Some(Trigger::Feedback { position: 1, strength: level - 4 }),
    }
}

/// [`Options::hands_beat`]: one beat of a heart.
pub(crate) const HEART: Trigger = Trigger::MultiVibration { frequency: 12, amplitudes: [3; 10] };

/// Parachute line being pulled down: slight slack, then continuously increasing resistance.
pub(crate) fn line(level: u8) -> Option<Trigger> {
    // Widely spaced values: 1-3, 1-5 and 2-7 were not distinguishable in game.
    let (start_strength, end_strength) = match level {
        0 => return None,
        // Same as for the gas pedal and the kayak.
        1 => return Some(FROM_HALF),
        2 => (1, 3),
        3 => (2, 6),
        _ => (4, 8),
    };
    Some(Trigger::Slope { start: 2, end: 9, start_strength, end_strength })
}

/// [`Options::plane_engine`] in a helicopter that takes off: its rotor, slower and rougher than
/// a plane's engine. 1 light, 2 normal, 3 strong.
pub(crate) fn rotor(level: u8) -> Trigger {
    let a = [0, 2, 4, 6][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: 14, amplitudes: [0, 0, a, a, a, a, a, a, a, a] }
}

/// In a plane: its engine at full throttle. It begins at 80% of the pull and holds down to 70%
/// ([`crate::ride::launch`]): there each level has to be another one, and 1 of 8 (light, until
/// 0.2.4) is nothing at all to the finger.
pub(crate) fn take_off(level: u8) -> Trigger {
    let a = [0, 2, 3, 5][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: 22, amplitudes: [0, 0, 0, 0, 0, 0, a, a, a, a] }
}

/// The canopy catches the air: a tug at both lines, 1 light to 3 strong.
pub(crate) fn canopy(level: u8) -> Trigger {
    Trigger::MultiVibration { frequency: 8, amplitudes: [[0, 3, 5, 8][usize::from(level.min(3))]; 10] }
}

/// Nozzle lever at the pump, selected instead of the pump vibration: a light spring with
/// constant strength over the full R2 travel, so that it has no click point (a real lever is not a
/// brake pedal). 1 light, 2 medium, 3 firm: 2, 3 and 4 of 8. In-game tests: 6 is far too strong
/// (0.1.108), 1 is slightly too weak (0.1.109), and the controller has no intermediate steps.
pub(crate) fn lever(level: u8) -> Trigger {
    Trigger::Feedback { position: 1, strength: [0, 2, 3, 4][usize::from(level.min(3))] }
}

/// The tank is full: the nozzle shuts off with a knock. 1 light, 2 medium, 3 firm.
pub(crate) fn shut_off(level: u8) -> Trigger {
    Trigger::MultiVibration { frequency: 10, amplitudes: [[0, 4, 6, 8][usize::from(level.min(3))]; 10] }
}

/// Water resistance against a paddle or the player's hands: 1 light from half of the travel,
/// 2 light, 3 medium, 4 firm.
pub(crate) fn paddle(level: u8) -> Trigger {
    match level {
        0 => Trigger::Off,
        1 => FROM_HALF,
        // Two apart: single steps are hard to tell.
        _ => Trigger::Feedback { position: 1, strength: [1, 3, 5][usize::from(level.min(4) - 2)] },
    }
}

/// Paddling an inflatable by hand: a softer and slower pulsing vibration than the pump's, active
/// while the water is pushed.
pub(crate) const PADDLE: Trigger = Trigger::MultiVibration {
    frequency: 14,
    amplitudes: [2; 10],
};

/// A petrol pump running: a slow, even throb through the pull.
pub(crate) const PUMP: Trigger = Trigger::MultiVibration {
    frequency: 18,
    amplitudes: [2; 10],
};

pub(crate) const HIT: Trigger = Trigger::MultiVibration {
    frequency: 14,
    amplitudes: [7; 10],
};

/// [`Options::bite`]: a fish tries the lure; it bites; struck, it pulls at the rod.
pub(crate) const NIBBLE: Trigger = Trigger::MultiVibration {
    frequency: 20,
    amplitudes: [2; 10],
};
pub(crate) const BITE: Trigger = Trigger::MultiVibration {
    frequency: 12,
    amplitudes: [7; 10],
};
pub(crate) const PULL: Trigger = Trigger::MultiVibration {
    frequency: 8,
    amplitudes: [7; 10],
};

/// The fishing line is cut, as by scissors: two snips.
pub(crate) const SNIP: Trigger = Trigger::MultiVibration {
    frequency: 5,
    amplitudes: [8; 10],
};

/// Arms that give way for a moment: less than [`HIT`].
pub(crate) const JERK: Trigger = Trigger::MultiVibration {
    frequency: 12,
    amplitudes: [0, 0, 0, 3, 5, 5, 5, 5, 5, 5],
};

/// Hanging from a bar, tired. One of 8 could not be felt.
pub(crate) const TREMBLE: Trigger = Trigger::MultiVibration {
    frequency: 20,
    amplitudes: [1, 1, 2, 2, 2, 2, 2, 2, 2, 2],
};

/// [`Options::gym_buzz`]: arms that shake. Held to the end, so only there.
pub(crate) const STRUGGLE: Trigger = Trigger::MultiVibration {
    frequency: 30,
    amplitudes: [0, 0, 0, 0, 1, 2, 3, 3, 3, 3],
};

/// [`Options::boat_engine`]: slower and deeper than a car's.
pub(crate) const BOAT_ENGINE: Trigger = Trigger::MultiVibration {
    frequency: 22,
    amplitudes: [0, 0, 0, 0, 0, 1, 2, 2, 2, 2],
};

/// [`Options::start_car`]: light, with two clicks one after the other, as a key
/// turned to its first and its second place. The pad holds one such click at a
/// time: the second is set once R2 is past the first ([`second_click`]).
pub(crate) const START_CAR: [Trigger; 2] = [
    Trigger::Weapon {
        start: 2,
        end: 4,
        strength: 3,
    },
    Trigger::Weapon {
        start: 6,
        end: 8,
        strength: 3,
    },
];

/// Whether R2, pressed this far (0 to 255), is at the second click: from behind
/// the first until it is let go.
pub(crate) fn second_click(was: bool, r2: u8) -> bool {
    r2 >= 128 || (was && r2 >= 25)
}

/// [`Options::start_bike`]: a kick lever, heavier the further it goes, that
/// gives way at once at the end.
pub(crate) const START_BIKE: Trigger = Trigger::MultiFeedback([1, 1, 2, 3, 4, 5, 6, 8, 0, 0]);

/// [`Options::air_start`]: a helicopter's or the Lazer's switch, one click; a plane's lever, taken hold of
/// and pushed forward.
pub(crate) const START_SWITCH: Trigger = Trigger::Weapon {
    start: 3,
    end: 5,
    strength: 4,
};
pub(crate) const START_PLANE: Trigger = Trigger::MultiFeedback([1, 1, 2, 3, 3, 4, 5, 6, 0, 0]);

/// [`Options::bike_throttle`]: a grip's spring, even after a little slack; or only from half,
/// as light as can be. Made for the motorcycles' strength: scaled by it afterwards, light,
/// medium and strong would all be the same one at weak (the pad has nothing under 1).
pub(crate) fn bike_throttle(options: Options) -> Option<Trigger> {
    let strong = match options.strength[2] {
        Intensity::Strong => 5,
        Intensity::Medium => 4,
        _ => 3,
    };
    Some(match options.bike_throttle {
        0 | GAMES => return None,
        4.. => FROM_HALF,
        level => Trigger::Feedback { position: 1, strength: [1, 2, strong][usize::from(level - 1)] },
    })
}

/// A boat's throttle lever, as [`Options::boat_throttle`] asks: 0 none, 1 light,
/// 2 light from half its pull (the first half free), 3 medium.
pub(crate) fn boat_lever(level: u8) -> Option<Trigger> {
    match level {
        0 => None,
        2 => Some(Trigger::Feedback { position: 5, strength: 1 }),
        3 => Some(Trigger::Feedback { position: 1, strength: 2 }),
        _ => Some(Trigger::Feedback { position: 1, strength: 1 }),
    }
}

/// The airboat's one long lever, as the boats' option asks (0 none): light at
/// first, firmer the further it is pushed; from half, the first half free.
pub(crate) fn long_lever(level: u8) -> Option<Trigger> {
    let (start, end_strength) = match level {
        0 => return None,
        2 => (5, 2),
        3 => (1, 3),
        _ => (1, 2),
    };
    Some(Trigger::Slope { start, end: 9, start_strength: 1, end_strength })
}

/// [`Options::empty_click`]: free all the way, only a small, light click at
/// the very end, as a hammer that falls on an empty chamber.
pub(crate) const EMPTY: Trigger = Trigger::Weapon {
    start: 7,
    end: 8,
    strength: 2,
};

/// Speed limiter notch as configured by [`Options::notch`] and [`Options::notch_zone`] (`None`: no
/// notch): a single bump in the travel, 2 or 4 of 8 above the pedal's or the grip's own `spring`.
/// The PS5 notch is 1 of 8 alone at 70%, which was not perceptible in game. Must not be scaled by a
/// strength afterwards: the step would be lost.
pub(crate) fn notch(spring: Option<Trigger>, options: Options) -> Option<Trigger> {
    let step = [2, 4][usize::from(options.notch.checked_sub(1)?.min(1))];
    let mut zones = [0u8; 10];
    let mut under = 0;
    if let Some(Trigger::Feedback { position, strength }) = spring {
        zones.iter_mut().skip(usize::from(position)).for_each(|z| *z = strength);
        under = strength;
    }
    zones[usize::from(options.notch_zone.clamp(3, 9))] = (under + step).min(8);
    Some(Trigger::MultiFeedback(zones))
}

/// A gear change's feel, `level` 1 light to 3 strong: let go, a snap, a buzz.
pub(crate) fn shift(phase: crate::ride::Phase, level: u8) -> Trigger {
    let s = [0, 3, 5, 8][usize::from(level.min(3))];
    match phase {
        crate::ride::Phase::Release => Trigger::Off,
        crate::ride::Phase::Snap => Trigger::Weapon { start: 2, end: 8, strength: s },
        crate::ride::Phase::Buzz => Trigger::Vibration { position: 0, amplitude: s, frequency: 60 },
    }
}

/// A kickdown: R2 pushed past the notch, or to full gas. One short tap, 1
/// light, 2 strong.
pub(crate) fn kickdown(level: u8) -> Trigger {
    Trigger::MultiVibration { frequency: 8, amplitudes: [if level >= 2 { 6 } else { 3 }; 10] }
}

/// [`Options::throttle`]: the lightest resistance the pad has, even from the
/// start (no step).
pub(crate) const THROTTLE: Trigger = Trigger::Feedback {
    position: 0,
    strength: 1,
};

/// A vehicle's throttle as [`Options::throttle`] asks (`None`: free, or the title's own).
pub(crate) fn throttle(options: Options) -> Option<Trigger> {
    match options.throttle {
        0 | GAMES => None,
        1 => Some(THROTTLE),
        _ => Some(Trigger::Feedback { position: pedal_from(options), strength: 1 }),
    }
}

/// Where a car's gas pedal starts to push back: [`Options::throttle`] 2, the same
/// lightest resistance from half R2's travel; the first half free.
pub(crate) fn pedal_from(options: Options) -> u8 {
    if options.throttle >= 2 { 5 } else { 0 }
}

/// `effect` (a vibration) at the strength configured by an option: 1 light, 2 unchanged, 3 strong. Light is
/// half of it, but at least 2 of 8: a strength of 1, used until 0.2.4, was not perceptible (pump, pull-ups).
/// Where half is barely below normal, the vibration is also slower, so that it remains a distinct effect.
pub(crate) fn buzz(effect: Trigger, level: u8) -> Trigger {
    let Trigger::MultiVibration { frequency, amplitudes } = effect else { return effect };
    let half = |a: u8| a.div_ceil(2).max(a.min(2));
    let most = amplitudes.into_iter().max().unwrap_or(0);
    let alike = level == 1 && most < half(most) + 2;
    Trigger::MultiVibration {
        frequency: if alike { (u16::from(frequency) * 2 / 3) as u8 } else { frequency },
        amplitudes: amplitudes.map(|a| match level {
            0 => 0,
            1 => half(a),
            2 => a,
            _ => (a * 2).min(8),
        }),
    }
}

/// [`Options::abs`]: the pedal of a car whose ABS works: slow, clear knocks wherever it is
/// held. 1 light, 2 normal, 3 strong.
pub(crate) fn abs(level: u8) -> Trigger {
    let a = [0, 2, 4, 6][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: 13, amplitudes: [0, 0, a, a, a, a, a, a, a, a] }
}

/// [`Options::aim`]: the lightest even resistance, only over the second half
/// of the pull, with no step in it (the title's starts in steps, which reads
/// as a click).
pub(crate) const AIM: Trigger = Trigger::Feedback {
    position: 5,
    strength: 1,
};

/// [`Options::aim`] adaptive: the lightest even resistance (no step), over
/// more of the pull with heavier weapons: a pistol only near the end, a
/// launcher from early on; a weapon not known gets a pistol's.
pub(crate) fn aim_of(group: u32) -> Trigger {
    let position = match group {
        group::RIFLE | group::REPEATER | group::SHOTGUN | group::SNIPER => 5,
        group::MG | group::HEAVY => 4,
        group::LAUNCHER => 2,
        _ => 7,
    };
    Trigger::Feedback {
        position,
        strength: 1,
    }
}

/// As light as can be: the first half free, then the lightest resistance.
pub(crate) const FROM_HALF: Trigger = Trigger::Feedback { position: 5, strength: 1 };

/// Bicycle pedals ([`Options::pedals`] 2): heavy when setting off, lighter with each speed step
/// (0 to 3), light once the bicycle is rolling. Generated for `strength` directly: if it were
/// applied afterwards, the first steps would all feel the same.
pub(crate) fn pedals(step: u8, strength: Intensity) -> Trigger {
    let steps = match strength {
        Intensity::Strong => [6, 4, 2],
        Intensity::Medium => [4, 3, 2],
        _ => [3, 2, 1],
    };
    steps.get(usize::from(step)).map_or(FROM_HALF, |&strength| Trigger::Feedback { position: 1, strength })
}

/// Electric scooter brake; the thumb lever uses [`FROM_HALF`] (the bicycle effects are far too
/// heavy for a scooter).
pub(crate) const SCOOTER_BRAKE: Trigger = Trigger::Slope { start: 5, end: 8, start_strength: 1, end_strength: 2 };

/// A motorcycle's lightest brake lever, below a car's light pedal (see [`brake`]).
pub(crate) const LIGHTEST_BRAKE: u8 = 9;

/// A motorcycle's brake option (0 off, 1 light, 2 medium, 3 firm) as the level for [`brake`]:
/// one step lighter than for a car, so that a motorcycle's medium equals a car's light.
pub(crate) fn bike_brake(level: u8) -> u8 {
    match level {
        0 => 0,
        1 => LIGHTEST_BRAKE,
        2 => 1,
        _ => 2,
    }
}

/// A vehicle's brake: a short free travel, `more` zones longer if asked, then resistance that
/// builds to a pedal as firm as `brake` asks; firmer when the title asks for more.
pub(crate) fn brake(title: Trigger, brake: u8, more: u8) -> Trigger {
    let hard = matches!(title, Trigger::MultiFeedback(z) if z.iter().any(|&s| s >= 3));
    let (from, to) = match brake {
        0 => return Trigger::Off,
        LIGHTEST_BRAKE => (1, 2),
        1 => (1, 3),
        2 => (2, 6),
        3 => (3, 8),
        4 => (4, 8),
        _ => (5, 8),
    };
    Trigger::Slope {
        start: 2 + more.min(3),
        end: 8,
        start_strength: if hard { (from + 1).min(8) } else { from },
        end_strength: if hard { (to + 2).min(8) } else { to },
    }
}

/// A weapon group's own triggers in the [`Style::Enhanced`] style, after how
/// such a weapon's real trigger feels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WeaponProfile {
    /// R2 while the weapon is drawn: the pull and where it breaks.
    pub r2: Trigger,
    /// R2 while it fires (the title's firing vibration): the amplitude, and
    /// the frequency (`None`: the title's own).
    pub fire: Option<(u8, Option<u8>)>,
}

/// The title's weapon groups (`joaat("GROUP_<NAME>")`, what its
/// `GET_WEAPONTYPE_GROUP` returns; see `larp_loader::weapon_key`).
pub(crate) mod group {
    pub const PISTOL: u32 = 0x18d5_fa97;
    pub const REVOLVER: u32 = 0xbe5b_8969;
    pub const SMG: u32 = 0xc6e9_a5c5;
    pub const RIFLE: u32 = 0x39d5_c192;
    pub const REPEATER: u32 = 0xdc8f_b3e9;
    pub const MG: u32 = 0x451b_04bc;
    pub const SHOTGUN: u32 = 0x3343_1399;
    pub const SNIPER: u32 = 0xb7bb_d827;
    pub const HEAVY: u32 = 0xa27a_4f9f;
    pub const LAUNCHER: u32 = 0x9928_27f7;
    pub const THROWN: u32 = 0x5c4c_5883;
    pub const MELEE: u32 = 0xd493_21d4;
}

/// Each weapon group's profile. A group not listed (melee and thrown, which
/// the title gives no trigger effect, or one not known) keeps the title's.
pub(crate) fn weapon_profile(group: u32) -> Option<WeaponProfile> {
    let pull = |start: u8, end: u8, strength: u8| Trigger::Weapon {
        start,
        end,
        strength,
    };
    let (r2, fire) = match group {
        // Pistols: short take-up, a firm wall halfway, a crisp break.
        group::PISTOL => (pull(3, 5, 5), None),
        // Revolvers: a long, heavy double-action pull that breaks at the end.
        group::REVOLVER => (pull(2, 8, 7), None),
        // Sniper rifles: a light, short, clean break.
        group::SNIPER => (pull(4, 5, 3), None),
        // Repeaters (lever and bolt rifles): a medium, clean break.
        group::REPEATER => (pull(3, 5, 4), None),
        // Assault rifles: a longer, firmer pull; about 600 rounds a minute.
        group::RIFLE => (pull(3, 7, 5), Some((6, Some(10)))),
        // SMGs: a light pull; a faster, lighter burst.
        group::SMG => (pull(3, 5, 3), Some((4, Some(14)))),
        // Shotguns: a heavy pull; each shot a full kick at the title's pace.
        group::SHOTGUN => (pull(3, 6, 6), Some((8, None))),
        // Machine guns, and the heavy group (the title's light machine guns):
        // a hard pull, a slow and strong burst.
        group::MG | group::HEAVY => (pull(3, 6, 7), Some((8, Some(9)))),
        // Launchers: a long, very heavy pull.
        group::LAUNCHER => (pull(2, 8, 8), None),
        // Melee attacks with a button; thrown weapons get [`idle_r2`].
        group::MELEE | group::THROWN => return None,
        _ => return None,
    };
    Some(WeaponProfile { r2, fire })
}

/// The K17 MCD, a pistol that fires on as long as R2 is held (YFTX04's find): its
/// R2 is an SMG's, its L2 a pistol's.
pub(crate) const K17: u32 = 0x58A6_DAA2;

/// Arras Bullhead, the speargun (a launcher by its weapon group): the title provides no trigger
/// effect for it, so the mod adds one.
pub(crate) const BULLHEAD: u32 = 0x9C77_67FE;

/// Speargun trigger: a tensioned band, firm from 40% of the travel, with a break point at 70%,
/// just before the bolt is released. From an in-game log: when pressed slowly, the release occurs
/// at 76% (194-196 of 255).
pub(crate) const SPEARGUN: Trigger = Trigger::Weapon { start: 4, end: 7, strength: 6 };

/// The weapon group R2 goes by: an automatic pistol's is an SMG's.
pub(crate) fn r2_group(group: u32, hash: u32) -> u32 {
    if hash == K17 && group == group::PISTOL { group::SMG } else { group }
}

/// A burst made by the mod, for an automatic weapon the title sends none for:
/// as the title's own for an SMG, before [`enhance_on`] makes it the group's.
pub(crate) const MADE_BURST: Trigger = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };

/// The grenades among the thrown weapons, by weapon hash (Kerosene's list):
/// a pin to pull. Sticky bombs and molotovs have none.
pub(crate) const GRENADES: [u32; 2] = [
    0xc24e_18bf, // Frag Grenade
    0x82ac_e2d4, // Flash Grenade
];

/// Sticky bomb: armed by a button on the bomb before it is thrown.
pub(crate) const STICKY: u32 = 0x25ea_e03c;
/// Its R2: free, a click at the very end; `held` down after it, a push back all the way
/// up, as from the button's spring (a trigger cannot hold on to the finger).
pub(crate) fn sticky_r2(held: bool) -> Trigger {
    if held { Trigger::Feedback { position: 0, strength: 5 } } else { Trigger::Weapon { start: 7, end: 8, strength: 5 } }
}
/// Held from behind the click on, until nearly let go; `was`: it was already.
pub(crate) fn sticky_held(was: bool, pull: u8) -> bool {
    pull >= if was { 30 } else { 240 }
}

/// R2 for a weapon in hand (its `group` and `hash`) that the title gives no
/// R2 effect at all.
pub(crate) fn idle_r2(group: u32, hash: u32) -> Option<Trigger> {
    // A grenade (R2 throws it): free, then a small click at the very end, as
    // a pin pulled.
    (group == group::THROWN && GRENADES.contains(&hash)).then_some(Trigger::Weapon {
        start: 7,
        end: 8,
        strength: 3,
    })
}

/// R2 for a weapon drawn, as [`Options::weapons`] asks.
fn pull_of(profile: WeaponProfile, options: Options) -> Trigger {
    match options.weapons {
        0 => Trigger::Off,
        1 => LIGHT_PULL,
        _ => profile.r2,
    }
}

/// [`Options::weapons`] light: one light, short pull with a soft break, the
/// same for every weapon.
pub(crate) const LIGHT_PULL: Trigger = Trigger::Weapon {
    start: 3,
    end: 5,
    strength: 2,
};

/// The title's weapon effect on R2 made `profile`'s.
fn for_weapon(effect: Trigger, profile: WeaponProfile, options: Options) -> Trigger {
    match effect {
        // Unchanged: the title's own pull, as it has it.
        Trigger::Weapon { .. } if options.weapons == 3 => effect,
        Trigger::Weapon { .. } => pull_of(profile, options),
        Trigger::Vibration {
            position,
            amplitude,
            frequency,
        } => {
            let (amplitude, frequency) = match profile.fire {
                Some((own, rate)) => (own, rate.unwrap_or(frequency)),
                None => (amplitude, frequency),
            };
            let amplitude = match options.bursts {
                // No buzz: the pull, or with the title's own, nothing.
                0 if options.weapons == 3 => return Trigger::Off,
                0 => return pull_of(profile, options),
                1 => amplitude.div_ceil(2),
                2 => amplitude,
                _ => (amplitude * 3 / 2).min(8),
            };
            Trigger::Vibration {
                position,
                amplitude: amplitude.max(1),
                frequency,
            }
        }
        _ => effect,
    }
}

/// `effect` on L2 (`left`) or R2 in the [`Style::Enhanced`] style, with
/// `weapon` the group of the weapon in hand (0: none): a vehicle's brake and
/// throttle made pedals, aiming made light or free, a weapon group's pull and
/// bursts made its own; anything else as the title built it.
pub(crate) fn enhance_on(effect: Trigger, left: bool, weapon: u32, options: Options) -> Trigger {
    if left && is_vehicle_brake(effect) {
        brake(effect, options.brake, options.brake_from)
    } else if !left && is_throttle_notch(effect) {
        if options.throttle == GAMES { effect } else { throttle(options).unwrap_or(Trigger::Off) }
    } else if left && matches!(effect, Trigger::MultiFeedback(_)) {
        match options.aim {
            0 => Trigger::Off,
            1 => AIM,
            _ => aim_of(weapon),
        }
    } else if !left && let Some(profile) = weapon_profile(weapon) {
        for_weapon(effect, profile, options)
    } else {
        effect
    }
}

/// The trigger effect of `kind` with the values `v` (the object from +0x10),
/// `None` for a kind that is not a trigger's.
pub(crate) fn decode(kind: i32, v: &[u8; 16]) -> Option<Trigger> {
    Some(match kind {
        2 => Trigger::Off,
        3 => Trigger::Feedback {
            position: v[0],
            strength: v[1],
        },
        4 => Trigger::Weapon {
            start: v[0],
            end: v[1],
            strength: v[2],
        },
        5 => Trigger::Vibration {
            position: v[0],
            amplitude: v[1],
            frequency: v[2],
        },
        7 => Trigger::MultiFeedback(v[..10].try_into().unwrap()),
        8 => Trigger::Slope {
            start: v[0],
            end: v[1],
            start_strength: v[2],
            end_strength: v[3],
        },
        9 => Trigger::MultiVibration {
            frequency: v[0],
            amplitudes: v[1..11].try_into().unwrap(),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_parses() {
        assert_eq!(Style::parse(None), Style::Game);
        assert_eq!(Style::parse(Some(" Enhanced ")), Style::Enhanced);
        assert_eq!(Style::parse(Some("game")), Style::Game);
        assert_eq!(Style::parse(Some("nonsense")), Style::Game);
    }

    #[test]
    fn weapon_groups_get_their_own_triggers() {
        use super::group::*;
        // The groups are joaat("GROUP_<NAME>"), as the title's native returns.
        let joaat = |s: &str| {
            let mut h: u32 = 0;
            for c in s.to_ascii_lowercase().bytes() {
                h = h.wrapping_add(u32::from(c));
                h = h.wrapping_add(h << 10);
                h ^= h >> 6;
            }
            h = h.wrapping_add(h << 3);
            h ^= h >> 11;
            h.wrapping_add(h << 15)
        };
        for (name, value) in [
            ("GROUP_PISTOL", PISTOL),
            ("GROUP_REVOLVER", REVOLVER),
            ("GROUP_SMG", SMG),
            ("GROUP_RIFLE", RIFLE),
            ("GROUP_REPEATER", REPEATER),
            ("GROUP_MG", MG),
            ("GROUP_SHOTGUN", SHOTGUN),
            ("GROUP_SNIPER", SNIPER),
            ("GROUP_HEAVY", HEAVY),
            ("GROUP_LAUNCHER", LAUNCHER),
            ("GROUP_THROWN", THROWN),
            ("GROUP_MELEE", MELEE),
        ] {
            assert_eq!(joaat(name), value, "{name}");
        }
        let o = Options::default();
        // What the title sends for any gun, from a log.
        let pull = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let burst = Trigger::Vibration { position: 0, amplitude: 4, frequency: 13 };
        let strength = |g, o| match enhance_on(pull, false, g, o) {
            Trigger::Weapon { strength, .. } => strength,
            other => panic!("{other:?}"),
        };
        // Revolvers are heavier than pistols, sniper rifles lightest.
        assert!(strength(REVOLVER, o) > strength(PISTOL, o));
        assert!(strength(SNIPER, o) < strength(PISTOL, o));
        assert_eq!(strength(LAUNCHER, o), 8);
        assert_eq!(
            enhance_on(pull, false, REVOLVER, o),
            Trigger::Weapon { start: 2, end: 8, strength: 7 }
        );
        // The pull option: off frees R2, light is one pull for all.
        let off = Options { weapons: 0, ..o };
        assert_eq!(enhance_on(pull, false, PISTOL, off), Trigger::Off);
        let light = Options { weapons: 1, ..o };
        assert_eq!(enhance_on(pull, false, PISTOL, light), LIGHT_PULL);
        assert_eq!(enhance_on(pull, false, LAUNCHER, light), LIGHT_PULL);
        // Unchanged: the title's own pull, and with no buzz nothing while it fires.
        let game = Options { weapons: 3, ..o };
        assert_eq!(enhance_on(pull, false, SHOTGUN, game), pull);
        assert_eq!(enhance_on(Trigger::Off, false, SHOTGUN, game), Trigger::Off);
        assert_eq!(enhance_on(burst, false, RIFLE, Options { bursts: 0, ..game }), Trigger::Off);
        // Bursts at each group's own pace; shotguns keep the title's.
        assert_eq!(
            enhance_on(burst, false, RIFLE, o),
            Trigger::Vibration { position: 0, amplitude: 6, frequency: 10 }
        );
        assert_eq!(
            enhance_on(burst, false, SMG, o),
            Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 }
        );
        let slow = Trigger::Vibration { position: 0, amplitude: 4, frequency: 3 };
        assert_eq!(
            enhance_on(slow, false, SHOTGUN, o),
            Trigger::Vibration { position: 0, amplitude: 8, frequency: 3 }
        );
        assert_eq!(enhance_on(burst, false, PISTOL, o), burst);
        // The bursts option: off keeps the pull, light halves, strong adds half.
        let off = Options { bursts: 0, ..o };
        assert_eq!(enhance_on(burst, false, RIFLE, off), enhance_on(pull, false, RIFLE, o));
        let light = Options { bursts: 1, ..o };
        assert_eq!(
            enhance_on(burst, false, RIFLE, light),
            Trigger::Vibration { position: 0, amplitude: 3, frequency: 10 }
        );
        let strong = Options { bursts: 3, ..o };
        assert_eq!(
            enhance_on(burst, false, RIFLE, strong),
            Trigger::Vibration { position: 0, amplitude: 8, frequency: 10 }
        );
        // Aiming: adaptive by default (heavier with heavier weapons), light the
        // same for all, or none.
        let aim = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);
        // Heavier: the resistance starts earlier in the pull (lower position).
        let aim_start = |g, o| match enhance_on(aim, true, g, o) {
            Trigger::Feedback { position, strength: 1 } => position,
            other => panic!("{other:?}"),
        };
        assert_eq!(aim_start(PISTOL, o), 7);
        assert!(aim_start(RIFLE, o) < aim_start(PISTOL, o));
        assert!(aim_start(LAUNCHER, o) < aim_start(MG, o));
        assert!(aim_start(LAUNCHER, o) > 0);
        assert_eq!(aim_start(0x1234_5678, o), 7);
        let light = Options { aim: 1, ..o };
        assert_eq!(enhance_on(aim, true, LAUNCHER, light), AIM);
        assert_eq!(enhance_on(aim, true, PISTOL, Options { aim: 0, ..o }), Trigger::Off);
        // Melee and thrown weapons, and unknown groups, keep the title's.
        assert_eq!(enhance_on(pull, false, MELEE, o), pull);
        assert_eq!(enhance_on(pull, false, THROWN, o), pull);
        assert_eq!(enhance_on(pull, false, 0x1234_5678, o), pull);
        // Releases stay releases.
        assert_eq!(enhance_on(Trigger::Off, false, RIFLE, o), Trigger::Off);
        // A grenade clicks only at the very end of R2; other thrown weapons
        // (a sticky bomb, a molotov) and other groups have nothing.
        let click = Some(Trigger::Weapon { start: 7, end: 8, strength: 3 });
        assert_eq!(idle_r2(THROWN, 0xc24e_18bf), click);
        assert_eq!(idle_r2(THROWN, 0x82ac_e2d4), click);
        assert_eq!(idle_r2(THROWN, STICKY), None); // its own
        assert_eq!(idle_r2(THROWN, 0x517a_b3f0), None); // Molotov
        assert_eq!(idle_r2(PISTOL, 0xc24e_18bf), None);
        assert_eq!(idle_r2(MELEE, 0), None);
        // Every pull is one the pad takes.
        for g in [PISTOL, REVOLVER, SMG, RIFLE, REPEATER, MG, SHOTGUN, SNIPER, HEAVY, LAUNCHER] {
            let Some(WeaponProfile {
                r2: Trigger::Weapon { start, end, strength },
                ..
            }) = weapon_profile(g)
            else {
                panic!("{g:#x}");
            };
            assert!((2..=7).contains(&start) && end > start && end <= 8);
            assert!((1..=8).contains(&strength));
        }
    }

    #[test]
    fn enhanced_vehicles_get_pedals() {
        let o = Options { throttle: 1, ..Options::default() };
        // The title's brake (L2) and R2 notch in a car, from a log.
        let brake_light = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
        let brake_hard = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 2, 3, 2, 2]);
        let notch = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        let aim = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);
        assert!(is_vehicle_brake(brake_light) && is_vehicle_brake(brake_hard));
        assert!(is_vehicle_brake(Trigger::MultiFeedback([0, 0, 0, 0, 0, 2, 3, 3, 2, 2])));
        assert!(!is_vehicle_brake(aim) && !is_vehicle_brake(Trigger::Off));
        assert!(is_throttle_notch(notch) && !is_throttle_notch(aim));
        // The throttle: light all the way; or free.
        assert_eq!(enhance_on(notch, false, 0, o), THROTTLE);
        assert_eq!(enhance_on(notch, false, 0, Options { throttle: 0, ..o }), Trigger::Off);
        // From half: the first half free, under the limiter's notch too.
        let half = Options { throttle: 2, ..o };
        let notch_of = |o| super::notch(throttle(o), o);
        assert_eq!(throttle(half), Some(Trigger::Feedback { position: 5, strength: 1 }));
        assert_eq!(
            notch_of(Options { notch: 1, notch_zone: 7, ..half }),
            Some(Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 3, 1, 1]))
        );
        assert_eq!(notch_of(Options { notch: 1, notch_zone: 7, ..o }), Some(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 3, 1, 1])));
        assert_eq!(Style::parse(Some("off")), Style::Off);
        let pedal = encode(THROTTLE);
        assert_eq!(pedal[0], 0x21);
        assert_eq!(u16::from_le_bytes([pedal[1], pedal[2]]), 0b11_1111_1111);
        // The brake: firmer when the title asks for more, and as the option asks.
        let end_of = |t| match t {
            Trigger::Slope { end_strength, .. } => end_strength,
            other => panic!("{other:?}"),
        };
        assert!(end_of(enhance_on(brake_hard, true, 0, o)) > end_of(enhance_on(brake_light, true, 0, o)));
        let light = end_of(enhance_on(brake_light, true, 0, Options { brake: 1, ..o }));
        let firm = end_of(enhance_on(brake_light, true, 0, Options { brake: 3, ..o }));
        assert!(light < end_of(enhance_on(brake_light, true, 0, o)) && firm == 8);
        assert_eq!(enhance_on(brake_light, true, 0, Options { brake: 0, ..o }), Trigger::Off);
        // A car's pedals win over a weapon in hand.
        assert!(matches!(enhance_on(brake_light, true, group::RIFLE, o), Trigger::Slope { .. }));
        // The brake starts after some free travel.
        let b = encode(brake(brake_hard, 2, 0));
        assert_eq!(u16::from_le_bytes([b[1], b[2]]) & 0b11, 0);
    }

    #[test]
    fn trigger_encodings() {
        assert_eq!(encode(Trigger::Off), [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Weapon from 2 to 6 at full strength: the bytes tested on a pad.
        assert_eq!(
            encode(Trigger::Weapon {
                start: 2,
                end: 6,
                strength: 8
            }),
            [0x25, 0x44, 0x00, 0x07, 0, 0, 0, 0, 0, 0, 0]
        );
        // Vibration from zone 4, amplitude 8, 30 Hz: zones 4-9, 7 in each.
        let v = encode(Trigger::Vibration {
            position: 4,
            amplitude: 8,
            frequency: 30,
        });
        let force: u32 = (4..10).map(|z| 7u32 << (3 * z)).sum();
        assert_eq!(v[..3], [0x26, 0xf0, 0x03]);
        assert_eq!(u32::from_le_bytes(v[3..7].try_into().unwrap()), force);
        assert_eq!(v[9], 30);
        // Feedback from zone 5 at strength 3.
        let f = encode(Trigger::Feedback {
            position: 5,
            strength: 3,
        });
        assert_eq!(f[0], 0x21);
        assert_eq!(u16::from_le_bytes([f[1], f[2]]), 0b11_1110_0000);
        assert_eq!(
            u32::from_le_bytes(f[3..7].try_into().unwrap()),
            (5..10).map(|z| 2u32 << (3 * z)).sum()
        );
        // Per zone, as the title's multi-position effects send it.
        let m = encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 2, 3, 2, 2]));
        assert_eq!(u16::from_le_bytes([m[1], m[2]]), 0b11_1100_0000);
        assert_eq!(encode(Trigger::MultiFeedback([0; 10]))[0], 0x05);
        // Vibration per zone: zones 7 and 8 at amplitudes 2 and 8, 40 Hz.
        let mv = encode(Trigger::MultiVibration {
            frequency: 40,
            amplitudes: [0, 0, 0, 0, 0, 0, 0, 2, 8, 0],
        });
        assert_eq!(mv[..3], [0x26, 0x80, 0x01]);
        assert_eq!(
            u32::from_le_bytes(mv[3..7].try_into().unwrap()),
            (1 << 21) | (7 << 24)
        );
        assert_eq!(mv[9], 40);
        assert_eq!(
            encode(Trigger::MultiVibration {
                frequency: 0,
                amplitudes: [8; 10]
            })[0],
            0x05
        );
        // A slope from 1 to 8 over zones 0-7.
        let s = encode(Trigger::Slope {
            start: 0,
            end: 7,
            start_strength: 1,
            end_strength: 8,
        });
        assert_eq!(u16::from_le_bytes([s[1], s[2]]), 0x3ff);
        assert_eq!(s[3] & 7, 0);
    }

    #[test]
    fn title_kinds_decode() {
        let mut v = [0u8; 16];
        v[..3].copy_from_slice(&[2, 6, 8]);
        assert_eq!(
            decode(4, &v),
            Some(Trigger::Weapon { start: 2, end: 6, strength: 8 })
        );
        let mut mv = [0u8; 16];
        mv[0] = 30;
        mv[8] = 4;
        mv[9] = 8;
        assert_eq!(
            decode(9, &mv),
            Some(Trigger::MultiVibration {
                frequency: 30,
                amplitudes: [0, 0, 0, 0, 0, 0, 0, 4, 8, 0]
            })
        );
        assert_eq!(decode(2, &v), Some(Trigger::Off));
        assert_eq!(decode(0, &v), None);
    }

    #[test]
    fn intensity_parser_trims_and_scales_encoded_effects() {
        assert_eq!(Intensity::parse(None), Intensity::Strong);
        assert_eq!(Intensity::parse(Some("strong ")), Intensity::Strong);
        assert_eq!(Intensity::parse(Some(" Medium ")), Intensity::Medium);
        assert_eq!(Intensity::parse(Some("weak")), Intensity::Weak);
        assert_eq!(Intensity::parse(Some(" LOW ")), Intensity::Weak);
        assert_eq!(Intensity::parse(Some("off ")), Intensity::Off);
        assert_eq!(Intensity::parse(Some("0 ")), Intensity::Off);

        // Weapon strength 8 (encoded 7): Strong=7, Medium=4 (strength 5), Weak=2 (strength 3), Off=released.
        let weapon = encode(Trigger::Weapon { start: 2, end: 6, strength: 8 });
        assert_eq!(scale_encoded(weapon, Intensity::Strong), weapon);
        assert_eq!(scale_encoded(weapon, Intensity::Medium)[3], 4);
        assert_eq!(scale_encoded(weapon, Intensity::Weak)[3], 2);
        assert_eq!(scale_encoded(weapon, Intensity::Off), [0u8; 11]);

        // Multi-zone vibration preserves active mask and frequency while scaling each zone.
        let vib = encode(Trigger::MultiVibration {
            frequency: 42,
            amplitudes: [0, 0, 0, 0, 0, 0, 0, 2, 8, 0],
        });
        let med = scale_encoded(vib, Intensity::Medium);
        assert_eq!(med[0], 0x26);
        assert_eq!(&med[1..3], &vib[1..3]);
        assert_eq!(med[9], 42);
        let med_packed = u32::from_le_bytes(med[3..7].try_into().unwrap());
        assert_eq!((med_packed >> 21) & 7, 0); // strength 2 -> 1 (encoded 0)
        assert_eq!((med_packed >> 24) & 7, 4); // strength 8 -> 5 (encoded 4)

        let weak = scale_encoded(vib, Intensity::Weak);
        let weak_packed = u32::from_le_bytes(weak[3..7].try_into().unwrap());
        assert_eq!((weak_packed >> 21) & 7, 0); // active zone stays >= 1
        assert_eq!((weak_packed >> 24) & 7, 2); // strength 8 -> 3 (encoded 2)
    }
}
