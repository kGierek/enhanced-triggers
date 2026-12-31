//! Detects the axles of a passing train close to the player among the title's vehicles. The effect is in
//! haptics/nearby.rs.
//!
//! A train is felt by its axles on the rail joint beside the player, and by the gust of air as its front passes
//! (haptics/passing.rs). Its carriages are vehicles of the title with a position each, so the moment at which each axle
//! is beside the player follows from their velocity.

use std::time::{Duration, Instant};

use super::{Body, Flat, Goes, Made, VEHICLES, body, dot, ease, foreseen, less, pool, size, times};
use crate::ground::skeleton;
use crate::haptics::nearby::{BESIDE, Pulse, What, tell};
use crate::haptics::passing::{Air, LATER};
use crate::loader::peek;

/// Time by which a pulse is reported in advance (s): longer than the longest interval between two checks.
const AHEAD: f32 = 0.20;

/// One check.
pub(super) struct Look {
    pub base: usize,
    pub now: Instant,
    /// The title's clock (ms), and game seconds per real second.
    pub at: u32,
    pub rate: f32,
    /// The player, or the vehicle the player is in, and whether it is the latter.
    pub me: Body,
    pub rides: bool,
    /// Unit vector to the right in the picture.
    pub right: Flat,
    /// Strength as configured; 1: 100%.
    pub strong: f32,
}

fn part(from: f32, to: f32, x: f32) -> f32 {
    ((x - from) / (to - from)).clamp(0.0, 1.0)
}

// ---- Bones -------------------------------------------------------------------

/// The title's numbers for the bones of a vehicle: the front and the rear bogie.
const BOGIES: usize = 597;

/// Rest positions of the two bogies (m: right, ahead, up), relative to the centre of the vehicle's box and to its
/// lowest point. None for each bone that the vehicle does not have or that is not within its box.
fn bogies(base: usize, vehicle: usize, [low, high]: [[f32; 4]; 2]) -> Option<[Option<[f32; 3]>; 2]> {
    let at = |of: usize, there: usize| peek::<usize>(of.wrapping_add(there)).filter(|p| *p != 0);
    // The model assigns a bone to each of the title's numbers (fittings.rs).
    let numbers = peek::<[i16; 2]>(at(at(at(vehicle, 0x20)?, 0xF8)?, 0)? + 2 * BOGIES)?;
    if numbers.iter().all(|bone| *bone <= 0) {
        return None;
    }
    // Skeleton data: number of bones, and the inverse rest transform of each: a rotation by rows and a translation.
    let table = at(skeleton(base, vehicle)?, 0x18)?;
    let (many, rest) = (peek::<u16>(table + 0x6C)?, at(table, 0x30)?);
    Some(numbers.map(|bone| {
        let bone = usize::try_from(bone).ok().filter(|b| (1..usize::from(many)).contains(b))?;
        let m = peek::<[f32; 16]>(rest + 64 * bone)?;
        let place = [0, 1, 2].map(|i| -(0..3).map(|k| m[4 * i + k] * m[12 + k]).sum::<f32>());
        let inside = (0..3).all(|i| (low[i] - 0.4..=high[i] + 0.4).contains(&place[i]));
        inside.then(|| [place[0] - (low[0] + high[0]) / 2.0, place[1] - (low[1] + high[1]) / 2.0, place[2] - low[2]])
    }))
}

// ---- Trains ------------------------------------------------------------------

/// Model of a vehicle; and the type of the vehicle in it: 12 and 13 are trains.
const MODEL: usize = 0x20;
const SORT: usize = 0x1DC;

fn carriage(model: usize) -> bool {
    peek::<u32>(model.wrapping_add(SORT)).is_some_and(|sort| matches!(sort, 12 | 13))
}

/// Whether this vehicle is a carriage of a train.
pub(super) fn rails(at: usize) -> bool {
    peek::<usize>(at.wrapping_add(MODEL)).filter(|m| *m != 0).is_some_and(carriage)
}

/// Maximum distance of a carriage (m).
const AROUND: f32 = 90.0;
/// Number of models of which it is known whether they are carriages.
const MODELS: usize = 256;
/// Half the distance between the two axles of a bogie (m); distance of a bogie from the end of a carriage without bones
/// for them (m).
const AXLES: f32 = 1.15;
const END: f32 = 2.7;
/// Maximum distance between the player and the side of the train (m), and between their heights: a train is felt from the
/// edge of the platform and from beside the track.
const BY: f32 = 2.75;
const LEVELS_APART: f32 = 3.0;
/// Level of an axle (dB) at the player and at this distance (m), and at the maximum distance; linear in between. In a vehicle all
/// of them are higher by the last value, as single events are noticed less there. Reduction for a slow train, at this speed, and
/// the speed from which there is none (m/s). If both axles of a bogie are felt, the first one is weaker than the second one. No
/// reduction goes below the level at the maximum distance.
const JOLTS: f32 = 30.5;
const EDGE: (f32, f32) = (2.0, 28.8);
const LEAST: f32 = 26.5;
const RIDES: f32 = 2.0;
const SLOW: (f32, f32, f32) = (1.0, 2.5, 12.0);
const FIRST: f32 = -1.0;
/// Rise and fall: reduction at both ends of the train (dB), and the length over which it disappears (m).
const ENDS: (f32, f32) = (1.0, 25.0);
/// Minimum interval between two axles (s): at most four a second, so that at more than 9 m/s a bogie is one jolt. From this duration on (s), a long train is weaker (dB) and only one bogie of
/// each carriage is felt. After this pause (s) another train passes.
const APART: Duration = Duration::from_millis(250);
const LONG: (Duration, f32) = (Duration::from_secs(8), 1.0);
const ANOTHER: Duration = Duration::from_secs(4);

/// A carriage: its box, its velocity, and the positions of its bogies along it, relative to the centre of the box (m).
#[derive(Clone, Copy)]
struct Car {
    body: Body,
    pace: Flat,
    bogies: [f32; 2],
}

/// The gust: its level at 100% beside the train at this speed (m/s) and above it; the speeds between which a slow train gains
/// one, and the power by which it depends on the speed; and the distances from the side of the train between which it fades out
/// (m).
const GUST: f32 = 0.38;
const GUST_FULL: (f32, f32) = (14.0, 0.8);
const GUST_FROM: [f32; 2] = [4.0, 8.0];
const GUST_FADES: [f32; 2] = [2.0, 7.0];
/// Its beginning, its peak and its end, relative to the moment at which the front is beside the player (s); its frequency
/// before and after its peak (Hz); and the level of the push of air under it, relative to its own.
const GUST_TIMES: [f32; 3] = [-0.16, 0.05, 0.55];
const GUST_HZ: [f32; 2] = [190.0, 135.0];
const GUST_PUSH: f32 = 0.20;
/// Time in which its frequency changes (s).
const GUST_NEAR: f32 = 0.12;
/// A weaker one is omitted.
const GUST_LEAST: f32 = 0.11;

/// The first carriage of a train that is about to pass the player or has just begun to: its id, how it passes, and the level of
/// its gust.
fn front(me: &Body, mine: Flat, cars: &[Car], soon: f32) -> Option<(u32, Goes, f32)> {
    let passes = |c: &Car| {
        // The heights are compared here, as the floor of a carriage is above that of a player beside the track.
        let gap = (c.body.high[0] - me.high[1]).max(me.high[0] - c.body.high[1]);
        let goes = foreseen(me, mine, &Body { high: me.high, ..c.body }, c.pace)?;
        (c.body.of != me.of && gap <= LEVELS_APART).then_some((*c, goes))
    };
    let all: Vec<(Car, Goes)> = cars.iter().filter_map(passes).collect();
    let leads = |(car, goes): &(Car, Goes)| {
        let track = |c: &Car| dot(c.pace, car.pace) > 0.0 && dot(less(c.body.at, car.body.at), [-goes.way[1], goes.way[0]]).abs() < 6.0;
        !all.iter().any(|(c, g)| g.nose < goes.nose && track(c))
    };
    let (car, goes) = all.iter().find(|one| one.1.nose < soon && one.1.nose + GUST_TIMES[2] > 0.0 && leads(one))?;
    let speed = ease(part(GUST_FROM[0], GUST_FROM[1], goes.own)) * (goes.own / GUST_FULL.0).min(1.0).powf(GUST_FULL.1);
    let loud = GUST * speed * ease(1.0 - part(GUST_FADES[0], GUST_FADES[1], goes.off));
    (loud > GUST_LEAST).then_some((car.body.of, *goes, loud))
}

/// An axle that is beside the player after this time (game seconds): its carriage and its number there, its level (dB),
/// the direction from the player, and whether it belongs to the carriage's second bogie.
#[derive(Clone, Copy)]
struct Axle {
    of: (u32, usize),
    after: f32,
    high: f32,
    to: Flat,
    second: bool,
}

/// The axles that will be beside the player within `soon` seconds.
fn axles(me: &Body, mine: Flat, cars: &[Car], soon: f32) -> Vec<Axle> {
    let mut all = Vec::new();
    for car in cars.iter().filter(|c| size(c.pace) >= SLOW.1 && c.body.of != me.of) {
        let goes = less(car.pace, mine);
        let fast = size(goes);
        let gap = (car.body.high[0] - me.high[1]).max(me.high[0] - car.body.high[1]);
        if fast < SLOW.1 || gap > LEVELS_APART {
            continue;
        }
        let way = times(goes, 1.0 / fast);
        // The ends of the train, as far as it is known: the carriages on the same track.
        let from = |b: &Body| less(b.at, car.body.at);
        let track = cars.iter().filter(|c| dot(c.pace, car.pace) > 0.0 && dot(from(&c.body), [-way[1], way[0]]).abs() < 6.0);
        let [back, front] = track.fold([f32::MAX, f32::MIN], |[a, b], c| {
            let at = dot(less(c.body.at, me.at), way);
            [a.min(at - c.body.half[1]), b.max(at + c.body.half[1])]
        });
        for (n, along) in car.bogies.into_iter().flat_map(|b| [b - AXLES, b + AXLES]).enumerate() {
            let q = less([0, 1].map(|i| car.body.at[i] + car.body.ahead[i] * along), me.at);
            let is = dot(q, way);
            let after = -is / fast;
            let to = [0, 1].map(|i| q[i] - way[i] * is);
            let off = (size(to) - car.body.half[0] - me.half[0]).max(0.0);
            if !(0.0..soon).contains(&after) || off > BY {
                continue;
            }
            let turned = dot(car.body.ahead, way);
            let bogie = car.bogies[n / 2];
            let leads = (along - bogie) * turned > 0.0;
            let end = 1.0 - part(0.0, ENDS.1, (front - is).min(is - back));
            // Faster trains: one jolt for both axles.
            let first = leads && 2.0 * AXLES >= fast * APART.as_secs_f32();
            let high = JOLTS + (EDGE.1 - JOLTS) * part(0.0, EDGE.0, off) + (LEAST - EDGE.1) * part(EDGE.0, BY, off);
            let high = high - SLOW.0 * (1.0 - part(SLOW.1, SLOW.2, size(car.pace))) - ENDS.0 * end + if first { FIRST } else { 0.0 };
            all.push(Axle { of: (car.body.of, n), after, high, to, second: bogie * turned < 0.0 });
        }
    }
    all.sort_by(|a, b| a.after.total_cmp(&b.after));
    all
}

/// A carriage in the title's memory: its address and id, its bogies, and its position at the last check.
struct Known {
    at: usize,
    of: u32,
    bogies: [f32; 2],
    was: Flat,
}

struct Trains {
    known: Vec<Known>,
    boxes: Vec<Made>,
    /// The part of the title's vehicles that is searched next; and the models found so far, with whether each is a
    /// carriage.
    block: usize,
    models: Vec<(usize, bool)>,
    /// Position of the player at the last check, and the title's clock then (ms).
    me: (u32, Flat),
    at: u32,
    /// The axles that have been reported, and when they were due; when this train began to pass.
    told: Vec<((u32, usize), Instant)>,
    began: Option<Instant>,
    /// The carriage with the last gust, and when that was.
    gust: Option<(u32, Instant)>,
}

impl Trains {
    const NEW: Self = Self { known: Vec::new(), boxes: Vec::new(), block: 0, models: Vec::new(), me: (0, [0.0; 2]), at: 0, told: Vec::new(), began: None, gust: None };

    /// Searches 64 of the title's vehicles for carriages: all of them take half a second.
    fn search(&mut self, look: &Look) -> Option<()> {
        let all = pool(look.base, VEHICLES)?;
        self.block = (self.block + 1) % all.blocks().max(1);
        for at in all.some(self.block) {
            let Some(model) = peek::<usize>(at.wrapping_add(MODEL)).filter(|m| *m != 0) else { continue };
            let known = self.models.iter().find(|m| m.0 == model).map(|m| m.1);
            let is = known.unwrap_or_else(|| {
                if self.models.len() == MODELS {
                    self.models.clear();
                }
                let is = carriage(model);
                self.models.push((model, is));
                is
            });
            let Some(b) = is.then(|| body(at, VEHICLES, &mut self.boxes)).flatten().filter(|b| size(less(b.at, look.me.at)) < AROUND) else { continue };
            if self.known.iter().all(|k| k.of != b.of) {
                let made = self.boxes.iter().find(|m| m.0 == b.of).map(|m| m.1);
                let [front, rear] = made.and_then(|m| bogies(look.base, at, m)).unwrap_or_default().map(|p| p.map(|p| p[1]));
                let usual = (b.half[1] - END).max(0.5 * b.half[1]);
                let bogies = front.zip(rear).filter(|(f, r)| f - r > b.half[1]).map_or([usual, -usual], |(f, r)| [f, r]);
                self.known.push(Known { at, of: b.of, bogies, was: [f32::NAN; 2] });
            }
        }
        Some(())
    }

    /// Reads the positions of the carriages.
    fn read(&mut self, look: &Look) -> Vec<Car> {
        self.search(look);
        let close = |b: &Body| size(less(b.at, look.me.at)) < AROUND;
        let dt = look.at.wrapping_sub(self.at) as f32 / 1000.0;
        let (boxes, mut cars) = (&mut self.boxes, Vec::new());
        self.known.retain_mut(|k| {
            let Some(b) = body(k.at, VEHICLES, boxes).filter(|b| b.of == k.of && close(b)) else { return false };
            let went = less(b.at, std::mem::replace(&mut k.was, b.at));
            // NaN at the first check, and too far if the title has moved it.
            if (0.01..1.0).contains(&dt) && size(went) < 90.0 * dt {
                cars.push(Car { body: b, pace: times(went, 1.0 / dt), bogies: k.bogies });
            }
            true
        });
        let known = &self.known;
        self.boxes.retain(|m| known.iter().any(|k| k.of == m.0));
        cars
    }

    /// Reports the axles, and returns the gust of a train whose front is about to pass or has just passed.
    fn step(&mut self, look: &Look, cars: &[Car]) -> Option<Air> {
        let dt = look.at.wrapping_sub(self.at) as f32 / 1000.0;
        let went = less(look.me.at, self.me.1);
        let known = self.me.0 == look.me.of && (0.01..1.0).contains(&dt);
        (self.me, self.at) = ((look.me.of, look.me.at), look.at);
        let (now, rate) = (look.now, look.rate.max(0.1));
        self.told.retain(|t| t.1 + ANOTHER > now);
        if self.told.is_empty() {
            self.began = None;
        }
        if !known || cars.is_empty() {
            return None;
        }
        let mine = times(went, 1.0 / dt);
        for a in axles(&look.me, mine, cars, AHEAD * rate) {
            let due = now + Duration::from_secs_f32(a.after / rate);
            // The reports of two checks overlap; and two axles in quick succession are one.
            if self.told.iter().any(|t| t.0 == a.of) || self.told.iter().any(|t| due < t.1 + APART && t.1 < due + APART) {
                continue;
            }
            let long = self.began.is_some_and(|began| due > began + LONG.0);
            if long && a.second {
                continue;
            }
            if self.began.is_none() {
                self.began = Some(due);
                if crate::haptics::measure::ON {
                    let car = cars.iter().find(|c| c.body.of == a.of.0);
                    let (fast, bogies) = car.map_or((0.0, [0.0; 2]), |c| (size(c.pace), c.bogies));
                    tracing::info!("close by: a train of {} carriages or more at {fast:.1} m/s, {:.1} m away, bogies at {bogies:.1?} m", cars.len(), size(a.to));
                }
            }
            self.told.push((a.of, due));
            let side = BESIDE * (1.4 * dot(a.to, look.right) / size(a.to).max(0.1)).clamp(-1.0, 1.0);
            let high = (a.high - if long { LONG.1 } else { 0.0 }).max(LEAST) + if look.rides { RIDES } else { 0.0 };
            tell(Pulse { what: What::Axle, at: due, high, strong: look.strong, side });
        }
        let (of, goes, loud) = front(&look.me, mine, cars, (AHEAD - GUST_TIMES[0]) * rate)?;
        let when = |s: f32| if s >= 0.0 { now + Duration::from_secs_f32(s / rate) } else { now.checked_sub(Duration::from_secs_f32(-s / rate)).unwrap_or(now) };
        let nose = when(goes.nose);
        if self.gust.is_none_or(|(_, was)| nose > was + ANOTHER) {
            self.gust = Some((of, nose));
            if crate::haptics::measure::ON {
                tracing::info!("close by: the front of a train at {:.1} m/s, {:.1} m away: gust at a level of {:.2}", goes.own, goes.off, loud * look.strong);
            }
        }
        if self.gust.is_some_and(|gust| gust.0 != of) {
            return None;
        }
        let [from, peak, to] = GUST_TIMES.map(|s| when(goes.nose + s));
        let (side, way) = (dot(goes.side, look.right), dot(goes.way, look.right));
        let (side, way) = if look.rides { (side.signum(), 0.0) } else { (side, way) };
        Some(Air { of, from, peak, to: to + Duration::from_secs_f32(LATER), nose, tail: to, near: GUST_NEAR, loud: loud * look.strong, hz: GUST_HZ, push: GUST_PUSH, side, goes: way })
    }
}

pub(super) struct Nearby {
    trains: Trains,
}

impl Nearby {
    pub(super) const NEW: Self = Self { trains: Trains::NEW };

    /// Whether a train is near.
    pub(super) fn trains(&self) -> bool {
        !self.trains.known.is_empty()
    }

    /// One check. Returns the gust of a train that is passing.
    pub(super) fn look(&mut self, look: &Look) -> Option<Air> {
        let cars = self.trains.read(look);
        self.trains.step(look, &cars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::Title;
    use crate::haptics::nearby::{alone, told};

    const NORTH: Flat = [0.0, 1.0];
    const EAST: Flat = [1.0, 0.0];
    const PLAYER: u32 = 0x6_0007;

    fn stands(of: u32, [wide, long]: Flat, at: Flat) -> Body {
        let person = of == PLAYER;
        Body { of, at, high: if person { [0.0, 1.9] } else { [0.1, 1.5] }, ahead: NORTH, half: [wide / 2.0, long / 2.0], flies: false, bicycle: false }
    }
    fn player(at: Flat) -> Body {
        stands(PLAYER, [0.5, 0.5], at)
    }

    /// A train of `n` carriages of 20 m passes to the north at `fast` m/s, `off` m to the right of the player, who moves
    /// north at `mine` m/s, in a vehicle if `rides`. Its front is beside the starting point after 3 s. Returns the time and the
    /// pulse for each axle.
    fn train(n: u32, fast: f32, off: f32, mine: f32, seconds: f32) -> Vec<(f32, Pulse)> {
        passes(n, fast, off, mine, seconds, false)
    }
    fn passes(n: u32, fast: f32, off: f32, mine: f32, seconds: f32, rides: bool) -> Vec<(f32, Pulse)> {
        let (start, pulses) = runs(n, [fast, mine], off, seconds, rides, |_, _| ());
        pulses.into_iter().map(|p| (p.at.duration_since(start).as_secs_f32(), p)).collect()
    }

    /// The same: the start of the clock, and the pulses. `each` receives the time of each check (s) and the gust it reports.
    fn runs(n: u32, [fast, mine]: [f32; 2], off: f32, seconds: f32, rides: bool, mut each: impl FnMut(f32, Option<Air>)) -> (Instant, Vec<Pulse>) {
        let _alone = alone();
        let (mut all, mut pulses, start) = (Trains::NEW, Vec::new(), Instant::now());
        for k in 0..(seconds * 10.0) as u32 {
            let t = k as f32 / 10.0;
            let cars: Vec<Car> = (0..n).map(|i| Car { body: Body { high: [0.0, 4.0], ..stands(100 + i, [3.0, 20.0], [off + 1.75, fast * (t - 3.0) - 10.0 - 21.0 * i as f32]) }, pace: [0.0, fast], bogies: [7.3, -7.3] }).collect();
            let cars: Vec<Car> = cars.into_iter().filter(|c| size(less(c.body.at, [0.0, mine * t])) < AROUND).collect();
            let gust = all.step(&Look { base: 0, now: start + Duration::from_millis(100 * u64::from(k)), at: 5000 + 100 * k, rate: 1.0, me: player([0.0, mine * t]), rides, right: EAST, strong: 1.0 }, &cars);
            each(t, gust);
            pulses.extend(told());
        }
        (start, pulses)
    }

    /// The gust of a train of six carriages in all checks that report it, and the start of the clock.
    fn gusts(fast: f32, off: f32, mine: f32, rides: bool) -> (Instant, Vec<(f32, Air)>) {
        let mut all = Vec::new();
        let (start, _) = runs(6, [fast, mine], off, 14.0, rides, |t, gust| all.extend(gust.map(|gust| (t, gust))));
        (start, all)
    }

    #[test]
    fn the_front_of_a_train_brings_one_gust() {
        use crate::haptics::passing::tests::{generate, strength};
        for (fast, off, mine, rides, loud, felt) in [
            (17.0, 0.5, 0.0, false, 0.37..0.39, 32.5..35.5), (17.0, 2.5, 0.0, false, 0.34..0.38, 32.0..35.0), (17.0, 5.0, 0.0, false, 0.11..0.20, 20.0..29.0),
            (8.0, 1.0, 0.0, false, 0.20..0.30, 28.0..32.5), (17.0, 1.5, -20.0, true, 0.37..0.39, 32.5..35.5),
        ] {
            let (start, all) = gusts(fast, off, mine, rides);
            let since = |at: Instant| at.duration_since(start).as_secs_f32();
            let due = 3.0 * fast / (fast - mine);
            // Always the first carriage, at the same moment, and reported before it begins.
            assert!(all.len() > 4 && all.iter().all(|(_, a)| a.of == 100 && (since(a.nose) - due).abs() < 0.004 && loud.contains(&a.loud) && a.side > 0.9), "{fast} {off}: {all:?}");
            assert!(all[0].0 < since(all[0].1.from) - 0.09 && all.last().unwrap().0 > since(all[0].1.peak), "{fast} {off}");
            let reports: Vec<_> = all.iter().map(|(t, a)| (*t, [Some(*a), None])).collect();
            let hands: Vec<f32> = (1..9).map(|seed| strength(&generate(&reports, start, due + 1.0, seed), 1).0).collect();
            let mean = hands.iter().sum::<f32>() / hands.len() as f32;
            println!("a train at {fast} m/s, {off} m away, the player at {mine}: {:.2}, {mean:.1} dB", all[0].1.loud);
            assert!(felt.contains(&mean), "{fast} {off}: {mean} {hands:.1?}");
        }
        // None: too slow, too far away, and a train at a standstill that the player passes.
        for (fast, off, mine) in [(3.5, 1.0, 0.0), (17.0, 7.5, 0.0), (0.0, 1.0, 9.0)] {
            assert!(gusts(fast, off, mine, false).1.is_empty(), "{fast} {off}");
        }
    }

    #[test]
    fn each_axle_of_a_train_is_one_jolt() {
        // A slow train: each axle. A faster one: each bogie, as its two axles are less than 250 ms apart.
        for (n, fast, mine, each) in [(3, 8.0, 0.0, 1), (5, 15.0, 0.0, 2), (5, 12.0, -7.0, 2)] {
            let all = train(n, fast, 1.0, mine, 18.0);
            assert_eq!(all.len(), 4 * n as usize / each, "{fast}");
            for (n, (t, p)) in all.iter().enumerate() {
                // Distance of this axle behind the front of the train.
                let n = n * each;
                let behind = 10.0 - [7.3 + 1.15, 7.3 - 1.15, -7.3 + 1.15, -7.3 - 1.15][n % 4] + 21.0 * (n / 4) as f32;
                let due = (3.0 * fast + behind) / (fast - mine);
                assert!((t - due).abs() < 0.004 && p.what == What::Axle && (p.side - BESIDE).abs() < 0.01, "{n}: {t} {due}");
            }
            // A rise, 30 dB in the middle, a fall.
            let high: Vec<f32> = all.iter().map(|p| p.1.high).collect();
            let middle = high[high.len() / 2 - 1].max(high[high.len() / 2]);
            assert!(middle > high[0] + 0.3 && middle > high[high.len() - 1] + 0.3 && middle > 28.8 && high.iter().all(|h| (26.5..=30.5).contains(h)), "{high:.1?}");
            // The second axle of a bogie is the stronger one.
            assert!(each == 2 || high.chunks(2).skip(1).take(4).all(|w| w[1] > w[0] + 0.5), "{high:.1?}");
        }
    }

    #[test]
    fn a_train_is_weaker_farther_away_and_when_it_is_long() {
        let middle = |off: f32| { let all = train(5, 15.0, off, 0.0, 14.0); all.get(4).map(|p| p.1.high) };
        assert!(middle(0.3).unwrap() > 30.0 && (28.7..28.9).contains(&middle(2.0).unwrap()) && (26.5..27.0).contains(&middle(2.7).unwrap()) && middle(3.0).is_none());
        // In a vehicle it is stronger, at any distance.
        for off in [0.3, 2.0, 2.7] {
            let [on_foot, rides] = [false, true].map(|rides| passes(5, 15.0, off, 0.0, 14.0, rides)[4].1.high);
            assert!((rides - on_foot - RIDES).abs() < 1e-4, "{off} m: {on_foot} {rides}");
        }
        assert!(train(5, 2.0, 1.5, 0.0, 14.0).is_empty());
        // At most four jolts a second at any speed.
        for fast in [10.0, 22.0, 45.0] {
            let all = train(8, fast, 1.5, 0.0, 20.0);
            assert!(all.len() >= 8 && all.windows(2).all(|w| w[1].0 - w[0].0 >= 0.2499), "{fast}: {}", all.len());
        }
        // 30 carriages for 42 s: from 8 s on, one bogie of each carriage, and weaker.
        let long = train(30, 15.0, 1.0, 0.0, 50.0);
        let of = |a: f32, b: f32| long.iter().filter(|p| (a..b).contains(&p.0)).map(|p| p.1.high).collect::<Vec<_>>();
        let (early, late) = (of(5.0, 10.6), of(20.0, 25.6));
        let least = early.iter().copied().fold(f32::MAX, f32::min);
        assert!((7..=9).contains(&early.len()) && late.len() == 4 && late.iter().all(|h| (least - 1.01..=least).contains(h)), "{} {} {early:.1?} {late:.1?}", early.len(), late.len());
    }

    #[test]
    fn the_rest_position_of_a_bone_is_read() {
        let mut t = Title::new();
        let [vehicle, model, first, numbers] = [0x200, 0x300, 0x40, 0x800].map(|n| t.lump(n));
        let [drawn, skeleton, table, rest] = [0x40, 0x200, 0x80, 64 * 40].map(|n| t.lump(n));
        (t.put(vehicle + 0x20, model), t.put(model + 0xF8, first), t.put(first, numbers));
        (t.put(vehicle + 0xF0, drawn), t.put(drawn + 0x10, skeleton), t.put(skeleton + 0x18, table));
        (t.put(table + 0x30, rest), t.put(table + 0x6C, 40u16));
        for n in 0..1024 {
            t.put(numbers + 2 * n, -1i16);
        }
        t.put(numbers + 2 * (BOGIES + 1), 17i16);
        // The bone is turned by 90 degrees and lies at (0.6, -2.3, -0.3).
        t.put(rest + 64 * 17, [0.0f32, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -2.3, -0.6, 0.3, 1.0]);
        let made = [[-0.95, -2.4, -0.5, 0.0], [0.95, 2.6, 1.0, 0.0]];
        let all = bogies(t.base(), vehicle, made).unwrap();
        assert!(all.iter().flatten().count() == 1 && [0.6, -2.4, 0.2].iter().zip(all[1].unwrap()).all(|(a, b)| (a - b).abs() < 1e-5), "{all:?}");
        // One outside of the vehicle's box, and no bone with these numbers.
        assert_eq!(bogies(t.base(), vehicle, [[-0.1; 4], [0.1; 4]]), Some([None; 2]));
        t.put(numbers + 2 * (BOGIES + 1), -1i16);
        assert!(bogies(t.base(), vehicle, made).is_none());
        // The model tells a train.
        for (sort, is) in [(0u32, false), (11, false), (12, true), (13, true), (14, false)] {
            t.put(model + 0x1DC, sort);
            assert_eq!(rails(vehicle), is);
        }
    }
}
