//! Door of the vehicle that the player has just left, for the effect of its closing (haptics/clicks.rs). The effect
//! applies only while the player is next to that door: after a jump out of a rolling vehicle, the door closes many
//! metres away.
//!
//! The door is assumed at the position of the player at the moment of getting out, relative to the vehicle. This works
//! for any type of vehicle and while the vehicle moves on. The title reports which of its doors are open, so that the
//! sound of a door of another vehicle has no effect.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::vh::Api;

/// Natives:
/// - GET_ENTITY_COORDS (entity, 1) -> position.
/// - GET_OFFSET_FROM_ENTITY_GIVEN_WORLD_COORDS (entity, position) -> offset to the right, forward and up (m).
/// - GET_VEHICLE_DOOR_ANGLE_RATIO (vehicle, door) -> 0 closed, 1 fully open.
/// - DOES_ENTITY_EXIST (entity) -> bool.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const SEEN_FROM: u64 = 0xD365_1963_B683_94E5;
const OPEN: u64 = 0x098A_5D55_219F_EBD4;
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;

/// Distances from the door up to which the effect has full strength, and from which on there is none (m). Then the
/// distance between the player and the door at the moment of getting out (m).
const NEAR: [f32; 2] = [1.5, 3.0];
const BESIDE: f32 = 0.5;
/// Times (ms): how long the vehicle is tracked after the player has got out; how long a door still counts after it was
/// last open, as its sound begins slightly later; and the time after getting out within which an open door is the one
/// that the player has used.
const LASTS: u64 = 6000;
const SHUTS: u64 = 500;
const PLAYERS_DOOR: u64 = 200;
/// Number of doors that are checked, without the bonnet and the boot; and the opening ratio above which a door counts
/// as open.
const DOORS: usize = 4;
const AJAR: f32 = 0.02;
/// Maximum number of log lines.
const LINES: u32 = 60;

type Place = [f32; 3];

fn apart(a: Place, b: Place) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()
}

/// Strength of the effect at this distance from the door (m).
fn felt_from(far: f32) -> f32 {
    ((NEAR[1] - far) / (NEAR[1] - NEAR[0])).clamp(0.0, 1.0)
}

/// A door of the vehicle: when it was last open since the player got out (ms; 0: not yet), whether the player got out
/// through it, and whether its closing has been logged.
#[derive(Clone, Copy)]
struct Door {
    open: u64,
    players: bool,
    told: bool,
}

struct Left {
    car: [u64; 2],
    /// Time at which the player got out (ms; 0: still inside), and position of the door used, relative to the vehicle.
    out: u64,
    place: Option<Place>,
    doors: [Door; DOORS],
    /// Whether the title has ever reported an open door. If not, only the distance to the door used counts.
    tells: bool,
    lines: u32,
}

impl Left {
    const NEW: Self = Self { car: [0; 2], out: 0, place: None, doors: [Door { open: 0, players: false, told: false }; DOORS], tells: false, lines: 0 };

    /// One frame. `vehicle`: the vehicle that the player is in (zeros: none). Returns the strength of the effect for a
    /// door that closes now (0 to 1), and a line for the log.
    fn step(&mut self, api: &Api, vehicle: [u64; 2], ms: u64) -> (f32, Option<String>) {
        if vehicle != [0; 2] {
            (self.car, self.out) = (vehicle, 0);
            return (0.0, None);
        }
        if self.car == [0; 2] {
            return (0.0, None);
        }
        if self.out == 0 {
            (self.out, self.place, self.doors) = (ms.max(1), None, Self::NEW.doors);
        }
        let ([a, b], since) = (self.car, ms.saturating_sub(self.out));
        if since > LASTS || api.has(EXISTS) && api.ask(EXISTS, &[a, b])[0] & 0xFF == 0 {
            self.car = [0; 2];
            return (0.0, None);
        }
        // Without these natives the player is assumed to be next to the door.
        if ![PLAYER_PED_ID, COORDS, SEEN_FROM].iter().all(|&id| api.has(id)) {
            return (1.0, None);
        }
        let player = api.ask(PLAYER_PED_ID, &[]);
        let at = api.ask(COORDS, &[player[0], player[1], 1]);
        let [xy, z] = api.ask(SEEN_FROM, &[a, b, at[0], at[1]]);
        let position = [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits);
        if player == [0; 2] || !position.iter().all(|x| x.is_finite()) {
            return (0.0, None);
        }
        let place = *self.place.get_or_insert([position[0] - BESIDE.min(position[0].abs()).copysign(position[0]), position[1], position[2]]);
        // The positions of the other doors are not known: they are assumed on the opposite side of the vehicle.
        let [players, other] = [apart(position, place), apart(position, [-place[0], place[1], place[2]])];
        let (mut felt, mut says) = (0.0f32, None);
        if api.has(OPEN) {
            for (i, door) in (0u64..).zip(&mut self.doors) {
                let wide = f32::from_bits(api.ask(OPEN, &[a, b, i])[0] as u32);
                if wide > AJAR {
                    (self.tells, door.open, door.told) = (true, ms.max(1), false);
                    door.players |= since <= PLAYERS_DOOR;
                }
                if door.open == 0 || ms.saturating_sub(door.open) > SHUTS {
                    continue;
                }
                let far = if door.players { players } else { other };
                felt = felt.max(felt_from(far));
                if !(wide > AJAR || door.told) {
                    door.told = true;
                    let whose = if door.players { "the player's" } else { "another" };
                    says = Some(format!("doors: no {i}, {whose}, is shut {:.1} s after the player got out, {far:.1} m away: {:.2} of it", since as f32 / 1000.0, felt_from(far)));
                }
            }
        }
        (if self.tells { felt } else { felt_from(players) }, says.filter(|_| self.lines < LINES))
    }
}

/// Current strength of the effect (`f32` bits), see [`felt`].
static FELT: AtomicU32 = AtomicU32::new(0);

/// Called by ride.rs in each frame, with the vehicle that the player is in (zeros: none).
pub(crate) fn poll(api: &Api, vehicle: [u64; 2]) {
    static LEFT: Mutex<Left> = Mutex::new(Left::NEW);
    let mut left = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: no preconditions.
    let (felt, says) = left.step(api, vehicle, unsafe { GetTickCount64() });
    FELT.store(felt.to_bits(), Relaxed);
    if let Some(says) = says {
        left.lines += 1;
        tracing::info!("{says}");
    }
}

/// Strength of the effect for a vehicle door that closes now (0 to 1): 1 next to the door used, 0 from 3 m on, or if
/// none of the doors of that vehicle is closing.
pub(crate) fn felt() -> f32 {
    f32::from_bits(FELT.load(Relaxed))
}

/// Sets this strength in the tests of other modules.
#[cfg(test)]
pub(crate) fn as_if(felt: f32) {
    FELT.store(felt.to_bits(), Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vh::fake::game;

    const PLAYER: [u64; 2] = [7, 1];
    const CAR: [u64; 2] = [9, 1];

    fn cells([x, y, z]: Place) -> [u64; 2] {
        [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())]
    }

    /// The player leaves a vehicle, followed by 3 s at 30 FPS. `goes`: positions of the vehicle, which faces north, and
    /// of the player at a time after getting out (s); `open`: opening ratios of its doors, None: not reported. Returns
    /// the strength in each frame after getting out, and all log lines.
    fn after(goes: impl Fn(f32) -> [Place; 2], open: impl Fn(f32) -> Option<[f32; DOORS]>) -> (Vec<f32>, Vec<String>) {
        let mut left = Left::NEW;
        let (mut felt, mut said) = (vec![], vec![]);
        for n in 0..100u64 {
            let t = (n as f32 - 10.0) / 30.0;
            let ([car, player], open) = (goes(t.max(0.0)), open(t.max(0.0)));
            let api = game(Box::new(move |id, asked| match (id, asked) {
                (PLAYER_PED_ID, []) => Some(PLAYER),
                (EXISTS, [9, 1]) => Some([1, 0]),
                (COORDS, [7, 1, 1]) => Some(cells(player)),
                (SEEN_FROM, [9, 1, xy, z]) => {
                    let at = [*xy as u32, (*xy >> 32) as u32, *z as u32].map(f32::from_bits);
                    Some(cells(std::array::from_fn(|i| at[i] - car[i])))
                }
                (OPEN, [9, 1, which]) => Some([u64::from(open.map_or(0.0, |o| o[*which as usize]).to_bits()), 0]),
                _ => panic!("{id:x} {asked:?}"),
            }));
            let (is, says) = left.step(&api, if n < 10 { CAR } else { [0; 2] }, 50_000 + n * 1000 / 30);
            if n >= 10 {
                felt.push(is);
            }
            said.extend(says);
        }
        (felt, said)
    }

    /// Open while the player gets out, closed after `at` seconds.
    fn shuts(at: f32) -> impl Fn(f32) -> Option<[f32; DOORS]> {
        move |t| Some([if t < at { (at - t).min(0.7) } else { 0.0 }, 0.0, 0.0, 0.0])
    }
    const BESIDE_IT: Place = [-1.4, 0.3, 0.0];

    /// The vehicle rolls on at 10 m/s, and its door closes after 1 s: no effect, whether or not the title reports its
    /// doors.
    #[test]
    fn leaving_a_rolling_vehicle() {
        let rolls = |t: f32| [[0.0, 10.0 * t, 0.0], BESIDE_IT];
        for tells in [true, false] {
            let (felt, said) = after(rolls, |t| if tells { shuts(1.0)(t) } else { None });
            assert_eq!(felt[0], 1.0);
            assert!(felt[10..].iter().all(|f| *f == 0.0), "{tells}: {felt:?}");
            assert_eq!(said, if tells { vec!["doors: no 0, the player's, is shut 1.0 s after the player got out, 10.0 m away: 0.00 of it"] } else { vec![] });
        }
        // At walking pace the door is still within reach after half a second.
        assert!(after(|t| [[0.0, 1.5 * t, 0.0], BESIDE_IT], shuts(0.5)).0[15] == 1.0);
    }

    /// Full strength next to the door; less if the player has walked away before it closes.
    #[test]
    fn the_nearer_the_more() {
        let (felt, said) = after(|_| [[100.0, 50.0, 3.0], [98.6, 50.3, 3.0]], shuts(1.05));
        assert!(felt[..40].iter().all(|f| *f == 1.0) && said.len() == 1 && said[0].ends_with("0.5 m away: 1.00 of it"), "{said:?}");
        assert!(felt[55..].iter().all(|f| *f == 0.0), "it is shut: what falls shut now is another car's: {felt:?}");
        let away = after(|t| [[0.0; 3], [-1.4 - 1.5 * t, 0.3, 0.0]], shuts(3.0)).0;
        let at = |m: f32| away[(20.0 * m) as usize - 10];
        assert!(at(1.4) == 1.0 && (at(2.25) - 0.5).abs() < 0.04 && at(3.1) == 0.0, "{away:?}");
    }

    /// A door on the other side of the vehicle is further away. A motorcycle has no doors.
    #[test]
    fn whose_door_it_is() {
        let is = |t: f32, from: f32, to: f32| if (from..to).contains(&t) { 0.6 } else { 0.0 };
        let (felt, said) = after(|_| [[0.0; 3], BESIDE_IT], |t| Some([is(t, 0.0, 0.1), is(t, 0.4, 1.0), 0.0, 0.0]));
        assert!(felt[..10].iter().all(|f| *f == 1.0) && (0.3..0.6).contains(&felt[20]) && felt[50..].iter().all(|f| *f == 0.0), "{felt:?}");
        assert!(said.len() == 2 && said[0].starts_with("doors: no 0, the player's, is shut 0.1 s") && said[1].starts_with("doors: no 1, another, is shut 1.0 s"), "{said:?}");
        // Once an open door has been reported, the doors of other vehicles have no effect.
        let mut left = Left { tells: true, car: CAR, ..Left::NEW };
        let api = game(Box::new(|id, asked| match (id, asked) {
            (PLAYER_PED_ID, []) => Some(PLAYER),
            (EXISTS, _) => Some([1, 0]),
            (SEEN_FROM, _) => Some(cells(BESIDE_IT)),
            _ => None,
        }));
        assert!((0..60u64).all(|n| left.step(&api, [0; 2], 1000 + 33 * n).0 == 0.0));
        // After 6 s the vehicle is no longer tracked.
        left.step(&api, [0; 2], 1000 + LASTS + 1);
        assert_eq!(left.car, [0; 2]);
    }
}
