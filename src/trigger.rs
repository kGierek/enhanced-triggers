//! The trigger effects of the PS5 build as the title creates them, their encoding as the DualSense's 11 bytes each, and
//! the effects that this mod defines for weapons, vehicles and other situations.
//!
//! The kinds of effects and their values (bytes from +0x10 of the title's object) are those of the PS5 handler; the
//! encodings are the controller's. Ported from lobomfz/VIctory-xmem#273 (`pad_effects.rs`, `dualsense.rs`).

/// Intensity of an adaptive trigger effect: scales the resistance and the amplitude of vibrations. `Weak` and `Medium`
/// keep active zones above zero; `Off` releases the trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Intensity {
    Strong = 0,
    Medium = 1,
    Weak = 2,
    Off = 3,
    /// Close to the most that the controller can do.
    Hard = 4,
}

#[allow(dead_code)] // kept as in PR #273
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
            Self::Hard => [3, 5, 6, 7, 8, 8, 8, 8][usize::from(s - 1)],
            Self::Medium => ((u16::from(s) * 2 + 1) / 3).clamp(1, 8) as u8,
            Self::Weak => ((u16::from(s) + 1) / 3).clamp(1, 8) as u8,
            Self::Off => 0,
        }
    }
}

/// Scales an encoded 11-byte DualSense trigger effect (`0x21` Feedback, `0x22` Bow, `0x25` Weapon, `0x26` Vibration,
/// `0x27` Machine) by `intensity`.
///
/// - `Strong` returns `effect` unchanged.
/// - `Off` returns `[0; 11]`: no effect, the trigger is released.
/// - The others scale the strength (1 to 8) of each active zone; every active zone keeps at least 1. A gallop
///   (`0x23`) has no strength parameter and stays unchanged.
pub(crate) fn scale_encoded(effect: [u8; 11], intensity: Intensity) -> [u8; 11] {
    if intensity == Intensity::Strong || effect[0] == 0 {
        return effect;
    }
    if intensity == Intensity::Off {
        return [0u8; 11];
    }
    // Effects in half steps are already generated for the configured strength.
    if effect[0] == HALVED {
        return effect;
    }
    each(effect, |_, s| intensity.scale_strength(s))
}

/// Scales a resistance to `percent` of its strength; every active zone keeps at least 1. Vibrations are returned
/// unchanged.
pub(crate) fn heavier(effect: [u8; 11], percent: u8) -> [u8; 11] {
    if shakes(&effect) { effect } else { each(effect, |_, s| ((u32::from(s) * u32::from(percent) + 50) / 100).clamp(1, 8) as u8) }
}

/// The strength of an encoded effect in each zone, 0 to 8. A weapon's pull, a bow and a machine effect have one
/// strength for all zones; a gallop has no strength parameter and counts as 8.
pub(crate) fn strengths(effect: &[u8; 11]) -> [u8; 10] {
    let (active, packed) = (u16::from_le_bytes([effect[1], effect[2]]), u32::from_le_bytes([effect[3], effect[4], effect[5], effect[6]]));
    match effect[0] {
        0x21 | HALVED | 0x26 => std::array::from_fn(|zone| if active >> zone & 1 == 0 { 0 } else { (packed >> (3 * zone) & 7) as u8 + 1 }),
        0x25 | 0x22 => [(effect[3] & 7) + 1; 10],
        0x23 => [8; 10],
        0x27 => [(effect[3] & 7).max(effect[3] >> 3 & 7); 10],
        _ => [0; 10],
    }
}

/// Whether an encoded effect is a vibration. The strength of a vibration is set by its own option, not by that of
/// resistances.
pub(crate) fn shakes(effect: &[u8; 11]) -> bool {
    matches!(effect[0], 0x23 | 0x26 | 0x27)
}

/// The zones of a resistance in half steps. `None`: another kind of effect.
pub(crate) fn halves(effect: &[u8; 11]) -> Option<[u8; 10]> {
    match effect[0] {
        HALVED => Some(strengths(effect)),
        0x21 => Some(strengths(effect).map(|s| 2 * s)),
        _ => None,
    }
}

/// The resistance with these zones in half steps. Half steps exist only up to half of the maximum strength.
pub(crate) fn from_halves(zones: [u8; 10]) -> [u8; 11] {
    encode(if zones.iter().all(|&h| h <= 8) { Trigger::Halves(zones) } else { Trigger::MultiFeedback(zones.map(|h| h.div_ceil(2))) })
}

/// A resistance that has faded by `gone` of `of` steps. Any other effect is returned unchanged.
pub(crate) fn faded(effect: [u8; 11], gone: u8, of: u8) -> [u8; 11] {
    let Some(zones) = halves(&effect).filter(|_| gone > 0) else { return effect };
    let left = of.saturating_sub(gone);
    from_halves(zones.map(|zone| (zone * left + of / 2) / of))
}

/// A vibration that has faded by `gone` of `of` steps; `None`: nothing is left of it.
pub(crate) fn quieter(effect: Trigger, gone: u8, of: u8) -> Option<Trigger> {
    let left = of.saturating_sub(gone);
    let less = |a: u8| if a == 0 { 0 } else { ((a * left + of / 2) / of).max(1) };
    match effect {
        _ if gone == 0 => Some(effect),
        _ if left == 0 => None,
        Trigger::MultiVibration { frequency, amplitudes } => Some(Trigger::MultiVibration { frequency, amplitudes: amplitudes.map(less) }),
        _ => Some(effect),
    }
}

/// A brake that is light over the first half of its travel and firm only in the last third: half of its resistance, then
/// three quarters. Any other effect is returned unchanged.
pub(crate) fn late(brake: [u8; 11]) -> [u8; 11] {
    let Some(zones) = halves(&brake) else { return brake };
    from_halves(std::array::from_fn(|zone| match zone {
        0..=4 => zones[zone].div_ceil(2),
        5..=6 => (3 * zones[zone]).div_ceil(4),
        _ => zones[zone],
    }))
}

/// `effect` with new strengths (1 to 8) in the zones that have one. `to`: the new strength for a zone and its old
/// strength.
fn each(mut effect: [u8; 11], to: impl Fn(usize, u8) -> u8) -> [u8; 11] {
    let was = strengths(&effect);
    let put = |zone: usize| u32::from(to(zone, was[zone]).clamp(1, 8) - 1);
    match effect[0] {
        0x21 | HALVED | 0x26 => {
            let packed = (0..10).filter(|&zone| was[zone] > 0).fold(0, |all, zone| all | put(zone) << (3 * zone));
            effect[3..7].copy_from_slice(&packed.to_le_bytes());
        }
        0x25 => effect[3] = put(0) as u8,
        // Both strengths of a bow: the resistance, and the force with which it snaps back.
        0x22 => effect[3] = [0, 3].into_iter().fold(0, |all, at| all | (to(0, (effect[3] >> at & 7) + 1).clamp(1, 8) - 1) << at),
        0x27 => effect[3] = [0, 3].into_iter().map(|at| (effect[3] >> at & 7, at)).filter(|(s, _)| *s > 0).fold(0, |all, (s, at)| all | to(0, s).clamp(1, 7) << at),
        _ => {}
    }
    effect
}

/// A trigger effect: the modes of the PS5 build as the title describes them, and from `Halves` on further ones that
/// only this mod uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Off,
    /// Resistance from `position` (0-9) on, `strength` 1-8.
    Feedback {
        position: u8,
        strength: u8,
    },
    /// Resistance between `start` (2-7) and `end` (start+1..=8), after which the trigger breaks.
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
    /// Resistance per zone in half steps, 0-8 each: 1 is half of the controller's lightest strength (see [`settle`]).
    Halves([u8; 10]),
    // Three rarely documented modes that the title never uses. The controller's status does not show whether it plays
    // them (it reports no effect), and other firmware versions may not support them, so nothing may depend on them. The
    // next effect on the same trigger replaces them like any other.
    /// Resistance from `start` (0-7) to `end` (start+1..=8) with `strength` 1-8, which snaps back with force `snap` 1-8
    /// when the trigger is released.
    #[allow(dead_code)] // no effect of the mod uses it
    Bow {
        start: u8,
        end: u8,
        strength: u8,
        snap: u8,
    },
    /// Two pulses per cycle between `start` (0-8) and `end` (start+1..=9), at `frequency` cycles per second. The
    /// positions of the pulses are in eighths of a cycle: `first` 0-6, `second` first+1..=7. Examples: a heartbeat with
    /// 1 and 3 at one cycle per second, a gallop with 2 and 3 at two. At much higher frequencies the two pulses can no
    /// longer be told apart.
    #[allow(dead_code)] // no effect of the mod uses it
    Galloping {
        start: u8,
        end: u8,
        first: u8,
        second: u8,
        frequency: u8,
    },
    /// Vibration at `frequency` Hz between `start` (0-8) and `end` (start+1..=9) whose amplitude alternates between
    /// `one` and `other` (0-7 each); one full alternation lasts `period` tenths of a second.
    Machine {
        start: u8,
        end: u8,
        one: u8,
        other: u8,
        frequency: u8,
        period: u8,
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
        Trigger::Halves(s) => zones(&mut out, HALVED, &s),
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
        // Encoding of these three modes according to public documentation (Nielk1's TriggerEffectGenerator and the Game
        // Controller Collective's wiki): the first and the last zone as two bits, then the parameters.
        Trigger::Bow { start, end, strength, snap } => {
            let start = start.min(7);
            if strength == 0 || snap == 0 {
                out[0] = 0x05;
            } else {
                out[0] = 0x22;
                out[1..3].copy_from_slice(&(1u16 << start | 1 << end.clamp(start + 1, 8)).to_le_bytes());
                out[3] = (strength.min(8) - 1) | (snap.min(8) - 1) << 3;
            }
        }
        Trigger::Galloping { start, end, first, second, frequency } => {
            let (start, first) = (start.min(8), first.min(6));
            if frequency == 0 {
                out[0] = 0x05;
            } else {
                out[0] = 0x23;
                out[1..3].copy_from_slice(&(1u16 << start | 1 << end.clamp(start + 1, 9)).to_le_bytes());
                out[3] = second.clamp(first + 1, 7) | first << 3;
                out[4] = frequency;
            }
        }
        Trigger::Machine { start, end, one, other, frequency, period } => {
            let start = start.min(8);
            if frequency == 0 || (one, other) == (0, 0) {
                out[0] = 0x05;
            } else {
                out[0] = 0x27;
                out[1..3].copy_from_slice(&(1u16 << start | 1 << end.clamp(start + 1, 9)).to_le_bytes());
                out[3] = one.min(7) | other.min(7) << 3;
                out[4..6].copy_from_slice(&[frequency, period]);
            }
        }
    }
    out
}

/// Internal mode byte of a resistance in half steps ([`Trigger::Halves`]), in place of 0x21. The controller does not
/// know it and never receives it: [`powered`] replaces it.
const HALVED: u8 = 0xA1;
/// The controller can reduce the power of both trigger motors together, in steps of one eighth, 0 to 7. This many steps
/// are half of the power.
pub(crate) const HALF: u8 = 4;

/// An effect in whole steps, for which the motors keep their full power: half steps are rounded up.
pub(crate) fn whole(effect: [u8; 11]) -> [u8; 11] {
    if effect[0] != HALVED {
        return effect;
    }
    let mut is = each(effect, |_, s| s.div_ceil(2));
    is[0] = 0x21;
    is
}

/// The power of the trigger motors that a pair of effects requires. The setting applies to both triggers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Needs {
    /// Half of it: there are half steps, and the strengths of the other effect can be doubled.
    Half,
    /// Either: there are no half steps, and all strengths can be doubled.
    Any,
    /// All of it: a strength cannot be doubled, or a trigger is left to the layer.
    Full,
}

pub(crate) fn needs(want: [Option<[u8; 11]>; 2]) -> Needs {
    let halved = |b: &[u8; 11]| b[0] == HALVED;
    if !want.iter().all(|b| b.is_some_and(|b| halved(&b) || strengths(&b).iter().all(|s| 2 * s <= 8))) {
        Needs::Full
    } else if want.iter().flatten().any(halved) {
        Needs::Half
    } else {
        Needs::Any
    }
}

/// The effects of the report for the full or for half of the power of the trigger motors. At full power half steps are
/// rounded up to whole ones. At half power all other strengths are doubled, which leaves the effect as it was; those that
/// cannot be doubled are at the maximum.
pub(crate) fn at_power(want: [Option<[u8; 11]>; 2], half: bool) -> [Option<[u8; 11]>; 2] {
    want.map(|b| {
        b.map(|mut b| match (b[0] == HALVED, half) {
            (true, true) => {
                b[0] = 0x21;
                b
            }
            (true, false) => whole(b),
            (false, true) => each(b, |_, s| 2 * s),
            (false, false) => b,
        })
    })
}

/// The effects of the report for the full or for half of the power of the trigger motors ([`at_power`]), and by how many eighths it is to be
/// reduced for them.
pub(crate) fn powered(want: [Option<[u8; 11]>; 2], half: bool) -> ([Option<[u8; 11]>; 2], u8) {
    (at_power(want, half), if half { HALF } else { 0 })
}

/// Converts the requested effects of L2 and R2 into those of the report, with half of the power for effects in half steps and otherwise all of it. If
/// that is not possible, half steps are rounded up. `can`: the report has a field for the motor power.
#[cfg(test)]
pub(crate) fn settle(want: [Option<[u8; 11]>; 2], can: bool) -> ([Option<[u8; 11]>; 2], u8) {
    powered(want, can && needs(want) == Needs::Half)
}

/// Which trigger effects the controller receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// No trigger effects: both triggers are free.
    Off,
    /// Those of the title: both triggers are left to the layer.
    Game,
    /// In a vehicle L2 and R2 act as pedals, and each known weapon group has effects of its own (see [`enhance_on`]);
    /// all others are as the title builds them.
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

/// Whether `effect` is the title's brake on L2 in a vehicle: a resistance that begins only after some free travel (the
/// title starts it at zone 5 to 7). The aiming effect has a resistance from the first zone on.
pub(crate) fn is_vehicle_brake(effect: Trigger) -> bool {
    matches!(effect, Trigger::MultiFeedback(z)
        if z[..3].iter().all(|&s| s == 0) && z[3..].iter().any(|&s| s > 0))
}

/// Value of [`Options::throttle`] and [`Options::bike_throttle`]: the title's own effect on R2 (issue #1, YFTX04), a
/// notch of 1 of 8 at 70% of the travel, free before and after it.
pub(crate) const GAMES: u8 = 9;

/// Value of [`Options::throttle`], [`Options::bike_throttle`], [`Options::brake`] and [`Options::bike_brake`]: lighter
/// than the controller's lightest step (1 of 8), which is still heavy for a throttle or a brake.
pub(crate) const FEATHER: u8 = 8;
/// The throttle at [`FEATHER`]: from half of the travel on, as [`FROM_HALF`], at half its strength.
pub(crate) const FEATHERED: Trigger = Trigger::Halves([0, 0, 0, 0, 0, 1, 1, 1, 1, 1]);

/// Whether `effect` is the title's notch on R2 in a vehicle: a resistance in a single zone beyond the middle of the
/// travel.
pub(crate) fn is_throttle_notch(effect: Trigger) -> bool {
    matches!(effect, Trigger::MultiFeedback(z)
        if z.iter().filter(|&&s| s > 0).count() == 1 && z[..5].iter().all(|&s| s == 0))
}

/// The options of [`Style::Enhanced`], as configured in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    /// The effects with a weapon in hand are those of this mod; false: those of the layer, as without the mod.
    pub guns: bool,
    /// Whose effects are used in cars, on motorcycles and bicycles, in boats, and in aircraft: 0 none (free), 1 the
    /// layer's, 2 this mod's.
    pub vehicles: [u8; 4],
    /// The R2 pull of weapons: 0 off, 1 light (the same for all), 2 adaptive (one per weapon group), 3 the title's own,
    /// [`AT_THE_SHOT`].
    pub weapons: u8,
    /// Firing vibration: 0 off, 1 light, 2 normal, 3 strong, [`KICKS`].
    pub bursts: u8,
    /// L2 while aiming: 0 off, 1 light (the same for all), 2 adaptive (heavier
    /// with heavier weapons), [`INTO_THE_SIGHTS`].
    pub aim: u8,
    /// Strength of resistances and clicks: of weapons, of cars, of motorcycles and bicycles. Boats and aircraft always
    /// use the full strength. Vibrations have options of their own.
    pub strength: [Intensity; 3],
    /// The brake (L2) of a car: 0 off, 1 light, 2 medium, 3 firm, [`FEATHER`]; and that of a motorcycle or a bicycle.
    pub brake: u8,
    pub bike_brake: u8,
    /// Additional free zones before the resistance of the brake begins (0 to 3), for cars and for motorcycles. The
    /// first two zones are always free.
    pub brake_from: u8,
    pub bike_brake_from: u8,
    /// Pulses on L2 while a wheel is about to lock ([`abs`]), for cars and for motorcycles: 0 off, 1 light, 2 normal, 3
    /// strong, 4 on top of the brake's resistance ([`pulsed`]).
    pub abs: u8,
    pub bike_abs: u8,
    /// The throttle (R2) of a vehicle: 0 off, 1 the lightest resistance over the whole travel, 2 the same from half of
    /// the travel on; [`FEATHER`], [`GAMES`].
    pub throttle: u8,
    /// With a grenade in hand, R2 clicks at the very end of its travel ([`idle_r2`]).
    pub throw_click: bool,
    /// While the player aims (barrel.rs): each round pushes L2, and a hit that the player takes jerks it, each 0 off, 1 light, 2 normal,
    /// 3 strong.
    pub climb: u8,
    pub jerk: u8,
    /// With the sticky bomb in hand, R2 acts as its button ([`sticky_r2`]).
    pub sticky: bool,
    /// While a vehicle reverses, L2 has the effect of the throttle ([`throttle`]); the title sends no brake then.
    pub reverse: bool,
    /// A click at the very end of R2 ([`EMPTY`]) while the aimed weapon has no ammunition left.
    pub empty_click: bool,
    /// The effects on both triggers while a car ([`START_CAR`]) and while a motorcycle ([`START_BIKE`]) is started.
    pub start_car: bool,
    pub start_bike: bool,
    /// The throttle (R2) of a motorcycle: 0 off, 1 light, 2 medium, 3 strong, 4 light from half of the travel on
    /// ([`bike_throttle`]); [`FEATHER`], [`GAMES`].
    pub bike_throttle: u8,
    /// Vibration on R2 ([`LAUNCH`]) while a car pulls away at full throttle: 0 off, 1 light, 2 normal, 3 strong. Not
    /// offered in the menu; for a boat, feel.rs puts `boat_engine` into this field.
    pub launch: u8,
    /// The lightest resistance on the throttle only while a car pulls away, instead of `throttle`.
    pub slow_throttle: bool,
    /// Boats: the throttle lever ([`boat_lever`]), ahead on R2 and astern on L2; and the vibration of the engine at
    /// full throttle ([`BOAT_ENGINE`]), with the levels of [`Options::launch`].
    pub boat_throttle: u8,
    pub boat_engine: u8,
    /// The lines of a parachute on L2 and R2 ([`line`]): 0 off, 1 light from half of the travel on, 2 light, 3 medium,
    /// 4 firm; and the jolt when the canopy opens ([`canopy`]): 0 off to 3 strong.
    pub chute: u8,
    pub chute_jolt: u8,
    /// Holding hands ([`hand`]): 0 off to 6 medium; a heartbeat ([`HEART`]): 0 off to 3 strong.
    pub hands: u8,
    pub hands_beat: u8,
    /// Planes: the resistance of both levers, 0 off, 1 light, 2 medium. Helicopters: that of L2 (down) and of R2 (up),
    /// 0 off to 3 firm.
    pub levers: u8,
    pub heli: [u8; 2],
    /// The notch of the speed limiter on R2 in a car (limiter.rs): 0 off, 1 light to 4 extra firm; and the zone of all notches, 3 to 9 (30% to 90% of
    /// the travel).
    pub notch: u8,
    pub notch_zone: u8,
    /// The notch on L2 while a car reverses: 0 off, 1 light to 4 extra firm.
    pub reverse_notch: u8,
    /// The brake of a heavy vehicle: 0 as that of a car, 1 firmer, 2 much firmer.
    pub heavy_brake: u8,
    /// Vibration on R2 while the wheels spin in place ([`BURNOUT`]) and, for a moment, while they spin on the move
    /// ([`SPIN`]): 0 off, 1 light, 2 normal, 3 strong.
    pub burnout: u8,
    /// Clicks on L2 when the handbrake is pulled ([`RATCHET`]), with the levels of [`Options::burnout`].
    pub handbrake: u8,
    /// A jolt on both triggers at a crash or an explosion; and pulses for the handling of a gun (reload, pump) on the
    /// trigger of the hand that performs it ([`crate::jolts`]). Both with the levels of [`Options::burnout`].
    pub jolt: u8,
    pub reload: u8,
    /// Misfires of a damaged engine ([`COUGH`]): 0 off, 1 rarely, 2 normally, 3 often.
    pub cough: u8,
    /// The speed limiter's notch on a motorcycle's throttle grip: 0 off, 1 light to 4 extra firm. It can differ from that of cars, as a layer may have
    /// a limiter for cars only.
    pub bike_notch: u8,
    /// As [`Options::launch`], for a fast motorcycle that pulls away hard.
    pub bike_launch: u8,
    /// As [`Options::launch`] but on L2, for a fast car that pulls away hard in reverse.
    pub back_launch: u8,
    /// A gear change of a car on the throttle (R2) and while braking (L2): 0 off, 1 light, 2 normal, 3 strong.
    pub gear_shift: u8,
    pub gear_brake: u8,
    /// The nozzle of a petrol pump on R2 ([`nozzle`]): 0 off, 1 light, 2 normal, 3 strong.
    pub refuel: u8,
    /// A gear change of a motorcycle on the throttle and while braking, with the levels of `gear_shift`.
    pub bike_gear_shift: u8,
    pub bike_gear_brake: u8,
    /// Vibration on R2 at top speed with full throttle ([`LIMIT`]): 0 off, 1 a short pulse, 2 constant.
    pub limit: u8,
    /// Beats of the engine at high revs on the throttle (revs.rs), for cars and for motorcycles: 0 off, 1-3 light to
    /// strong.
    pub rev_limit: u8,
    pub bike_rev_limit: u8,
    /// In which gears the engine beats at high revs ([`crate::revs::How::gears`]).
    pub rev_gears: u8,
    /// The kayak and the inflatables, which are paddled by hand: 0 the title's own effects, 1-4 a resistance on both
    /// triggers ([`paddle`]). The inflatables also 5-6: pulsing vibration while R2 is held ([`PADDLE`]).
    pub kayak: u8,
    pub inflatable: u8,
    /// The inflatables: R2 as air in rubber (float.rs), 0 off to 3 strong.
    pub rubber: u8,
    /// A jolt on both triggers when a car lands after a jump ([`landing`]): 0 off to 3 strong.
    pub landing: u8,
    /// Vibration on R2 while a plane ([`take_off`]) or a helicopter ([`rotor`]) takes off: 0 off to 3 strong.
    pub plane_engine: u8,
    /// R2 as the start switch or lever of an aircraft ([`START_SWITCH`], [`START_PLANE`]).
    pub air_start: bool,
    /// Weights in the gym: 0 free, 1 the title's own effects, 2 increasing resistance ([`crate::gym::growing`]); and
    /// kettlebells, for which the title has no effect.
    pub gym: u8,
    pub kettlebell: bool,
    /// Strength of the resistance of both.
    pub gym_strength: Intensity,
    /// Vibration on both triggers when a weight is too heavy or the arms get tired ([`STRUGGLE`], [`TREMBLE`],
    /// [`JERK`]), with the levels of [`Options::launch`].
    pub gym_buzz: u8,
    /// A jolt on both triggers when a weight falls on the player ([`HIT`]), with the levels of [`Options::launch`].
    pub gym_hit: u8,
    /// A jolt also when a leg machine is released and its weight falls back.
    pub gym_legs: bool,
    /// Fishing: the resistance of the rod; nibbles and bites, 0 off to 3 strong; the cutting of the line.
    pub rod: bool,
    pub bite: u8,
    pub line_cut: bool,
    /// R2 on a bicycle: 0 off, 1 the lightest resistance, 2 heavier when setting off and light once the bicycle is
    /// rolling ([`pedals`]).
    pub pedals: u8,
    /// The weapon-specific effects ([`crate::magic`]): each 0 off to 3 strong.
    pub specials: [u8; crate::magic::HOW_MANY],
    /// Pedal effects that follow the state of the vehicle ([`crate::pedals`]).
    pub drive: crate::pedals::Set,
}

/// The basic effects without the special ones, as a starting point for the tests. The defaults of the menu's options are
/// in settings.rs.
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
            bike_brake: 1,
            brake_from: 0,
            bike_brake_from: 0,
            abs: 1,
            bike_abs: 1,
            // Light from half of the travel: the first part is free, then the pedal resistance starts.
            throttle: 2,
            throw_click: true,
            climb: 0,
            jerk: 2,
            sticky: true,
            reverse: true,
            empty_click: true,
            start_car: true,
            start_bike: true,
            bike_throttle: 4,
            launch: 0,
            slow_throttle: false,
            // Light from half of the travel on, like the throttle of a car.
            boat_throttle: 2,
            boat_engine: 0,
            chute: 1,
            chute_jolt: 2,
            // 1: only at the end of the travel. A resistance from 70% of the travel on (3) is too strong as a default.
            hands: 1,
            hands_beat: 0,
            levers: 1,
            heli: [1; 2],
            notch: 0,
            notch_zone: 7,
            reverse_notch: 0,
            heavy_brake: 1,
            burnout: 1,
            handbrake: 0,
            jolt: 0,
            reload: 0,
            cough: 0,
            bike_notch: 0,
            bike_launch: 0,
            back_launch: 0,
            gear_shift: 1,
            gear_brake: 0,
            refuel: 2,
            bike_gear_shift: 1,
            bike_gear_brake: 0,
            limit: 0,
            rev_limit: 1,
            bike_rev_limit: 1,
            rev_gears: 0,
            // Both light from half of the travel.
            kayak: 1,
            inflatable: 1,
            rubber: 2,
            landing: 1,
            plane_engine: 1,
            air_start: true,
            gym: 2,
            kettlebell: true,
            gym_strength: Intensity::Medium,
            gym_buzz: 2,
            gym_hit: 2,
            gym_legs: true,
            rod: true,
            bite: 2,
            line_cut: true,
            pedals: 1,
            specials: [0; crate::magic::HOW_MANY],
            drive: crate::pedals::Set { rest: true, ..crate::pedals::Set::default() },
        }
    }
}

/// The title's effect on both triggers while the player starts a vehicle.
pub(crate) const STARTING: Trigger = Trigger::MultiFeedback([1; 10]);
/// The title's effect on L2 while a weapon is aimed.
pub(crate) const TITLE_AIM: Trigger = Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, 2, 2, 1]);

/// The title's effect on R2 in the minigame that starts a car: a faint vibration.
pub(crate) const HOTWIRE: Trigger = Trigger::Vibration {
    position: 0,
    amplitude: 3,
    frequency: 50,
};

/// [`Options::launch`]: engine and tyres under load, a rough vibration in the last part of the travel.
pub(crate) const LAUNCH: Trigger = Trigger::MultiVibration {
    frequency: 35,
    amplitudes: [0, 0, 0, 0, 0, 0, 1, 2, 2, 2],
};

/// [`Options::burnout`]: wheels spinning in place, a rough, fast vibration over the whole travel.
pub(crate) const BURNOUT: Trigger = Trigger::MultiVibration {
    frequency: 28,
    amplitudes: [1, 1, 1, 2, 2, 2, 2, 3, 3, 3],
};

/// [`Options::limit`]: the engine at its limit, a light, fast vibration at the end of the travel.
pub(crate) const LIMIT: Trigger = Trigger::MultiVibration {
    frequency: 45,
    amplitudes: [0, 0, 0, 0, 0, 0, 1, 2, 2, 2],
};

/// [`Options::cough`]: a misfire of a damaged engine, one short, strong pulse.
pub(crate) const COUGH: Trigger = Trigger::MultiVibration {
    frequency: 7,
    amplitudes: [5; 10],
};

/// [`Options::landing`]: one short, strong pulse. `level`: 1 light to 3 strong; `hard`: how hard the landing is (0 to
/// 2). The lightest amplitude is 3 of 8, as for the pulse of a gear change: 2 is hardly perceptible over such a short
/// time.
pub(crate) fn landing(level: u8, hard: u8) -> Trigger {
    let a = [[0; 3], [3, 4, 6], [4, 6, 8], [6, 8, 8]][usize::from(level.min(3))][usize::from(hard.min(2))];
    Trigger::MultiVibration { frequency: 9, amplitudes: [a; 10] }
}

/// [`Options::burnout`]: the wheels spin on the move, a light vibration at the end of the travel; and the moment at
/// which they grip again, one pulse.
pub(crate) const SPIN: Trigger = Trigger::MultiVibration { frequency: 24, amplitudes: [0, 0, 0, 0, 0, 2, 3, 4, 4, 4] };
pub(crate) const CAUGHT: Trigger = Trigger::MultiVibration { frequency: 9, amplitudes: [5; 10] };

/// [`Options::handbrake`]: the ratchet of the lever, three clicks in the duration of the effect (`CLICKS_MS` in
/// ride.rs).
pub(crate) const RATCHET: Trigger = Trigger::MultiVibration { frequency: 25, amplitudes: [5; 10] };

/// One pulse with the amplitude `hard` (of 8) at `hz` ([`crate::jolts`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Knock {
    pub hard: u8,
    pub hz: u8,
}

impl Knock {
    /// On a pedal: over the whole travel.
    pub(crate) fn on_a_pedal(self) -> Trigger {
        Trigger::MultiVibration { frequency: self.hz, amplitudes: [self.hard; 10] }
    }

    /// With a gun in hand, for a trigger at the position `pull`. A released trigger gets the pulse over the whole
    /// travel. One held at its end, as L2 is while aiming, gets it only there, so that it is never pushed back far
    /// enough to end the aiming. In between there is none.
    pub(crate) fn under_a_finger(self, pull: u8) -> Option<Trigger> {
        let from = match pull {
            0..25 => 0,
            25..205 => return None,
            205.. => 8,
        };
        Some(Trigger::MultiVibration { frequency: self.hz, amplitudes: std::array::from_fn(|zone| if zone >= from { self.hard } else { 0 }) })
    }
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

/// [`Options::hands_beat`]: one beat of the heartbeat.
pub(crate) const HEART: Trigger = Trigger::MultiVibration { frequency: 12, amplitudes: [3; 10] };

/// Parachute line being pulled down: slight slack, then continuously increasing resistance.
pub(crate) fn line(level: u8) -> Option<Trigger> {
    // Widely spaced values: 1-3, 1-5 and 2-7 cannot be told apart.
    let (start_strength, end_strength) = match level {
        0 => return None,
        // Same as for the throttle of a car and the kayak.
        1 => return Some(FROM_HALF),
        2 => (1, 3),
        3 => (2, 6),
        _ => (4, 8),
    };
    Some(Trigger::Slope { start: 2, end: 9, start_strength, end_strength })
}

/// [`Options::plane_engine`] for a helicopter that takes off: its rotor, slower and rougher than a plane's engine. 1
/// light, 2 normal, 3 strong.
pub(crate) fn rotor(level: u8) -> Trigger {
    let a = [0, 2, 4, 6][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: 14, amplitudes: [0, 0, a, a, a, a, a, a, a, a] }
}

/// [`Options::plane_engine`] for a plane: its engine at full throttle. The effect starts at 80% of the travel and lasts
/// until R2 is back at 70% ([`crate::ride::launch`]), so the levels have to differ in that range. An amplitude of 1 of
/// 8 is not perceptible.
pub(crate) fn take_off(level: u8) -> Trigger {
    let a = [0, 2, 3, 5][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: 22, amplitudes: [0, 0, 0, 0, 0, 0, a, a, a, a] }
}

/// [`Options::chute_jolt`]: the canopy catches the air, a jolt in both lines. 1 light to 3 strong.
pub(crate) fn canopy(level: u8) -> Trigger {
    Trigger::MultiVibration { frequency: 8, amplitudes: [[0, 3, 5, 8][usize::from(level.min(3))]; 10] }
}

/// The nozzle of a petrol pump in the player's hand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Nozzle {
    /// Its lever, whether the fuel flows or not.
    Lever,
    /// The tank is full and the valve closes: the lever gives way, and then knocks against the finger once.
    GivesWay,
    Knocks,
}

/// [`Options::refuel`], 1 light to 3 strong. The lever is free for the first fifth of the travel; its resistance then
/// increases a little towards the end, and remains the same for as long as it is held. All strengths are whole steps, which
/// leave the actuators in the grips at full power ([`needs`]). A knock is perceptible only where there is no resistance
/// just before it.
pub(crate) fn nozzle(is: Nozzle, level: u8) -> Trigger {
    const LEVER: [[u8; 10]; 4] = [[0; 10], [0, 0, 1, 1, 1, 1, 2, 2, 2, 2], [0, 0, 2, 2, 2, 2, 3, 3, 3, 3], [0, 0, 3, 3, 4, 4, 4, 5, 5, 5]];
    let level = usize::from(level.min(3));
    match is {
        Nozzle::Lever => Trigger::MultiFeedback(LEVER[level]),
        Nozzle::GivesWay => Trigger::Off,
        Nozzle::Knocks => Trigger::Feedback { position: 0, strength: [0, 4, 5, 7][level] },
    }
}

/// Water resistance against a paddle or the player's hands: 1 light from half of the travel,
/// 2 light, 3 medium, 4 firm.
pub(crate) fn paddle(level: u8) -> Trigger {
    match level {
        0 => Trigger::Off,
        1 => FROM_HALF,
        // Two steps apart: single steps are hard to distinguish.
        _ => Trigger::Feedback { position: 1, strength: [1, 3, 5][usize::from(level.min(4) - 2)] },
    }
}

/// Paddling an inflatable by hand: a soft and slow pulsing vibration, active while the water is
/// pushed.
pub(crate) const PADDLE: Trigger = Trigger::MultiVibration {
    frequency: 14,
    amplitudes: [2; 10],
};

/// [`Options::gym_hit`]: a rough jolt over the whole travel, as the triggers have just been released.
pub(crate) const HIT: Trigger = Trigger::MultiVibration {
    frequency: 14,
    amplitudes: [7; 10],
};

/// [`Options::bite`]: a fish tests the bait; and it bites. Only on R2; the duration of the latter is one pulse or
/// several (fishing.rs).
pub(crate) const NIBBLE: Trigger = Trigger::MultiVibration {
    frequency: 20,
    amplitudes: [2; 10],
};
pub(crate) const BITE: Trigger = Trigger::MultiVibration {
    frequency: 12,
    amplitudes: [7; 10],
};

/// [`Options::line_cut`]: the fishing line is cut, two pulses.
pub(crate) const SNIP: Trigger = Trigger::MultiVibration {
    frequency: 5,
    amplitudes: [8; 10],
};

/// [`Options::gym_buzz`]: a jerk on the way up with less than 10% of the stamina left (gym.rs). Weaker than [`HIT`].
pub(crate) const JERK: Trigger = Trigger::MultiVibration {
    frequency: 12,
    amplitudes: [0, 0, 0, 3, 5, 5, 5, 5, 5, 5],
};

/// Trembling of tired arms while hanging from a bar. An amplitude of 1 of 8 alone is not perceptible.
pub(crate) const TREMBLE: Trigger = Trigger::MultiVibration {
    frequency: 20,
    amplitudes: [1, 1, 2, 2, 2, 2, 2, 2, 2, 2],
};

/// [`Options::gym_buzz`]: shaking arms. The triggers are held at their end then, so the first part of the travel has no
/// vibration.
pub(crate) const STRUGGLE: Trigger = Trigger::MultiVibration {
    frequency: 30,
    amplitudes: [0, 0, 0, 0, 1, 2, 3, 3, 3, 3],
};

/// [`Options::boat_engine`]: slower and deeper than a car's.
pub(crate) const BOAT_ENGINE: Trigger = Trigger::MultiVibration {
    frequency: 22,
    amplitudes: [0, 0, 0, 0, 0, 1, 2, 2, 2, 2],
};

/// [`Options::start_car`]: light, with two clicks in succession, like a key turned to its first and its second
/// position: a small resistance that ends, twice. Both are part of one effect, so that the second one is in place
/// however fast R2 is pulled. A new effect sent during the pull was rejected for the second click: it arrives too late.
pub(crate) const START_CAR: Trigger = Trigger::MultiFeedback([0, 0, 3, 3, 0, 0, 3, 3, 0, 0]);

/// [`Options::start_bike`]: a kick lever, with a resistance that increases along the travel and ends abruptly before
/// its end.
pub(crate) const START_BIKE: Trigger = Trigger::MultiFeedback([1, 1, 2, 3, 4, 5, 6, 8, 0, 0]);

/// [`Options::air_start`]: the switch of a helicopter or of the Lazer, one click; the lever of a plane, pushed forward
/// against an increasing resistance.
pub(crate) const START_SWITCH: Trigger = Trigger::Weapon {
    start: 3,
    end: 5,
    strength: 4,
};
pub(crate) const START_PLANE: Trigger = Trigger::MultiFeedback([1, 1, 2, 3, 3, 4, 5, 6, 0, 0]);

/// [`Options::bike_throttle`]: the spring of the throttle grip, constant after a short free travel; or only from half
/// of the travel on, at the lowest strength. Generated for the configured strength of motorcycles: if it were scaled
/// afterwards, light, medium and strong would be identical at the weak setting (the controller has nothing below 1).
pub(crate) fn bike_throttle(options: Options) -> Option<Trigger> {
    let strong = match options.strength[2] {
        Intensity::Strong | Intensity::Hard => 5,
        Intensity::Medium => 4,
        _ => 3,
    };
    Some(match options.bike_throttle {
        0 | GAMES => return None,
        FEATHER => FEATHERED,
        4.. => FROM_HALF,
        level => Trigger::Feedback { position: 1, strength: [1, 2, strong][usize::from(level - 1)] },
    })
}

/// The throttle lever of a boat, as configured by [`Options::boat_throttle`]: 0 none, 1 light, 2 light from half of the
/// travel on (the first half free), 3 medium.
pub(crate) fn boat_lever(level: u8) -> Option<Trigger> {
    match level {
        0 => None,
        2 => Some(Trigger::Feedback { position: 5, strength: 1 }),
        3 => Some(Trigger::Feedback { position: 1, strength: 2 }),
        _ => Some(Trigger::Feedback { position: 1, strength: 1 }),
    }
}

/// The single long lever of the airboat, as configured by [`Options::boat_throttle`] (0 none): light at first, with a
/// resistance that increases along the travel; 2: only from half of the travel on.
pub(crate) fn long_lever(level: u8) -> Option<Trigger> {
    let (start, end_strength) = match level {
        0 => return None,
        2 => (5, 2),
        3 => (1, 3),
        _ => (1, 2),
    };
    Some(Trigger::Slope { start, end: 9, start_strength: 1, end_strength })
}

/// [`Options::empty_click`]: free over the whole travel, with a small, light click at the very end, like a hammer that
/// falls on an empty chamber.
pub(crate) const EMPTY: Trigger = Trigger::Weapon {
    start: 7,
    end: 8,
    strength: 2,
};

/// Zone of the notch that the title or a layer requests with the speed limiter of the PS5.
pub(crate) const NOTCH_AT: u8 = 7;

/// `pedal` with a notch of the speed limiter in `zone` (3 to 9): one bump in the travel, 1, 2, 4 or 6 of 8 (`level` 1 to 4) above the resistance that
/// the pedal has there, right before it and right after it: next to the zone in which the resistance of a pedal begins, a lower one would only be an
/// earlier beginning. On the PS5 it is 1 of 8 on a free trigger, which is hardly perceptible on top of a resistance. The result must not be scaled by
/// a strength afterwards: the step would be lost. An effect that is not a resistance is returned unchanged.
pub(crate) fn notched(pedal: [u8; 11], level: u8, zone: u8) -> [u8; 11] {
    let step = [0, 1, 2, 4, 6][usize::from(level.min(4))];
    let (at, mut zones) = (usize::from(zone.clamp(3, 9)), strengths(&pedal));
    let under = zones[at - 1..(at + 2).min(10)].iter().copied().max().unwrap_or(0);
    match pedal[0] {
        _ if step == 0 => pedal,
        // Half steps exist only up to half of the maximum strength. Where that would take more than one of them from the notch, whole ones are used.
        HALVED if under + 2 * step <= 9 => {
            zones[at] = (under + 2 * step).min(8);
            encode(Trigger::Halves(zones))
        }
        HALVED => notched(whole(pedal), level, zone),
        0x21 | 0x05 | 0 => {
            zones[at] = (under + step).min(8);
            encode(Trigger::MultiFeedback(zones))
        }
        _ => pedal,
    }
}

/// The phases of a gear change: release, snap, vibration. `level`: 1 light to 3 strong. The snap pushes the finger back from any position of the
/// trigger: a pull weight would not be felt under a throttle that is fully pressed, as most gears change there.
pub(crate) fn shift(phase: crate::ride::Phase, level: u8) -> Trigger {
    let (push, buzz) = [(0, 0), (4, 3), (6, 5), (8, 8)][usize::from(level.min(3))];
    match phase {
        crate::ride::Phase::Release => Trigger::Off,
        crate::ride::Phase::Snap => Trigger::Feedback { position: 0, strength: push },
        crate::ride::Phase::Buzz => Trigger::Vibration { position: 0, amplitude: buzz, frequency: 60 },
    }
}

/// [`Options::throttle`]: the controller's lightest resistance, constant from the start of the travel (no step).
pub(crate) const THROTTLE: Trigger = Trigger::Feedback {
    position: 0,
    strength: 1,
};

/// The throttle of a vehicle, as configured by [`Options::throttle`] (`None`: free, or the title's own).
pub(crate) fn throttle(options: Options) -> Option<Trigger> {
    match options.throttle {
        0 | GAMES => None,
        1 => Some(THROTTLE),
        FEATHER => Some(FEATHERED),
        _ => Some(Trigger::Feedback { position: pedal_from(options), strength: 1 }),
    }
}

/// The zone from which on a car's throttle has a resistance: the first one, or with [`Options::throttle`] at 2 the
/// middle of the travel, with the first half free.
pub(crate) fn pedal_from(options: Options) -> u8 {
    if options.throttle >= 2 { 5 } else { 0 }
}

/// `effect` (a vibration) at the strength configured by an option: 1 light, 2 unchanged, 3 strong. Light is half of it,
/// but at least 2 of 8: a strength of 1 is not perceptible (pull-ups). Where half is barely below normal, the
/// vibration is also slower, so that it remains a distinct effect.
pub(crate) fn buzz(effect: Trigger, level: u8) -> Trigger {
    if let Trigger::Machine { start, end, one, other, frequency, period } = effect {
        let [one, other] = [one, other].map(|a| as_strong(a, level).min(7));
        return Trigger::Machine { start, end, one, other, frequency, period };
    }
    let Trigger::MultiVibration { frequency, amplitudes } = effect else { return effect };
    let most = amplitudes.into_iter().max().unwrap_or(0);
    let alike = level == 1 && most < as_strong(most, 1) + 2;
    Trigger::MultiVibration {
        frequency: if alike { (u16::from(frequency) * 2 / 3) as u8 } else { frequency },
        amplitudes: amplitudes.map(|a| as_strong(a, level)),
    }
}

/// The amplitude `a` (of 8) at the level of an option (see [`buzz`]).
pub(crate) fn as_strong(a: u8, level: u8) -> u8 {
    match level {
        0 => 0,
        1 => a.div_ceil(2).max(a.min(2)),
        2 => a,
        _ => (a * 2).min(8),
    }
}

/// [`Options::abs`]: the brake while the ABS is active, slow and distinct pulses wherever the trigger is held. 1 light,
/// 2 normal, 3 strong.
pub(crate) fn abs(level: u8) -> Trigger {
    let a = [0, 2, 4, 6][usize::from(level.min(3))];
    Trigger::MultiVibration { frequency: ABS_HZ[0], amplitudes: [0, 0, a, a, a, a, a, a, a, a] }
}

/// Frequency of these pulses (Hz), normally and where snow lies: there a wheel takes longer to grip again.
pub(crate) const ABS_HZ: [u8; 2] = [13, 9];
/// Value of [`Options::abs`]: the pulses are added to the resistance of the brake. The other levels are a vibration,
/// which leaves the trigger without resistance, exactly when the player brakes hardest.
pub(crate) const ON_THE_BRAKE: u8 = 4;

/// `brake` in one half of such a pulse. `up`: the half with the higher resistance. Where the brake is too firm to be
/// raised, it is lowered in the other half instead. Without a brake the higher half has a resistance of its own from
/// zone 2 on.
pub(crate) fn pulsed(brake: [u8; 11], up: bool) -> [u8; 11] {
    const MORE: u8 = 3;
    let more = if brake[0] == HALVED { 2 * MORE } else { MORE };
    match strengths(&brake).into_iter().max() {
        None | Some(0) if up => encode(Trigger::Feedback { position: 2, strength: MORE }),
        Some(most) if most > 0 && most <= 8 - 2 => if up { each(brake, |_, s| s + more.min(8 - most)) } else { brake },
        _ if up => brake,
        _ => each(brake, |_, s| s.saturating_sub(more)),
    }
}

/// `pedal` with a wall in `zone`, `above` steps higher than the pedal there. In the zone behind it the trigger breaks:
/// the resistance is two steps lower than that of the pedal. All other zones keep theirs. An effect that is not a
/// resistance is returned unchanged.
pub(crate) fn walled(pedal: [u8; 11], zone: u8, above: u8) -> [u8; 11] {
    let by = match pedal[0] {
        HALVED => 2,
        0x21 | 0x05 | 0 => 1,
        _ => return pedal,
    };
    let (at, mut zones) = (usize::from(zone.min(8)), strengths(&pedal));
    let gives = zones[at].min(zones[at + 1]).saturating_sub(2 * by);
    zones[at] = (zones[at] + by * above).min(8);
    zones[at + 1] = gives;
    encode(if by == 2 { Trigger::Halves(zones) } else { Trigger::MultiFeedback(zones) })
}

/// `pedal` with `above` steps more from `zone` on to the end of the travel: it becomes firmer and does not break. An effect
/// that is not a resistance is returned unchanged.
pub(crate) fn firmed(pedal: [u8; 11], zone: u8, above: u8) -> [u8; 11] {
    let by = match pedal[0] {
        HALVED => 2,
        0x21 | 0x05 | 0 => 1,
        _ => return pedal,
    };
    let mut zones = strengths(&pedal);
    zones[usize::from(zone.min(9))..].iter_mut().for_each(|s| *s = (*s + by * above).min(8));
    encode(if by == 2 { Trigger::Halves(zones) } else { Trigger::MultiFeedback(zones) })
}

/// [`Options::aim`] light: the lightest constant resistance, only over the second half of the travel, without a step
/// (the title's own effect begins in steps, which are perceived as a click).
pub(crate) const AIM: Trigger = Trigger::Feedback {
    position: 5,
    strength: 1,
};

/// [`Options::aim`] adaptive: the lightest constant resistance (no step), over a longer part of the travel for heavier
/// weapons: for a pistol only near the end, for a launcher from early on. An unknown weapon group is treated as a
/// pistol.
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

/// Value of [`Options::aim`]: L2 breaks once on the way into the aim and is free while aiming, so that holding it is
/// not tiring.
pub(crate) const INTO_THE_SIGHTS: u8 = 3;
/// [`INTO_THE_SIGHTS`]: the break on L2 for a weapon group, the firmer and the earlier the heavier the gun is. Where
/// the launcher makes R2 fire sooner, L2 also aims sooner, and the break is moved accordingly ([`fits`]). None for
/// weapons that are held in one hand and raised at once.
pub(crate) fn sights(group: u32, shot: Shot) -> Option<Trigger> {
    let (start, end, strength) = match group {
        group::SNIPER => (5, 7, 3),
        group::RIFLE | group::REPEATER | group::SHOTGUN => (5, 7, 2),
        group::MG | group::HEAVY => (3, 6, 3),
        group::LAUNCHER => (2, 6, 4),
        _ => return None,
    };
    Some(fits(Trigger::Weapon { start, end, strength }, shot))
}

/// The first half of the travel free, then the controller's lightest resistance.
pub(crate) const FROM_HALF: Trigger = Trigger::Feedback { position: 5, strength: 1 };

/// Bicycle pedals ([`Options::pedals`] 2): heavy when setting off, lighter with each speed step (0 to 3), light once
/// the bicycle is rolling. Generated for `strength` directly: if it were applied afterwards, two of the steps would be
/// identical at the weak setting.
pub(crate) fn pedals(step: u8, strength: Intensity) -> Trigger {
    let steps = match strength {
        Intensity::Strong | Intensity::Hard => [6, 4, 2],
        Intensity::Medium => [4, 3, 2],
        _ => [3, 2, 1],
    };
    steps.get(usize::from(step)).map_or(FROM_HALF, |&strength| Trigger::Feedback { position: 1, strength })
}

/// Electric scooter brake; the thumb lever uses [`FROM_HALF`] (the bicycle effects are far too
/// heavy for a scooter).
pub(crate) const SCOOTER_BRAKE: Trigger = Trigger::Slope { start: 5, end: 8, start_strength: 1, end_strength: 2 };

/// Levels of [`brake`] for motorcycles: the lightest brake lever, below a car's light pedal; and [`FEATHER`].
pub(crate) const LIGHTEST_BRAKE: u8 = 9;
const FEATHER_LEVER: u8 = 10;

/// A motorcycle's brake option (0 off, 1 light, 2 medium, 3 firm) as the level for [`brake`]:
/// one step lighter than for a car, so that a motorcycle's medium equals a car's light.
pub(crate) fn bike_brake(level: u8) -> u8 {
    match level {
        0 => 0,
        FEATHER => FEATHER_LEVER,
        1 => LIGHTEST_BRAKE,
        2 => 1,
        _ => 2,
    }
}

/// The brake level of a heavy vehicle for the car's option `level`: `more` steps firmer; [`FEATHER`] is the step below
/// light.
pub(crate) fn heavy_brake(level: u8, more: u8) -> u8 {
    match level {
        0 => 0,
        FEATHER if more > 0 => more,
        level => level + more,
    }
}

/// Whether the title requests a firmer brake than usual.
fn hard(title: Trigger) -> bool {
    matches!(title, Trigger::MultiFeedback(z) if z.iter().any(|&s| s >= 3))
}

/// The last zone in which the resistance of a brake may begin, so that some travel is left for it.
const LATEST: u8 = 6;

/// Zone in which a brake begins if its free travel is `more` zones longer than usual.
fn begins(more: u8) -> u8 {
    2 + more.min(LATEST - 2)
}

/// The zones of a brake (any unit) with a free travel that is `more` zones longer. The resistance is as high as before at
/// the end and rises faster, as in [`brake`].
pub(crate) fn later(zones: [u8; 10], more: u8) -> [u8; 10] {
    let from = zones.iter().position(|&s| s > 0).unwrap_or(zones.len());
    let to = (from + usize::from(more)).min(usize::from(LATEST));
    if to <= from {
        return zones;
    }
    let (long, short) = (9 - from, 9 - to);
    std::array::from_fn(|zone| zone.checked_sub(to).map_or(0, |way| {
        // Position in the original travel: whole zones, and the rest as a fraction of `short`.
        let (at, rest) = (from + way * long / short, way * long % short);
        let next = zones[(at + 1).min(9)];
        ((usize::from(zones[at]) * (short - rest) + usize::from(next) * rest + short / 2) / short) as u8
    }))
}

/// `brake`, `less` steps of the controller lighter; at least half a step remains in each zone that has a resistance. A brake
/// that needs the full power of the trigger motors ([`needs`]) still does so at the end of its travel: with half of the
/// power, R2 would change as well, which may be held at that moment.
pub(crate) fn softer(brake: [u8; 11], less: u8) -> [u8; 11] {
    let Some(zones) = halves(&brake).filter(|_| less > 0) else { return brake };
    let least = |zone: usize| match zones[zone] {
        0 => 0,
        s if s > 8 && zone == 9 => 9,
        _ => 1,
    };
    from_halves(std::array::from_fn(|zone| zones[zone].saturating_sub(2 * less).max(least(zone))))
}

/// The brake at [`FEATHER`]: it begins at half of the controller's lightest strength and increases in half steps up to
/// `most` at its end, which is about half of the light brake. Generated for `strength`; anything below one half step is
/// raised to one.
fn feather_brake(title: Trigger, most: u8, more: u8, strength: Intensity) -> Trigger {
    let (from, to) = if hard(title) { (2.0, f32::from(most) + 2.0) } else { (1.0, f32::from(most)) };
    let share = match strength {
        Intensity::Strong | Intensity::Hard => 1.0,
        Intensity::Medium => 2.0 / 3.0,
        Intensity::Weak => 1.0 / 3.0,
        Intensity::Off => return Trigger::Off,
    };
    let start = usize::from(begins(more));
    Trigger::Halves(std::array::from_fn(|zone| match zone.checked_sub(start) {
        None => 0,
        Some(_) => {
            let way = (zone.min(8) - start) as f32 / (8 - start) as f32;
            ((from + (to - from) * way) * share).round().max(1.0) as u8
        }
    }))
}

/// The brake of a car at `level` (as in [`Options::brake`]), scaled by `strength`.
pub(crate) fn brake_at(title: Trigger, level: u8, more: u8, strength: Intensity) -> [u8; 11] {
    match level {
        FEATHER => encode(feather_brake(title, 4, more, strength)),
        FEATHER_LEVER => encode(feather_brake(title, 2, more, strength)),
        _ => scale_encoded(encode(brake(title, level, more)), strength),
    }
}

/// The brake lever of a motorcycle at `level` (see [`brake`]): free travel, `more` zones longer, and then a resistance that
/// rises evenly to its end. It is made of half steps of the controller, which are not felt as steps, and generated for
/// `strength` directly; at the strong setting of the firm level they are whole ones.
pub(crate) fn bike_brake_at(title: Trigger, level: u8, more: u8, strength: Intensity) -> [u8; 11] {
    let by = match strength {
        Intensity::Weak => 0,
        Intensity::Medium => 1,
        Intensity::Strong | Intensity::Hard => 2,
        Intensity::Off => return encode(Trigger::Off),
    };
    // Resistance at the end of the lever (half steps).
    let most = match level {
        0 => return encode(Trigger::Off),
        FEATHER | FEATHER_LEVER => return encode(feather_brake(title, 2, more, strength)),
        LIGHTEST_BRAKE => [3, 4, 5][by],
        1 => [4, 6, 8][by],
        _ => [6, 9, 12][by],
    };
    let (most, start) = (if hard(title) { most + 2 } else { most }, begins(more));
    let long = 9 - start;
    from_halves(std::array::from_fn(|zone| (zone as u8).checked_sub(start).map_or(0, |way| 1 + ((most - 1) * way + long / 2) / long)))
}

/// The brake of a vehicle: a short free travel, `more` zones longer, then a resistance that increases to the firmness
/// of the level `brake`; firmer where the title requests that.
pub(crate) fn brake(title: Trigger, brake: u8, more: u8) -> Trigger {
    let hard = hard(title);
    let (from, to) = match brake {
        0 => return Trigger::Off,
        LIGHTEST_BRAKE | FEATHER | FEATHER_LEVER => (1, 2),
        1 => (1, 3),
        2 => (2, 6),
        3 => (3, 8),
        4 => (4, 8),
        _ => (5, 8),
    };
    Trigger::Slope {
        start: begins(more),
        end: 8,
        start_strength: if hard { (from + 1).min(8) } else { from },
        end_strength: if hard { (to + 2).min(8) } else { to },
    }
}

/// The effects of a weapon group in the [`Style::Enhanced`] style, modelled on the real triggers of such weapons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WeaponProfile {
    /// R2 while the weapon is drawn: the pull and where it breaks.
    pub r2: Trigger,
    /// R2 while it fires (the title's firing vibration): the amplitude, and
    /// the frequency (`None`: the title's own).
    pub fire: Option<(u8, Option<u8>)>,
}

/// The title's weapon groups: `joaat("GROUP_<NAME>")`, as returned by its `GET_WEAPONTYPE_GROUP`.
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
    /// Stun guns, for which the title keeps its own trigger effects.
    pub const STUN_GUN: u32 = 0x2926_8262;
    /// Fists and feet.
    pub const UNARMED: u32 = 0xA00F_C1E4;
}

/// The profile of a weapon group. A group that is not listed keeps the title's effects: melee and thrown weapons, for
/// which the title has none, and unknown groups. Where a gun fires before the trigger breaks, [`fits`] moves the break.
pub(crate) fn weapon_profile(group: u32) -> Option<WeaponProfile> {
    let pull = |start: u8, end: u8, strength: u8| Trigger::Weapon {
        start,
        end,
        strength,
    };
    let (r2, fire) = match group {
        // Pistols: short take-up, a firm wall halfway, a crisp break.
        group::PISTOL => (pull(3, 5, 5), None),
        // Revolvers: a long, heavy double-action pull that breaks just before the shot.
        group::REVOLVER => (pull(2, BEFORE_THE_SHOT, 7), None),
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
        group::LAUNCHER => (pull(2, BEFORE_THE_SHOT, 8), None),
        // Melee attacks with a button; thrown weapons get [`idle_r2`].
        group::MELEE | group::THROWN => return None,
        _ => return None,
    };
    Some(WeaponProfile { r2, fire })
}

/// Value of [`Options::weapons`]: each group has a pull of its own, and all of them break where the gun fires
/// ([`crate::shot`]).
pub(crate) const AT_THE_SHOT: u8 = 4;
/// The end zone with which a wall breaks just before the shot with most launchers, where the title fires at 75% of the
/// travel. Measured with the controller's status: a wall that ends in zone 5 breaks at 61% (150 to 162 of 255). Zone 6
/// therefore stands for 72%, and zone 7 for 83%.
pub(crate) const BEFORE_THE_SHOT: u8 = 6;

/// The position in R2's travel at which a gun fires, as zones for the walls and pushes that depend on it
/// ([`crate::shot`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Shot {
    /// For each of the two kinds of walls (`PULL` and `ZONES` in shot.rs), the end zone with which it breaks at the
    /// shot or just before it.
    pub ends: [u8; 2],
    /// Bit mask of the end zones with which a weapon's pull breaks only after the shot.
    pub behind: u16,
    /// A push that begins in this zone or later never moves the trigger back to the position at which the gun fires.
    pub push: u8,
}

impl Shot {
    /// The values until the position is known.
    pub(crate) const USUAL: Self = Self { ends: [BEFORE_THE_SHOT; 2], behind: 0, push: 8 };
}

impl Default for Shot {
    fn default() -> Self {
        Self::USUAL
    }
}

/// Adapts `wall`, a pull of this mod with a break of its own, to the shot: where the gun would fire before that break,
/// the pull ends sooner, and begins sooner if necessary. Only its strength is kept then.
pub(crate) fn fits(wall: Trigger, shot: Shot) -> Trigger {
    let to = shot.ends[crate::shot::PULL].clamp(3, 8);
    match wall {
        Trigger::Weapon { start, end, strength } if shot.behind >> end & 1 != 0 && to < end => Trigger::Weapon { start: start.min(to - 1), end: to, strength },
        _ => wall,
    }
}

/// The wall that this mod puts on R2 for a drawn gun of this group: its kind (`PULL` or `ZONES` in shot.rs) and the
/// zone in which it ends. None: there is no wall, or it is the title's.
pub(crate) fn wall_of(options: Options, group: u32, shot: Shot) -> Option<(usize, u8)> {
    let wall = match options.weapons {
        1 | 2 => fits(pull_of(weapon_profile(group)?, options), shot),
        AT_THE_SHOT => at_the_shot(group, shot)?,
        _ => return None,
    };
    Some(match wall {
        Trigger::Weapon { end, .. } => (crate::shot::PULL, end),
        Trigger::MultiFeedback(zones) => (crate::shot::ZONES, zones.iter().rposition(|&s| s > 0).map_or(0, |last| last as u8 + 1)),
        _ => return None,
    })
}

/// [`AT_THE_SHOT`]: the pull of a weapon group for a drawn gun. It breaks in the zone just before the shot, so that
/// click and shot coincide even in a slow pull. The groups therefore differ in the resistance up to that point and not
/// in its position, as far as there is room.
pub(crate) fn at_the_shot(group: u32, shot: Shot) -> Option<Trigger> {
    let [wall, last] = shot.ends.map(|end| end.clamp(3, 8));
    let pull = |start: u8, strength: u8| Some(Trigger::Weapon { start, end: wall, strength });
    // A resistance for each zone up to the break, and none after it: the drop to zero is the break.
    let zones = |of: fn(u8, u8) -> u8| Some(Trigger::MultiFeedback(std::array::from_fn(|zone| if (zone as u8) < last { of(zone as u8, last) } else { 0 })));
    match group {
        // Pistols: free, then a short crisp wall.
        group::PISTOL => pull((wall - 2).max(2), 4),
        // SMGs: the shortest possible pull, and light.
        group::SMG => pull(wall - 1, 2),
        // Repeaters: a longer, even pull.
        group::REPEATER => pull(3.min(wall - 1), 5),
        // Shotguns: a long pull, heavy from the start on.
        group::SHOTGUN => pull(2, 7),
        // Machine guns: the hardest wall.
        group::MG | group::HEAVY => pull(wall.saturating_sub(3).max(2), 8),
        // Assault rifles: two stages, a light one and then the wall.
        group::RIFLE => zones(|zone, end| match zone { 0 | 1 => 0, _ if zone + 2 >= end => 5, _ => 1 }),
        // Sniper rifles: the same with a thin, hard wall, on which the trigger can rest while aiming.
        group::SNIPER => zones(|zone, end| match zone { 0 | 1 => 0, _ if zone + 1 == end => 7, _ => 1 }),
        // Revolvers: the pull cocks the hammer, with a resistance that increases up to a fixed end, independent of the
        // position of the shot. These values are final.
        group::REVOLVER => Some(Trigger::MultiFeedback([0, 1, 2, 3, 4, 5, 6, 0, 0, 0])),
        // Launchers: heavy from the start on, and increasing to the maximum.
        group::LAUNCHER => zones(|zone, end| if zone == 0 { 0 } else { 3 + (5 * (zone - 1)).div_ceil(end - 2) }),
        _ => None,
    }
}

/// Value of [`Options::bursts`]: a push for each round of any gun, instead of the vibration, whose frequency is
/// independent of the rounds and which exists only for guns that keep firing.
pub(crate) const KICKS: u8 = 4;
/// Highest rate of fire with pushes (rounds per second). At a higher rate they would merge into one another: the
/// vibration is used then.
pub(crate) const KICKS_TO: u8 = 16;

/// The push for a round of this group, and its duration (ms). It is only behind the position at which the gun fires.
/// Otherwise it could move the trigger back so far that the title registers a release: an automatic gun would stop, or
/// the returning trigger would fire a second round.
pub(crate) fn kick(group: u32, shot: Shot) -> (Trigger, u64) {
    let (strength, ms) = match group {
        group::SMG => (3, 30),
        group::PISTOL => (4, 30),
        group::RIFLE | group::MG | group::HEAVY => (5, 30),
        _ => (8, 60),
    };
    (Trigger::Feedback { position: shot.push.clamp(4, 9), strength }, ms)
}

/// Whether each round of a gun of this group pushes R2; `rate`: its rounds per second (None: one round per pull). This
/// is the case at [`KICKS`], and at the strong level where the vibration cannot be stronger than at the normal one,
/// which already has the maximum amplitude (shotguns and machine guns).
pub(crate) fn pushes(options: Options, group: u32, rate: Option<u8>) -> bool {
    match options.bursts {
        KICKS => rate.is_none_or(|rate| rate <= KICKS_TO),
        3 => weapon_profile(group).and_then(|p| p.fire).is_some_and(|(own, _)| own == 8) && rate.is_none_or(|rate| rate <= KICKS_TO),
        _ => false,
    }
}

/// The K17 MCD, a pistol that keeps firing while R2 is held (found by YFTX04): its R2 is that of an SMG, its L2 that of
/// a pistol.
pub(crate) const K17: u32 = 0x58A6_DAA2;

/// Arras Bullhead, the speargun (a launcher by its weapon group): the title provides no trigger
/// effect for it, so the mod adds one.
pub(crate) const BULLHEAD: u32 = 0x9C77_67FE;

/// Speargun trigger: a tensioned band, firm from zone 4 on, with a break at the end of zone 7. Measured in a slow pull:
/// the bolt is released at 76% (194 to 196 of 255); [`fits`] moves the break if it comes after that.
pub(crate) const SPEARGUN: Trigger = Trigger::Weapon { start: 4, end: 7, strength: 6 };

/// The pull of the speargun as configured: light, [`SPEARGUN`], or at the shot ([`AT_THE_SHOT`]). The first two are
/// moved where they would break after the shot ([`fits`]).
pub(crate) fn speargun(options: Options, shot: Shot) -> Trigger {
    let end = shot.ends[crate::shot::PULL].clamp(3, 8);
    match options.weapons {
        1 => fits(LIGHT_PULL, shot),
        AT_THE_SHOT => Trigger::Weapon { start: 4.min(end - 1), end, strength: 6 },
        _ => fits(SPEARGUN, shot),
    }
}

/// The weapon group by which R2 is chosen: for an automatic pistol that of the SMGs.
pub(crate) fn r2_group(group: u32, hash: u32) -> u32 {
    if hash == K17 && group == group::PISTOL { group::SMG } else { group }
}

/// Replacement for the vibration of an automatic weapon for which the title sends none: the title's own one for an SMG,
/// before [`enhance_on`] adapts it to the weapon group.
pub(crate) const MADE_BURST: Trigger = Trigger::Vibration { position: 0, amplitude: 4, frequency: 14 };

/// The grenades among the thrown weapons, by weapon hash (Kerosene's list). They have a pin to pull; sticky bombs and
/// molotovs have none.
pub(crate) const GRENADES: [u32; 2] = [
    0xc24e_18bf, // Frag Grenade
    0x82ac_e2d4, // Flash Grenade
];

/// Sticky bomb: armed by a button on the bomb before it is thrown.
pub(crate) const STICKY: u32 = 0x25ea_e03c;
/// R2 with the sticky bomb in hand: free, with a click at the very end. `held`: pressed beyond the click; then a
/// resistance over the whole travel, like the spring of the button (a trigger cannot lock in place).
pub(crate) fn sticky_r2(held: bool) -> Trigger {
    if held { Trigger::Feedback { position: 0, strength: 5 } } else { Trigger::Weapon { start: 7, end: 8, strength: 5 } }
}
/// Whether the button is held: from the click on until R2 is almost released. `was`: the previous state.
pub(crate) fn sticky_held(was: bool, pull: u8) -> bool {
    pull >= if was { 30 } else { 240 }
}

/// R2 for a weapon in hand (its `group` and `hash`) for which the title has no effect on R2.
pub(crate) fn idle_r2(group: u32, hash: u32) -> Option<Trigger> {
    // A grenade (thrown with R2): free, then a small click at the very end, like a pin that is pulled.
    (group == group::THROWN && GRENADES.contains(&hash)).then_some(Trigger::Weapon {
        start: 7,
        end: 8,
        strength: 3,
    })
}

/// R2 for a drawn weapon, as configured by [`Options::weapons`].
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

/// Converts the title's effect on R2 for a weapon into that of `profile`.
fn for_weapon(effect: Trigger, profile: WeaponProfile, options: Options) -> Trigger {
    match effect {
        // Unchanged: the title's own pull.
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
                // Without vibration: the pull; with the title's own pull, nothing.
                0 if options.weapons == 3 => return Trigger::Off,
                0 => return pull_of(profile, options),
                1 => amplitude.div_ceil(2),
                2 | KICKS => amplitude,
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

/// `effect` on L2 (`left`) or R2 converted to the [`Style::Enhanced`] style; `weapon`: the group of the weapon in hand
/// (0: none). The brake and the throttle of a vehicle become pedals, the resistance while aiming becomes light or none,
/// and the pull and the vibration of a weapon become those of its group. Any other effect remains as the title built
/// it.
pub(crate) fn enhance_on(effect: Trigger, left: bool, weapon: u32, options: Options) -> Trigger {
    if left && is_vehicle_brake(effect) {
        brake(effect, options.brake, options.brake_from)
    } else if !left && is_throttle_notch(effect) {
        if options.throttle == GAMES { effect } else { throttle(options).unwrap_or(Trigger::Off) }
    } else if left && matches!(effect, Trigger::MultiFeedback(_)) {
        match options.aim {
            0 => Trigger::Off,
            1 => AIM,
            // Where the position of the shot is known, feel.rs replaces this.
            INTO_THE_SIGHTS => sights(weapon, Shot::USUAL).unwrap_or(Trigger::Off),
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

    /// "Very hard" is above "strong" at every strength below the greatest, keeps the order, and leaves vibrations as they are.
    #[test]
    fn very_hard_is_harder() {
        let of = |s: u8| Intensity::Hard.scale_strength(s);
        assert!((1..8).all(|s| of(s) > s && of(s) <= of(s + 1)) && of(8) == 8);
        let pull = encode(Trigger::MultiFeedback([0, 0, 3, 3, 4, 0, 0, 0, 0, 0]));
        assert_eq!(strengths(&scale_encoded(pull, Intensity::Hard)), [0, 0, 6, 6, 7, 0, 0, 0, 0, 0]);
        assert_eq!(scale_encoded([0; 11], Intensity::Hard), [0; 11]);
    }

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
        // The title's own effects for any gun.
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
            Trigger::Weapon { start: 2, end: 6, strength: 7 }
        );
        // The pull option: off frees R2, light is one pull for all.
        let off = Options { weapons: 0, ..o };
        assert_eq!(enhance_on(pull, false, PISTOL, off), Trigger::Off);
        let light = Options { weapons: 1, ..o };
        assert_eq!(enhance_on(pull, false, PISTOL, light), LIGHT_PULL);
        assert_eq!(enhance_on(pull, false, LAUNCHER, light), LIGHT_PULL);
        // Unchanged: the title's own pull; without the vibration, nothing while the gun fires.
        let game = Options { weapons: 3, ..o };
        assert_eq!(enhance_on(pull, false, SHOTGUN, game), pull);
        assert_eq!(enhance_on(Trigger::Off, false, SHOTGUN, game), Trigger::Off);
        assert_eq!(enhance_on(burst, false, RIFLE, Options { bursts: 0, ..game }), Trigger::Off);
        // The vibration at the frequency of each group; shotguns keep the title's.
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
        // A released trigger stays released.
        assert_eq!(enhance_on(Trigger::Off, false, RIFLE, o), Trigger::Off);
        // A grenade clicks only at the very end of R2; other thrown weapons
        // (a sticky bomb, a molotov) and other groups have nothing.
        let click = Some(Trigger::Weapon { start: 7, end: 8, strength: 3 });
        assert_eq!(idle_r2(THROWN, 0xc24e_18bf), click);
        assert_eq!(idle_r2(THROWN, 0x82ac_e2d4), click);
        assert_eq!(idle_r2(THROWN, STICKY), None); // has an effect of its own
        assert_eq!(idle_r2(THROWN, 0x517a_b3f0), None); // Molotov
        assert_eq!(idle_r2(PISTOL, 0xc24e_18bf), None);
        assert_eq!(idle_r2(MELEE, 0), None);
        // Every pull is within the limits of the controller.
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
        // The title's own brake (L2) and notch (R2) in a car.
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
        // From half: the first half is free, also with the notch of the limiter.
        let half = Options { throttle: 2, ..o };
        let notch_of = |o, level| notched(encode(throttle(o).unwrap()), level, 7);
        assert_eq!(throttle(half), Some(Trigger::Feedback { position: 5, strength: 1 }));
        assert_eq!(notch_of(half, 2), encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 3, 1, 1])));
        for (level, high) in [(1, 2), (2, 3), (3, 5), (4, 7)] {
            assert_eq!(notch_of(o, level), encode(Trigger::MultiFeedback([1, 1, 1, 1, 1, 1, 1, high, 1, 1])));
        }
        // Also where the resistance of the pedal begins right after it.
        assert_eq!([4, 5].map(|zone| notched(encode(throttle(half).unwrap()), 1, zone)), [[0, 0, 0, 0, 2, 1, 1, 1, 1, 1], [0, 0, 0, 0, 0, 2, 1, 1, 1, 1]].map(|z| encode(Trigger::MultiFeedback(z))));
        // On a free pedal, the lightest one is that of the title, byte for byte.
        assert_eq!((notched(encode(Trigger::Off), 1, NOTCH_AT), encode(notch)[..3].to_vec()), (encode(notch), vec![0x21, 0x80, 0]));
        // In half steps the same height, as far as they go; none on a vibration, and none at level 0.
        assert_eq!(notched(encode(FEATHERED), 2, 7), encode(Trigger::Halves([0, 0, 0, 0, 0, 1, 1, 5, 1, 1])));
        assert_eq!(notched(encode(FEATHERED), 3, 9), encode(Trigger::Halves([0, 0, 0, 0, 0, 1, 1, 1, 1, 8])));
        assert_eq!(notched(encode(FEATHERED), 4, 7), encode(Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 7, 1, 1])));
        assert_eq!((notched(encode(COUGH), 2, 7), notch_of(half, 0)), (encode(COUGH), encode(throttle(half).unwrap())));
        assert_eq!(Style::parse(Some("off")), Style::Off);
        let pedal = encode(THROTTLE);
        assert_eq!(pedal[0], 0x21);
        assert_eq!(u16::from_le_bytes([pedal[1], pedal[2]]), 0b11_1111_1111);
        // The brake: firmer when the title requests that, and as configured.
        let end_of = |t| match t {
            Trigger::Slope { end_strength, .. } => end_strength,
            other => panic!("{other:?}"),
        };
        assert!(end_of(enhance_on(brake_hard, true, 0, o)) > end_of(enhance_on(brake_light, true, 0, o)));
        let light = end_of(enhance_on(brake_light, true, 0, Options { brake: 1, ..o }));
        let firm = end_of(enhance_on(brake_light, true, 0, Options { brake: 3, ..o }));
        assert!(light < end_of(enhance_on(brake_light, true, 0, o)) && firm == 8);
        assert_eq!(enhance_on(brake_light, true, 0, Options { brake: 0, ..o }), Trigger::Off);
        // The pedals of a car take precedence over a weapon in hand.
        assert!(matches!(enhance_on(brake_light, true, group::RIFLE, o), Trigger::Slope { .. }));
        // The brake starts after some free travel.
        let b = encode(brake(brake_hard, 2, 0));
        assert_eq!(u16::from_le_bytes([b[1], b[2]]) & 0b11, 0);
    }

    /// The three rarely documented modes, with the examples from dualsensectl's documentation: a bow with a strong and
    /// with a weak snap back, a heartbeat and a gallop, a machine gun, bursts, and a slowly alternating vibration.
    #[test]
    fn the_rare_modes_are_as_documented() {
        let bytes = |head: [u8; 6]| -> [u8; 11] { std::array::from_fn(|i| head.get(i).copied().unwrap_or(0)) };
        let bow = |start, end, strength, snap| encode(Trigger::Bow { start, end, strength, snap });
        assert_eq!([bow(1, 8, 8, 8), bow(1, 8, 8, 1)], [bytes([0x22, 0x02, 0x01, 0x3F, 0, 0]), bytes([0x22, 0x02, 0x01, 0x07, 0, 0])]);
        let gallop = |start, end, first, second, frequency| encode(Trigger::Galloping { start, end, first, second, frequency });
        assert_eq!([gallop(0, 9, 1, 3, 1), gallop(0, 9, 2, 3, 2)], [bytes([0x23, 0x01, 0x02, 0x0B, 1, 0]), bytes([0x23, 0x01, 0x02, 0x13, 2, 0])]);
        let machine = |start, end, one, other, frequency, period| encode(Trigger::Machine { start, end, one, other, frequency, period });
        assert_eq!([machine(1, 9, 7, 7, 9, 1), machine(1, 9, 7, 0, 18, 12), machine(1, 9, 7, 0, 100, 100)], [bytes([0x27, 0x02, 0x02, 0x3F, 9, 1]), bytes([0x27, 0x02, 0x02, 0x07, 18, 12]), bytes([0x27, 0x02, 0x02, 0x07, 100, 100])]);
        // For any input the encoding stays within the documentation: two zones, the first one before the last one, and
        // the first pulse before the second one. Without a strength or a frequency there is no effect.
        for a in 0..=12u8 {
            for b in 0..=12u8 {
                for (made, mode, last) in [(bow(a, b, 9, 9), 0x22, 8), (gallop(a, b, a, b, 200), 0x23, 9), (machine(a, b, a, 9, 20, 0), 0x27, 9)] {
                    let mask = u16::from_le_bytes([made[1], made[2]]);
                    assert!(made[0] == mode && mask.count_ones() == 2 && mask < 2 << last && made[3] < 64 && made[6..] == [0; 5], "{a} {b}: {made:?}");
                    assert!(mode != 0x23 || made[3] & 7 > made[3] >> 3, "{a} {b}: {made:?}");
                }
            }
        }
        let off = encode(Trigger::Off);
        assert_eq!([bow(1, 8, 0, 8), bow(1, 8, 8, 0), gallop(0, 9, 1, 3, 0), machine(1, 9, 7, 7, 0, 1), machine(1, 9, 0, 0, 9, 1)], [off; 5]);
        // The strength is as requested; the bow is a resistance, the others are vibrations.
        assert_eq!([bow(1, 8, 6, 3), gallop(0, 9, 1, 3, 1), machine(1, 9, 5, 2, 9, 1)].map(|b| (strengths(&b)[0], shakes(&b))), [(6, false), (8, true), (5, true)]);
        assert_eq!(scale_encoded(bow(1, 8, 6, 3), Intensity::Medium), bow(1, 8, 4, 2));
        assert_eq!([1, 2, 3].map(|level| encode(buzz(Trigger::Machine { start: 1, end: 9, one: 5, other: 0, frequency: 9, period: 1 }, level))), [3, 5, 7].map(|a| machine(1, 9, a, 0, 9, 1)));
        // With half steps on the other trigger their strength is doubled; if that is not possible, the half steps are
        // given up.
        let feather = Some(encode(FEATHERED));
        let (is, cut) = settle([Some(bow(1, 8, 3, 4)), feather], true);
        assert_eq!((is[0], cut), (Some(bow(1, 8, 6, 8)), HALF));
        let (is, cut) = settle([Some(gallop(0, 9, 1, 3, 1)), feather], true);
        assert_eq!((is, cut), ([Some(gallop(0, 9, 1, 3, 1)), Some(encode(FROM_HALF))], 0));
    }

    #[test]
    fn trigger_encodings() {
        assert_eq!(encode(Trigger::Off), [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Weapon from zone 2 to 6 at full strength.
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

    /// The pull of each group ("by weapon"). Those of the revolvers and of the launchers end in zone 6: with zone 8
    /// they would break long after the shot. Where the guns fire sooner, as at 40% of the travel, no pull ends behind
    /// the shot.
    #[test]
    fn no_wall_ends_behind_the_shot() {
        use super::group::*;
        let all = [
            (PISTOL, 3, 5, 5),
            (REVOLVER, 2, 6, 7),
            (SMG, 3, 5, 3),
            (RIFLE, 3, 7, 5),
            (REPEATER, 3, 5, 4),
            (MG, 3, 6, 7),
            (HEAVY, 3, 6, 7),
            (SHOTGUN, 3, 6, 6),
            (SNIPER, 4, 5, 3),
            (LAUNCHER, 2, 6, 8),
        ];
        let title = Trigger::Weapon { start: 2, end: 6, strength: 3 };
        let darner = Shot { ends: [3, 3], behind: 0b1_1110_0000, push: 5 };
        // A pull that ends in zone 7 breaks after the shot (`behind`).
        let proven = Shot { behind: 1 << 7, ..Shot::USUAL };
        let o = Options::default();
        for (group, start, end, strength) in all {
            let own = enhance_on(title, false, group, o);
            assert_eq!(own, Trigger::Weapon { start, end, strength }, "{group:#x}");
            assert_eq!((fits(own, Shot::USUAL), wall_of(o, group, Shot::USUAL)), (own, Some((crate::shot::PULL, end))));
            assert_eq!((fits(own, darner), wall_of(o, group, darner)), (Trigger::Weapon { start: 2, end: 3, strength }, Some((crate::shot::PULL, 3))));
            assert_eq!(fits(own, proven), Trigger::Weapon { start, end: end.min(6), strength });
        }
        assert_eq!(fits(LIGHT_PULL, darner), Trigger::Weapon { start: 2, end: 3, strength: 2 });
        let bolt = |weapons, shot| speargun(Options { weapons, ..o }, shot);
        assert_eq!([bolt(2, Shot::USUAL), bolt(2, darner)], [SPEARGUN, Trigger::Weapon { start: 2, end: 3, strength: 6 }]);
        assert_eq!([bolt(AT_THE_SHOT, Shot::USUAL), bolt(AT_THE_SHOT, darner)], [(4, 6), (2, 3)].map(|(start, end)| Trigger::Weapon { start, end, strength: 6 }));
        assert_eq!([0, 3].map(|weapons| wall_of(Options { weapons, ..o }, PISTOL, darner)), [None; 2], "none, or the title's own");
    }

    /// At the shot: the pulls of the groups differ at every strength, unless the shot comes too early for so many
    /// variants. They break there, except for that of the revolvers, which is fixed; none of them breaks at a second
    /// point.
    #[test]
    fn at_the_shot_every_group_gives_way_in_the_same_place() {
        use super::group::*;
        let groups = [PISTOL, REVOLVER, SMG, RIFLE, REPEATER, MG, SHOTGUN, SNIPER, LAUNCHER];
        let at = |end: u8| Shot { ends: [end; 2], ..Shot::USUAL };
        for end in 3..=8u8 {
            for strength in [Intensity::Strong, Intensity::Medium, Intensity::Weak] {
                let all = groups.map(|g| scale_encoded(encode(at_the_shot(g, at(end)).unwrap()), strength));
                for (i, b) in all.iter().enumerate() {
                    // Below zone 6 there is no room for so many variants.
                    assert!(end <= 5 || !all[..i].contains(b), "{strength:?}, zone {end}: {:#x} is as another one: {all:?}", groups[i]);
                    if b[0] == 0x25 {
                        let zones = u16::from_le_bytes([b[1], b[2]]);
                        let of = wall_of(Options { weapons: AT_THE_SHOT, ..Options::default() }, groups[i], at(end));
                        assert_eq!((zones.count_ones(), 15 - zones.leading_zeros(), zones.trailing_zeros() >= 2, of), (2, u32::from(end), true, Some((crate::shot::PULL, end))), "{b:?}");
                    } else {
                        let zones = strengths(b);
                        let end = if groups[i] == REVOLVER { 7 } else { usize::from(end) };
                        assert!((1..end).all(|z| zones[z] >= zones[z - 1]) && zones[end..].iter().all(|&s| s == 0) && zones[end - 1] >= 2, "{:#x}: {zones:?}", groups[i]);
                    }
                }
            }
        }
        // The heavy group is treated as machine guns; what is not a gun has no pull.
        assert_eq!((at_the_shot(HEAVY, at(7)), at_the_shot(MELEE, at(7)), at_the_shot(THROWN, at(7))), (at_the_shot(MG, at(7)), None, None));
        // The exact strengths of the zones.
        assert_eq!(at_the_shot(RIFLE, at(7)), Some(Trigger::MultiFeedback([0, 0, 1, 1, 1, 5, 5, 0, 0, 0])));
        assert_eq!(at_the_shot(SNIPER, at(7)), Some(Trigger::MultiFeedback([0, 0, 1, 1, 1, 1, 7, 0, 0, 0])));
        assert_eq!(at_the_shot(REVOLVER, at(7)), Some(Trigger::MultiFeedback([0, 1, 2, 3, 4, 5, 6, 0, 0, 0])));
        assert_eq!(at_the_shot(LAUNCHER, at(7)), Some(Trigger::MultiFeedback([0, 3, 4, 5, 6, 7, 8, 0, 0, 0])));
        // The push lies entirely behind that position, so the title never registers a release of R2.
        for g in groups {
            for from in 4..=8 {
                let (push, ms) = kick(g, Shot { push: from, ..Shot::USUAL });
                assert!(strengths(&encode(push)).iter().enumerate().all(|(z, &s)| (s > 0) == (z >= usize::from(from))) && (30..=60).contains(&ms), "{push:?}");
            }
        }
    }

    /// Half steps: the motors run at half power, and the strengths on the other trigger are doubled, so that its effect
    /// stays the same.
    #[test]
    fn half_a_step_leaves_the_other_trigger_as_it_is() {
        let felt = |b: Option<[u8; 11]>, cut: u8| strengths(&b.unwrap()).map(|s| f32::from(s) * f32::from(8 - cut) / 8.0);
        let soft = Some(encode(Trigger::Halves([0, 0, 1, 1, 2, 2, 3, 3, 4, 8])));
        assert_eq!(settle([soft, soft], true).1, HALF);
        let others = [
            Trigger::Off,
            Trigger::Feedback { position: 2, strength: 4 },
            Trigger::Weapon { start: 2, end: 8, strength: 3 },
            Trigger::MultiVibration { frequency: 13, amplitudes: [0, 0, 2, 2, 2, 2, 4, 4, 4, 1] },
            Trigger::Halves([0, 0, 0, 0, 0, 1, 1, 1, 1, 1]),
        ];
        for other in others {
            let one = Some(encode(other));
            for want in [[soft, one], [one, soft]] {
                let (is, cut) = settle(want, true);
                let at = usize::from(want[0] == soft);
                assert_eq!(cut, HALF, "{other:?}");
                assert_eq!(felt(is[1 - at], cut), [0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.5, 1.5, 2.0, 4.0]);
                if one.unwrap()[0] != HALVED {
                    assert_eq!(felt(is[at], cut), felt(one, 0), "{other:?}");
                    assert_eq!(is[at].unwrap()[0], one.unwrap()[0]);
                }
                // The controller only receives modes that it knows, and nothing but the strengths has changed.
                assert!(is.iter().flatten().all(|b| [0x05, 0x21, 0x25, 0x26].contains(&b[0])) && is[at].unwrap()[1..3] == one.unwrap()[1..3] && is[at].unwrap()[9] == one.unwrap()[9]);
            }
        }
        // The other effect is too strong to be doubled, or the layer's own, or the report has no field for the motor
        // power: full power, and the half steps are rounded up to whole ones.
        for (want, can) in [([soft, Some(encode(Trigger::Feedback { position: 0, strength: 5 }))], true), ([soft, None], true), ([soft, soft], false)] {
            let (is, cut) = settle(want, can);
            assert_eq!((cut, felt(is[0], 0)), (0, [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 4.0]));
            assert!(want[1] == soft || is[1] == want[1]);
        }
        // Without half steps nothing changes.
        for want in [[None; 2], [None, Some(encode(others[1]))], [Some(encode(others[2])), Some(encode(others[3]))]] {
            assert_eq!([true, false].map(|can| settle(want, can)), [(want, 0); 2]);
        }
        assert_eq!(encode(Trigger::Halves([0; 10])), encode(Trigger::Off));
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
