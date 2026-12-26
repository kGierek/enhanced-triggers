//! Cover above the player's head: a canopy, a bridge, a tunnel. The interior check detects none of these, so
//! the title's own ray is cast upwards from just above the head, once per frame, from five positions in turn.

use crate::vh::Api;

/// START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE (from, to: vectors, what stops it, entity it goes through, options)
/// -> its number; GET_SHAPE_TEST_RESULT (its number, hit, end, normal, entity, bool) -> 2: here it is.
const RAY: u64 = 0x5CE1_AA79_C886_F927;
const RESULT: u64 = 0xAEF7_04E2_1217_5383;
/// What stops it: what is built (1), vehicles (2), things (16), glass (64). Not people (4, 8), nor leaves (256): under a
/// palm it rains.
const BUILT: u32 = 1 | 2 | 16 | 64;
const ALL: u32 = u32::MAX;
/// How high the ray reaches, and how far above the player's centre it starts (m).
const HIGH: f32 = 40.0;
const HEAD: f32 = 1.1;
/// Directly above the player, and offset from there to four sides.
const PLACES: [[f32; 2]; 5] = [[0.0, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
/// Seconds from the open to all under a roof.
const FADES: f32 = 0.3;

/// The title writes here with moves that need this.
#[repr(C, align(16))]
#[derive(Default)]
struct Cell([u64; 2]);

/// Whether the title can be asked.
pub(crate) fn there(api: &Api) -> bool {
    api.has(RAY) && api.has(RESULT)
}

/// Where a ray straight up or down from here to this height first meets something (z); in it None: nothing there. None: no
/// answer this time. The title has a few rays for all scripts together, and one whose result was read is given back.
pub(crate) fn ray(api: &Api, [x, y, z]: [f32; 3], to: f32, through: [u64; 2], stops: u32) -> Option<Option<f32>> {
    let flat = u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32;
    let [from, to] = [z, to].map(|z| u64::from(z.to_bits()));
    let ray = api.ask(RAY, &[flat, from, flat, to, stops.into(), through[0], through[1], 0])[0] & 0xFFFF_FFFF;
    let mut out: [Cell; 4] = Default::default();
    let [hit, end, normal, entity] = out.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    if ray == 0 || api.ask(RESULT, &[ray, hit, end, normal, entity, 1])[0] as u32 != 2 {
        return None;
    }
    // SAFETY: ours; the title wrote there, which the compiler does not know.
    let [hit, end] = [0, 1].map(|i| unsafe { std::ptr::read_volatile(&out[i].0) });
    Some((hit[0] as u32 != 0).then(|| f32::from_bits(end[1] as u32)))
}

/// GET_SHAPE_TEST_RESULT_INCLUDING_MATERIAL (its number, hit, end, normal, material, entity).
const RESULT_AND_WHAT: u64 = 0xCB8B_C037_6085_ADD5;

/// The ground under this place, down to `to`: its number (the title leaves it behind the normal) and its name's.
pub(crate) fn ground(api: &Api, [x, y, z]: [f32; 3], to: f32, through: [u64; 2]) -> Option<(u32, u32)> {
    if !api.has(RAY) || !api.has(RESULT_AND_WHAT) {
        return None;
    }
    let flat = u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32;
    let [from, to] = [z, to].map(|z| u64::from(z.to_bits()));
    let ray = api.ask(RAY, &[flat, from, flat, to, BUILT.into(), through[0], through[1], 0])[0] & 0xFFFF_FFFF;
    let mut out: [Cell; 5] = Default::default();
    let [hit, end, normal, what, entity] = out.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    if ray == 0 || api.ask(RESULT_AND_WHAT, &[ray, hit, end, normal, what, entity])[0] as u32 != 2 {
        return None;
    }
    // SAFETY: as above.
    let [hit, normal, what] = [0, 2, 3].map(|i| unsafe { std::ptr::read_volatile(&out[i].0) });
    (hit[0] as u32 != 0).then_some(((normal[1] >> 32) as u32, what[0] as u32))
}

/// How far over this place the first thing is (m); 0: open sky; None: no answer this time.
fn over(api: &Api, at: [f32; 3], through: [u64; 2], stops: u32) -> Option<f32> {
    Some(ray(api, at, at[2] + HIGH, through, stops)?.map_or(0.0, |z| (z - at[2]).clamp(0.01, HIGH)))
}

pub(crate) struct Cover {
    /// Over each of the places, as `over` has it.
    above: [f32; 5],
    next: usize,
    /// How much of the sky is hidden, 0 to 1.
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

    /// For the log: what is above the five positions, and above the player if foliage and peds count too.
    pub(crate) fn tells(&self, api: &Api, at: [f32; 3], through: [u64; 2]) -> String {
        let all = over(api, [at[0], at[1], at[2] + HEAD], through, ALL).map_or("?".into(), |a| format!("{a:.1}"));
        format!("over him {} m, with leaves {all}", self.above.map(|a| format!("{a:.1}")).join(" "))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A made-up roof: from where to where (x), how high (z), and by what it is seen. And the rays not read yet.
    pub(crate) static ROOF: Mutex<(f32, f32, f32, u32)> = Mutex::new((0.0, 0.0, 0.0, 0));
    static OUT: Mutex<Vec<(u64, f32)>> = Mutex::new(Vec::new());

    /// What the title answers.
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
                // SAFETY: as the title does it.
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
    fn a_roof_hides_him_and_a_palm_does_not() {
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
        // At its edge: part of it.
        assert!((at(-5.1, canopy, 1.0) - 0.8).abs() < 0.01);
        // A palm tree, peds above the player; and a bridge too high to count as cover.
        assert_eq!(at(0.0, (-5.0, 5.0, 9.1, 256 | 4 | 8), 1.0), 1.0);
        assert_eq!(at(0.0, (-5.0, 5.0, 60.0, 1), 1.0), 1.0);
        assert_eq!(at(0.0, (-5.0, 5.0, 30.0, 1), 1.0), 0.0, "a high bridge");
        let told = cover.tells(&api, [0.0, 0.0, 5.0], [7, 1]);
        assert_eq!(told, "over him 23.9 23.9 23.9 23.9 23.9 m, with leaves 23.9");
        // The title gives no ray, or no answer: all stays as it was.
        let none = crate::vh::fake::game(Box::new(|id, _| (id == RAY).then_some([0, 0])));
        assert_eq!((cover.step(&none, [0.0, 0.0, 5.0], [7, 1], Some(0.5), 0.03), cover.next), (0.0, cover.next));
    }
}
