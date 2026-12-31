//! Reflectors on the road under the wheels of the player's vehicle; the effect is in haptics/nearby.rs. A wheel crosses a
//! reflector in a few milliseconds, mostly between two frames. The title therefore keeps a list of the features of the
//! road around the vehicle (expansion joints, manhole covers, reflectors), which it finds by their type of ground, and
//! compares each wheel with it for its own sounds. This list is only read here, and the path of each wheel is
//! extrapolated, so that the click coincides with the crossing. If a reflector is not in the list, the ground under the
//! wheel indicates it as soon as the wheel is on it.

use crate::ground::Wheel;
use crate::loader::peek;

/// The title's list: number of entries and address of the first one; size of an entry; the entries of a round feature
/// begin with the centre, followed by the radius and by the type with the shape (0x40: round).
const LIST: [usize; 2] = [0x9E5_37C4, 0x9E5_37C8];
const LONG: usize = 0xA0 / 4;
const RADIUS: usize = 0x10 / 4;
const TYPE: usize = 0x24 / 4;
const REFLECTOR: u32 = 0x42;
/// The title's numbers of the grounds that are reflectors: how many, and address of the first one (64 bits each).
const GROUNDS: [usize; 2] = [0x9E5_4114, 0x9E5_4118];

/// Entries read at once, and the largest number that is accepted.
const AT_ONCE: usize = 16;
const MOST: usize = 4096;
/// Interval between two readings (s), and the distance up to which the reflectors are kept (m).
const READS: f64 = 0.5;
const NEAR: f32 = 45.0;
/// Time by which a crossing is reported in advance (s); half the width of a tyre (m); minimum speed (m/s).
const AHEAD: f32 = 0.10;
const TYRE: f32 = 0.09;
const SLOWEST: f32 = 1.5;
/// Two crossings of a wheel within this distance (m) and time (s) are the same reflector.
const SAME: (f32, f64) = (1.0, 1.0);
/// Time around a crossing in which the spring moves because of it (s).
const ABOUT: f64 = 0.06;
/// Minimum time between two clicks (s): of a dense row only every second or third reflector is felt, as the clicks would
/// otherwise merge into a buzz. An interval that has been regular so far may become shorter by this share, so that the
/// rhythm does not alternate at a constant speed; it remains above the least distance of small knocks (haptics/habit.rs). Two
/// wheels side by side may click within the last time (s).
const APART: f64 = 0.175;
const STAYS: f64 = 0.12;
const TOGETHER: f64 = 0.012;
/// Number of crossings that are kept for each wheel. The axle that follows does not click on a reflector that the other one
/// has crossed within this time (s).
const KEPT: usize = 8;
const FOLLOWS: f64 = 4.0;

const WHEELS: usize = 4;
type Flat = [f32; 2];

pub(crate) struct Reflectors {
    /// Centre and radius (m).
    all: Vec<[f32; 4]>,
    grounds: Vec<u16>,
    read: f64,
    /// Contact point of each wheel in the previous frame, and its time (s).
    were: [Option<(f64, [f32; 3])>; WHEELS],
    /// The last crossings of each wheel; the time of the last click (s), its side, and the interval before it (s).
    told: [[(f64, Flat); KEPT]; WHEELS],
    click: (f64, f32),
    every: f64,
    lines: u32,
}

impl Reflectors {
    pub(crate) const NEW: Self = Self { all: Vec::new(), grounds: Vec::new(), read: -9.0, were: [None; WHEELS], told: [[(-9.0, [0.0; 2]); KEPT]; WHEELS], click: (-9.0, 0.0), every: 9.0, lines: 0 };

    /// Reads the title's list around `place`, if this is due.
    pub(crate) fn read(&mut self, base: usize, now: f64, place: [f32; 3]) {
        if base == 0 || (0.0..READS).contains(&(now - self.read)) {
            return;
        }
        self.read = now;
        let list = |[many, first]: [usize; 2], most: usize| Some((peek::<u32>(base + many)? as usize, peek::<usize>(base + first)?)).filter(|l| (1..=most).contains(&l.0) && l.1 != 0);
        self.grounds = list(GROUNDS, 8).map_or(Vec::new(), |(many, first)| (0..many).filter_map(|n| peek::<u64>(first + 8 * n)).map(|g| g as u16).collect());
        self.all.clear();
        let Some((many, first)) = list(LIST, MOST) else { return };
        for n in (0..many).step_by(AT_ONCE) {
            let at = |n: usize| first + 4 * LONG * n;
            let some = peek::<[[u32; LONG]; AT_ONCE]>(at(n)).map_or_else(|| (n..n + AT_ONCE).map_while(|n| peek::<[u32; LONG]>(at(n))).collect(), Vec::from);
            let reflectors = some.into_iter().take(many - n).filter(|e| e[TYPE] & 0xFF == REFLECTOR).map(|e| [e[0], e[1], e[2], e[RADIUS]].map(f32::from_bits));
            let near = |r: &[f32; 4]| (0.005..0.5).contains(&r[3]) && (r[0] - place[0]).hypot(r[1] - place[1]) < NEAR;
            self.all.extend(reflectors.filter(near));
        }
        if crate::haptics::measure::ON && !self.all.is_empty() && self.lines == 0 {
            self.lines = 1;
            tracing::info!("reflectors: {} within {NEAR} m, of {many} features of the road; grounds {:x?}; the first one at {:.2?}", self.all.len(), self.grounds, self.all[0]);
        }
    }

    /// Whether the wheel `i` crosses a reflector at about this time (s).
    pub(crate) fn crossed(&self, i: usize, now: f64) -> bool {
        self.told[i].iter().any(|t| (now - t.0).abs() < ABOUT)
    }

    /// One frame. `grounds`: the title's number of the ground under each wheel in its last two steps. Returns for each
    /// wheel the time until it clicks on a reflector (s), and the level of the click (dB).
    pub(crate) fn step(&mut self, now: f64, wheels: &[Option<Wheel>; WHEELS], grounds: [[u32; 2]; WHEELS]) -> [Option<(f32, f32)>; WHEELS] {
        std::array::from_fn(|i| {
            let w = wheels[i].filter(|w| w.touching);
            let was = std::mem::replace(&mut self.were[i], w.map(|w| (now, w.at)));
            let (w, (then, from)) = w.zip(was)?;
            let dt = (now - then) as f32;
            let pace = [0, 1].map(|k| (w.at[k] - from[k]) / dt);
            let fast = pace[0].hypot(pace[1]);
            if !(0.002..0.15).contains(&dt) || !(SLOWEST..100.0).contains(&fast) {
                return None;
            }
            let told = |i: usize, place: Flat, within: f64| self.told[i].iter().any(|t| now - t.0 < within && (t.1[0] - place[0]).hypot(t.1[1] - place[1]) < SAME.0);
            let known = |place: Flat| told(i, place, SAME.1);
            let crosses = |r: &[f32; 4]| {
                let to = [r[0] - w.at[0], r[1] - w.at[1]];
                let after = (to[0] * pace[0] + to[1] * pace[1]) / (fast * fast);
                let aside = (to[0] * pace[1] - to[1] * pace[0]).abs() / fast;
                // Also those that were crossed since the previous frame.
                ((-dt..AHEAD).contains(&after) && aside < r[3] + TYRE && (r[2] - w.at[2]).abs() < 0.5).then_some((after.max(0.0), [r[0], r[1]]))
            };
            let here = [w.at[0], w.at[1]];
            let on = grounds[i].iter().any(|g| self.grounds.contains(&(*g as u16))).then_some((0.0, here));
            let first = self.all.iter().filter_map(crosses).filter(|f| !known(f.1)).min_by(|a, b| a.0.total_cmp(&b.0));
            let (after, place) = first.or(on.filter(|_| !known(here)))?;
            let at = now + f64::from(after);
            let follows = (0..WHEELS).any(|of| wheels[of].is_some_and(|o| (o.place[1] > 0.0) != (w.place[1] > 0.0)) && told(of, place, FOLLOWS));
            self.told[i].rotate_right(1);
            self.told[i][0] = (at, place);
            let (since, side) = ((at - self.click.0).abs(), w.place[0].signum());
            let beside = since < TOGETHER && side != self.click.1;
            let regular = since > (1.0 - STAYS) * APART && (since - self.every).abs() < STAYS * self.every;
            if follows || !(beside || regular || since >= APART) {
                return None;
            }
            if !beside {
                self.every = since;
            }
            self.click = (at, side);
            Some((after, high(fast)))
        })
    }
}

/// Level of a click (dB) at this speed (m/s): 23 at walking pace, 26 at 8 m/s, 29 at 14, 31 at 20, 33 at 28, 36 from 40 on.
fn high(fast: f32) -> f32 {
    18.0 + 18.0 * (fast / 40.0).clamp(0.0, 1.0).powf(0.47)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::Title;
    use crate::ground::Whose;
    use crate::haptics::feet::Ground;

    fn wheel(side: f32, ahead: f32, at: [f32; 3]) -> Option<Wheel> {
        Some(Wheel { place: [side, ahead, -0.4], touching: true, at, kind: 3, ground: Ground::default(), whose: Whose::Map, sinks: 0.0, wet: false, slip: [0.0; 2], slides: 0.0, pace: [0.0, 20.0], squeezed: 0.1, stop: 0.3, steered: 0.0 })
    }

    /// A car drives north at `fast` m/s, its left wheels at x = 0, past reflectors every 12.2 m at x = `off`. Returns
    /// the wheel and the time (s) of each click, and when each front wheel really crosses a reflector.
    fn drives(fps: f64, fast: f32, off: f32, all: bool, seconds: f64) -> (Vec<(usize, f64)>, Vec<(usize, f64)>) {
        let mut reflectors = Reflectors::NEW;
        reflectors.grounds = vec![0xA9];
        let places: Vec<[f32; 4]> = (1..60).map(|n| [off, 12.2 * n as f32, 0.0, 0.06]).collect();
        if all {
            reflectors.all = places.clone();
        }
        let corners = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.3), (0.8, -1.3f32)];
        let (mut clicks, mut t) = (Vec::new(), 0.0f64);
        while t < seconds {
            let at = |(x, y): (f32, f32)| [x + 0.8, y + fast * t as f32, 0.02];
            let on = corners.map(|c| { let p = at(c); let hit = places.iter().any(|r| (r[0] - p[0]).hypot(r[1] - p[1]) < 0.12); [if hit { 0x7_00A9 } else { 0xAD }, 0xAD] });
            let found = reflectors.step(100.0 + t, &corners.map(|c| wheel(c.0, c.1, at(c))), on);
            clicks.extend(found.iter().enumerate().filter_map(|(i, f)| f.map(|f| (i, t + f64::from(f.0)))));
            t += (1.0 + 0.2 * (t * 31.0).sin()) / fps;
        }
        let due = |i: usize| places.iter().filter(move |_| (off - corners[i].0 - 0.8).abs() < 0.15).map(move |r| (i, f64::from((r[1] - corners[i].1) / fast)));
        let mut real: Vec<_> = (0..2).flat_map(due).filter(|r| r.1 < seconds).collect();
        real.sort_by(|a, b| a.1.total_cmp(&b.1));
        clicks.sort_by(|a, b| a.1.total_cmp(&b.1));
        // Without those at the end, which are due after the last frame.
        let end = real.last().map_or(seconds, |r| r.1 - 0.02);
        (clicks.retain(|t| t.1 < end), real.retain(|r| r.1 < end));
        (clicks, real)
    }

    #[test]
    fn a_reflector_is_one_click_of_the_front_wheel_that_crosses_it() {
        for (fps, fast) in [(25.0, 8.0), (45.0, 20.0), (60.0, 30.0)] {
            let (clicks, real) = drives(fps, fast, 0.05, true, 6.0);
            assert_eq!(clicks.len(), real.len(), "{fps} {fast}");
            assert!(clicks.iter().zip(&real).all(|(a, b)| a.0 == b.0 && a.0 == 0 && (a.1 - b.1).abs() < 0.002), "{clicks:?} {real:?}");
        }
        // Between the wheels.
        assert!(drives(45.0, 20.0, 0.8, true, 6.0).0.is_empty() && drives(45.0, 1.0, 0.0, true, 6.0).0.is_empty());
    }

    /// A row of reflectors at this distance (m) under the left wheels at `fast` m/s; `across`: under the right ones too.
    /// Returns the time, the wheel and the level of each click.
    fn row(apart: f32, fast: impl Fn(f64) -> f32, across: bool) -> Vec<(f64, usize, f32)> {
        let mut reflectors = Reflectors::NEW;
        reflectors.all = (0..400).flat_map(|n| [0.0, 1.6].map(|x| [x, 5.0 + apart * n as f32, 0.0, 0.06])).filter(|r| across || r[0] == 0.0).collect();
        let (mut all, mut way) = (Vec::new(), 0.0);
        for n in 0..360 {
            let t = f64::from(n) / 60.0;
            way += fast(t) / 60.0;
            let on = [(0.0, 1.4), (1.6, 1.4), (0.0, -1.3), (1.6, -1.3f32)].map(|(x, y)| wheel(x - 0.8, y, [x, y + way, 0.02]));
            all.extend(reflectors.step(100.0 + t, &on, [[0xAD; 2]; WHEELS]).iter().enumerate().filter_map(|(i, f)| f.map(|f| (t + f64::from(f.0), i, f.1))));
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all
    }

    /// Of a denser row every second, third ... reflector is felt, at an even distance.
    #[test]
    fn there_are_at_most_six_clicks_a_second_in_an_even_rhythm() {
        for (apart, fast, each) in [(5.0, 25.0, 1.0), (5.0, 45.0, 2.0), (2.0, 20.0, 2.0), (1.2, 25.0, 4.0), (1.2, 40.0, 6.0f32)] {
            let all = row(apart, |_| fast, false);
            let gaps: Vec<f64> = all.windows(2).map(|w| w[1].0 - w[0].0).collect();
            let gap = f64::from(each * apart / fast);
            assert!(all.len() > 10 && all.iter().all(|c| c.1 == 0) && gaps.iter().all(|g| (g - gap).abs() < 0.002), "{apart} {fast}: {gaps:.3?}");
            assert!(gap > 0.17 && all.iter().all(|c| (c.2 - high(fast)).abs() < 0.1), "{all:?}");
        }
        // At a changing speed the share changes only once.
        let all = row(5.0, |t| 20.0 + 3.0 * t as f32, false);
        let gaps: Vec<f64> = all.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(gaps.iter().all(|g| *g > 0.15) && gaps.windows(2).filter(|w| w[1] > 1.3 * w[0]).count() == 1, "{gaps:.3?}");
    }

    /// The faster the vehicle, the stronger the click.
    #[test]
    fn a_reflector_is_stronger_at_a_higher_speed() {
        let all = [4.0, 8.0, 14.0, 20.0, 28.0, 40.0].map(|fast| row(40.0, |_| fast, false).iter().map(|c| c.2).fold(0.0, f32::max));
        assert!(all.windows(2).all(|w| (1.5..3.5).contains(&(w[1] - w[0]))) && (23.0..25.0).contains(&all[0]) && all[5] < 36.1, "{all:?}");
    }

    /// Two reflectors side by side are felt at the same time in both hands.
    #[test]
    fn both_wheels_of_an_axle_click_together() {
        let all = row(12.0, |_| 20.0, true);
        assert!(all.len() > 16 && all.len() % 2 == 0 && all.chunks(2).all(|c| c[0].1 + c[1].1 == 1 && (c[1].0 - c[0].0).abs() < 0.001 && c[0].2 == c[1].2), "{all:?}");
    }

    /// In reverse the rear axle comes first.
    #[test]
    fn in_reverse_the_rear_wheel_clicks() {
        let mut reflectors = Reflectors::NEW;
        reflectors.all = vec![[0.0, -6.0, 0.0, 0.06]];
        let all: Vec<usize> = (0..240).flat_map(|n| {
            let (t, way) = (f64::from(n) / 60.0, -5.0 * n as f32 / 60.0);
            let on = [(-0.8, 1.4), (0.8, 1.4), (-0.8, -1.3), (0.8, -1.3f32)].map(|(x, y)| wheel(x, y, [x + 0.8, y + way, 0.02]));
            reflectors.step(100.0 + t, &on, [[0xAD; 2]; WHEELS]).iter().enumerate().filter_map(|(i, f)| f.map(|_| i)).collect::<Vec<_>>()
        }).collect();
        assert_eq!(all, [2]);
    }

    #[test]
    fn without_the_list_the_ground_under_a_wheel_indicates_it() {
        let (clicks, real) = drives(60.0, 6.0, 0.0, false, 8.0);
        // Not more often than it happens, and not twice for the same one.
        assert!(clicks.len() * 10 >= real.len() * 9 && clicks.len() <= real.len(), "{} {}", clicks.len(), real.len());
        assert!(clicks.iter().all(|t| real.iter().any(|r| r.0 == t.0 && (r.1 - t.1).abs() < 0.04)));
    }

    #[test]
    fn the_list_of_the_title_is_read() {
        let mut t = Title::new();
        let (first, ids) = (t.lump(0xA0 * 40), t.lump(16));
        let place = [3000.0f32, -900.0, 12.0];
        for n in 0..40u32 {
            let at = first + 0xA0 * n as usize;
            // Every other one is an expansion joint, and the last ones are farther away.
            (t.put(at, [place[0], place[1] + 3.0 * n as f32, place[2]]), t.put(at + 0x10, 0.05f32), t.put(at + 0x24, if n % 2 == 0 { 0x42u8 } else { 0x04 }));
        }
        (t.at(LIST[0], 40u32), t.at(LIST[1], first), t.at(GROUNDS[0], 1u32), t.at(GROUNDS[1], ids), t.put(ids, 0x5_0000_00A9u64));
        let mut all = Reflectors::NEW;
        all.read(t.base(), 10.0, place);
        assert!(all.all.len() == 8 && all.grounds == [0xA9] && all.all[1] == [3000.0, -894.0, 12.0, 0.05], "{:?}", all.all);
        // Not more often than necessary, and nothing without a list.
        t.at(LIST[0], 0u32);
        all.read(t.base(), 10.2, place);
        assert_eq!(all.all.len(), 8);
        all.read(t.base(), 10.6, place);
        assert!(all.all.is_empty());
    }
}
