//! Cover above the player's head: a canopy, a bridge, a tunnel. The interior check detects none of these, so
//! the title's own ray is cast upwards from just above the head, once per frame, from five positions in turn.

use crate::vh::Api;

/// START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE (from, to: vectors; types that stop the ray; entity that it passes
/// through; options) -> handle; GET_SHAPE_TEST_RESULT (handle, hit, end, normal, entity, bool) -> 2: the result is
/// available.
const RAY: u64 = 0x5CE1_AA79_C886_F927;
const RESULT: u64 = 0xAEF7_04E2_1217_5383;
/// Types that count as cover: the map (1), vehicles (2), objects (16) and glass (64). Not included are peds (4, 8) and
/// foliage (256), as rain passes through a palm tree.
const BUILT: u32 = 1 | 2 | 16 | 64;
const VEHICLES: u32 = 2;
const PEOPLE: u32 = 4 | 8;
const THINGS: u32 = 16;
/// Objects that can be picked up.
const TAKEN: u32 = 32;
const ALL: u32 = u32::MAX;
const LEAVES: u32 = 256;
/// How high the ray reaches, and how far above the player's centre it starts (m).
const HIGH: f32 = 40.0;
const HEAD: f32 = 1.1;
/// Directly above the player, and offset from there to four sides.
const PLACES: [[f32; 2]; 5] = [[0.0, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
/// Time of the transition between no cover and complete cover (s).
const FADES: f32 = 0.3;
/// Maximum height (m) of a ceiling above the start of the rays, which is about 2.1 m above the floor. Canopies, and
/// bridges over a road, are higher.
const CEILING: f32 = 1.6;

/// Buffer for a vector. The title writes it with instructions that require this alignment.
#[repr(C, align(16))]
#[derive(Default)]
struct Cell([u64; 2]);

/// Whether the natives for the rays are available.
pub(crate) fn there(api: &Api) -> bool {
    api.has(RAY) && api.has(RESULT)
}

/// Height (z) at which a vertical ray from this position to the height `to` first hits something; inner None: nothing
/// was hit. None: no result this time.
pub(crate) fn ray(api: &Api, from: [f32; 3], to: f32, through: [u64; 2], stops: u32) -> Option<Option<f32>> {
    Some(meets(api, from, [from[0], from[1], to], through, stops)?.map(|(z, _)| z))
}

/// Whether there is foliage between two positions: a bush, or low branches of a tree. None: no result this time.
pub(crate) fn leaves(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2]) -> Option<bool> {
    Some(meets(api, from, to, through, LEAVES)?.is_some())
}

/// The vehicle below this position, at most `down` (m) away. None: there is none.
pub(crate) fn vehicle(api: &Api, at @ [x, y, z]: [f32; 3], down: f32, player: [u64; 2]) -> Option<[u64; 2]> {
    if !at.iter().all(|x| x.is_finite()) {
        return None;
    }
    let (_, vehicle) = meets(api, [x, y, z + 0.5], [x, y, z - down], player, VEHICLES)??;
    Some(vehicle).filter(|v| *v != [0; 2])
}

/// Casts a ray between any two positions: the height (z) of the first hit, and the entity that was hit. The title has
/// only a few rays for all scripts together; a ray is released when its result is read.
fn meets(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2], stops: u32) -> Option<Option<(f32, [u64; 2])>> {
    let cells = |[x, y, z]: [f32; 3]| [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())];
    let ([from, up], [to, there]) = (cells(from), cells(to));
    let ray = api.ask(RAY, &[from, up, to, there, stops.into(), through[0], through[1], 0])[0] & 0xFFFF_FFFF;
    let mut out: [Cell; 4] = Default::default();
    let [hit, end, normal, entity] = out.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    if ray == 0 || api.ask(RESULT, &[ray, hit, end, normal, entity, 1])[0] as u32 != 2 {
        return None;
    }
    // SAFETY: own memory. The reads are volatile because the compiler does not know that the title writes to it.
    let [hit, end, what] = [0, 1, 3].map(|i| unsafe { std::ptr::read_volatile(&out[i].0) });
    Some((hit[0] as u32 != 0).then(|| (f32::from_bits(end[1] as u32), what)))
}

/// GET_SHAPE_TEST_RESULT_INCLUDING_MATERIAL (handle, hit, end, normal, material, entity).
const RESULT_AND_WHAT: u64 = 0xCB8B_C037_6085_ADD5;

/// The ground below this position, down to the height `to`: its number, which the title writes behind the normal, and
/// the hash of its name.
pub(crate) fn ground(api: &Api, at: [f32; 3], to: f32, through: [u64; 2]) -> Option<(u32, u32)> {
    made_of(api, at, to, through, BUILT).map(|(_, number, name)| (number, name))
}

/// What is below this position, down to the height `to`: its height (z) and its ground number. `floor` finds the
/// ground, buildings and vehicles, `thing` finds loose objects of any size.
pub(crate) fn floor(api: &Api, at: [f32; 3], to: f32, through: [u64; 2]) -> Option<(f32, u32)> {
    made_of(api, at, to, through, BUILT & !THINGS).map(|(z, number, _)| (z, number))
}
pub(crate) fn thing(api: &Api, at: [f32; 3], to: f32, through: [u64; 2]) -> Option<(f32, u32)> {
    made_of(api, at, to, through, THINGS | TAKEN).map(|(z, number, _)| (z, number))
}

/// Ground number of the first obstacle between two positions. `between`: walls, posts, trunks and vehicles; `grows`:
/// foliage as well, but no vehicles.
pub(crate) fn between(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2]) -> Option<u32> {
    first_of(api, from, to, through, BUILT).map(|(_, number, _)| number)
}
pub(crate) fn grows(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2]) -> Option<u32> {
    first_of(api, from, to, through, BUILT & !VEHICLES | LEAVES).map(|(_, number, _)| number)
}

/// Ground number of what stopped the object `what` that the player threw: another object, otherwise a building, a
/// vehicle or a ped.
pub(crate) fn stopped(api: &Api, from: [f32; 3], to: [f32; 3], player: [u64; 2], what: [u64; 2]) -> Option<u32> {
    first_of(api, from, to, what, THINGS).or_else(|| first_of(api, from, to, player, BUILT & !THINGS | PEOPLE)).map(|(_, number, _)| number)
}

fn made_of(api: &Api, at @ [x, y, _]: [f32; 3], to: f32, through: [u64; 2], stops: u32) -> Option<(f32, u32, u32)> {
    first_of(api, at, [x, y, to], through, stops)
}

/// First hit of a ray: the position, the surface normal and the ground number.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Met {
    pub at: [f32; 3],
    pub faces: [f32; 3],
    pub ground: u32,
}

/// First hit between two positions on a building, an object or a vehicle.
pub(crate) fn met(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2]) -> Option<Met> {
    meets_what(api, from, to, through, BUILT).map(|(met, ..)| met)
}

/// The same, and the entity that was hit; [0; 2]: none, the map.
pub(crate) fn met_entity(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2]) -> Option<(Met, [u64; 2])> {
    meets_what(api, from, to, through, BUILT).map(|(met, _, entity)| (met, entity))
}

fn first_of(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2], stops: u32) -> Option<(f32, u32, u32)> {
    meets_what(api, from, to, through, stops).map(|(met, name, _)| (met.at[2], met.ground, name))
}

fn meets_what(api: &Api, from: [f32; 3], to: [f32; 3], through: [u64; 2], stops: u32) -> Option<(Met, u32, [u64; 2])> {
    if !api.has(RAY) || !api.has(RESULT_AND_WHAT) {
        return None;
    }
    let cells = |[x, y, z]: [f32; 3]| [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())];
    let ([from, up], [to, there]) = (cells(from), cells(to));
    let ray = api.ask(RAY, &[from, up, to, there, stops.into(), through[0], through[1], 0])[0] & 0xFFFF_FFFF;
    let mut out: [Cell; 5] = Default::default();
    let [hit, end, normal, what, entity] = out.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    if ray == 0 || api.ask(RESULT_AND_WHAT, &[ray, hit, end, normal, what, entity])[0] as u32 != 2 {
        return None;
    }
    // SAFETY: as above.
    let [hit, end, normal, what, entity] = [0, 1, 2, 3, 4].map(|i| unsafe { std::ptr::read_volatile(&out[i].0) });
    let place = |c: [u64; 2]| [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits);
    (hit[0] as u32 != 0).then(|| (Met { at: place(end), faces: place(normal), ground: (normal[1] >> 32) as u32 }, what[0] as u32, entity))
}

/// Distance from this position up to the first hit (m); 0: open sky. None: no result this time.
fn over(api: &Api, at: [f32; 3], through: [u64; 2], stops: u32) -> Option<f32> {
    Some(ray(api, at, at[2] + HIGH, through, stops)?.map_or(0.0, |z| (z - at[2]).clamp(0.01, HIGH)))
}

pub(crate) struct Cover {
    /// Distance to the cover above each of [`PLACES`], as returned by [`over`].
    above: [f32; 5],
    next: usize,
    /// Share of the sky that is covered, 0 to 1.
    hidden: f32,
}

impl Cover {
    pub(crate) const NEW: Self = Self { above: [0.0; 5], next: 0, hidden: 0.0 };

    /// One frame, from the script: how much precipitation reaches the player, 0 to 1. `at`: the player's centre;
    /// `through`: the player's vehicle or ped; `round`: radius around the player (m), None: no ray here this frame.
    pub(crate) fn step(&mut self, api: &Api, at: [f32; 3], through: [u64; 2], round: Option<f32>, dt: f32) -> f32 {
        let [x, y] = PLACES[self.next];
        if let Some(round) = round && at.iter().all(|x| x.is_finite()) && let Some(above) = over(api, [at[0] + x * round, at[1] + y * round, at[2] + HEAD], through, BUILT) {
            self.above[self.next] = above;
            self.next = (self.next + 1) % PLACES.len();
        }
        let seen = self.above.iter().filter(|a| **a > 0.0).count() as f32 / PLACES.len() as f32;
        let most = dt.clamp(0.0, 0.1) / FADES;
        self.hidden += (seen - self.hidden).clamp(-most, most);
        1.0 - self.hidden
    }

    /// Whether a ceiling is above all of the positions, as in a room.
    pub(crate) fn low(&self) -> bool {
        self.above.iter().all(|&above| above > 0.0 && above < CEILING)
    }

    /// For the log output: what is above the five positions, and above the player if foliage and peds are included.
    pub(crate) fn tells(&self, api: &Api, at: [f32; 3], through: [u64; 2]) -> String {
        let all = over(api, [at[0], at[1], at[2] + HEAD], through, ALL).map_or("?".into(), |a| format!("{a:.1}"));
        format!("over the player {} m, with leaves {all}", self.above.map(|a| format!("{a:.1}")).join(" "))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A simulated roof: its range in x, its height (z), and its type (0: no roof). And the rays whose result has not
    /// been read yet.
    pub(crate) static ROOF: Mutex<(f32, f32, f32, u32)> = Mutex::new((0.0, 0.0, 0.0, 0));
    static OUT: Mutex<Vec<(u64, f32)>> = Mutex::new(Vec::new());

    /// A simulated ray that only foliage stops. `leaves`: whether there is any in its path.
    pub(crate) fn hedge(id: u64, cells: &[u64], leaves: bool) -> Option<[u64; 2]> {
        match id {
            RAY => (cells.len() == 8 && cells[4] == 256 && cells[5..7] == [7, 1]).then_some([9, 0]),
            RESULT => {
                assert!(cells[0] == 9 && cells[1..5].iter().all(|c| c % 16 == 0) && cells.len() == 6);
                // SAFETY: writes the results as the title does.
                unsafe { *(cells[1] as *mut u64) = leaves.into() };
                Some([2, 0])
            }
            _ => None,
        }
    }

    /// Simulated natives of the title.
    pub(crate) fn title(id: u64, cells: &[u64]) -> Option<[u64; 2]> {
        let f = |c: u64| f32::from_bits(c as u32);
        match id {
            RAY => {
                assert_eq!((cells.len(), cells[0]), (8, cells[2]));
                let (x, y) = (f(cells[0]), f(cells[0] >> 32));
                let (z, hit) = if cells[4] & 1 == 0 {
                    // One ray for the top of the player's vehicle, which passes through the player.
                    assert_eq!(cells[5..7], [7, 1]);
                    crate::top::tests::ends(x, y, f(cells[1]), f(cells[3])).map_or((0.0, false), |z| (z, true))
                } else {
                    assert_eq!(f(cells[3]) - f(cells[1]), HIGH);
                    let (from, to, z, by) = *ROOF.lock().unwrap();
                    (z, by & cells[4] as u32 != 0 && (from..to).contains(&x) && (f(cells[1])..f(cells[3])).contains(&z))
                };
                let mut out = OUT.lock().unwrap();
                assert!(out.len() < 10, "never given back");
                let n = out.last().map_or(1, |o| o.0 + 1);
                out.push((n, if hit { z } else { f32::NAN }));
                Some([n, 0])
            }
            RESULT => {
                let mut out = OUT.lock().unwrap();
                let i = out.iter().position(|o| o.0 == cells[0])?;
                let (_, z) = out.remove(i);
                assert!(cells[1..5].iter().all(|c| c % 16 == 0) && cells.len() == 6);
                // SAFETY: writes the results as the title does.
                unsafe {
                    (cells[1] as *mut u32).write(u32::from(!z.is_nan()));
                    if !z.is_nan() {
                        (cells[2] as *mut [f32; 4]).write([1.0, 2.0, z, 0.0]);
                    }
                }
                Some([2, 0])
            }
            _ => None,
        }
    }

    #[test]
    fn a_roof_shelters_the_player_and_a_palm_does_not() {
        let api = crate::vh::fake::game(Box::new(title));
        crate::title::as_if(false, (0, 0), [None; 2]);
        let mut cover = Cover::NEW;
        let mut at = |x: f32, roof: (f32, f32, f32, u32), seconds: f32| {
            *ROOF.lock().unwrap() = roof;
            (0..(seconds * 30.0) as usize).map(|_| cover.step(&api, [x, 0.0, 5.0], [7, 1], Some(0.5), 1.0 / 30.0)).last().unwrap()
        };
        assert_eq!(at(0.0, (0.0, 0.0, 0.0, 0), 1.0), 1.0);
        // A canopy 3 m above the player's head, and moving out from under it.
        let canopy = (-5.0, 5.0, 9.1, 1);
        assert!(at(0.0, canopy, 0.25) > 0.1);
        assert_eq!(at(0.0, canopy, 0.25), 0.0, "half a second");
        assert_eq!(at(20.0, canopy, 0.5), 1.0);
        // At its edge, only a part of the sky is covered.
        assert!((at(-5.1, canopy, 1.0) - 0.8).abs() < 0.01);
        // A palm tree, peds above the player; and a bridge too high to count as cover.
        assert_eq!(at(0.0, (-5.0, 5.0, 9.1, 256 | 4 | 8), 1.0), 1.0);
        assert_eq!(at(0.0, (-5.0, 5.0, 60.0, 1), 1.0), 1.0);
        assert_eq!(at(0.0, (-5.0, 5.0, 30.0, 1), 1.0), 0.0, "a high bridge");
        let told = cover.tells(&api, [0.0, 0.0, 5.0], [7, 1]);
        assert_eq!(told, "over the player 23.9 23.9 23.9 23.9 23.9 m, with leaves 23.9");
        // Without a ray or a result, the state does not change.
        let none = crate::vh::fake::game(Box::new(|id, _| (id == RAY).then_some([0, 0])));
        assert_eq!((cover.step(&none, [0.0, 0.0, 5.0], [7, 1], Some(0.5), 0.03), cover.next), (0.0, cover.next));
    }

    /// Canopies, bridges and tunnels do not count as a ceiling, and neither does a ceiling that is above only some of
    /// the positions.
    #[test]
    fn a_ceiling_is_low_and_covers_all_rays() {
        let api = crate::vh::fake::game(Box::new(title));
        let mut cover = Cover::NEW;
        assert!(!cover.low(), "nothing is known yet");
        for (x, high, is) in [(0.0, 1.4, true), (0.0, 0.5, true), (-5.1, 1.4, false), (0.0, 2.4, false), (0.0, 30.0, false), (20.0, 1.4, false)] {
            *ROOF.lock().unwrap() = (-5.0, 5.0, 5.0 + HEAD + high, 1);
            (0..5).for_each(|_| _ = cover.step(&api, [x, 0.0, 5.0], [7, 1], Some(0.5), 0.03));
            assert_eq!(cover.low(), is, "{high} m above the player at {x}");
        }
    }
}
