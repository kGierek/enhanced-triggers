//! The metal of a gun, which rings in both hands after the blow of a shot (hammer.rs).
//!
//! - A blow is over after 14 to 33 ms. What makes an engine that starts feel like a machine is what it has beyond that: dense vibrations
//!   between 110 and 350 Hz, 40 dB above the perception threshold over 25 ms (felt.rs). The title's sound of a shot has them as well, and
//!   they are different for each gun: the crack, the slide, the ring of the barrel. But it begins 40 to 70 ms after the round, and a shot
//!   is felt at once.
//! - The sound of each round is therefore kept while it is mixed (bang.rs, [`Metals::learns`]), and the next rounds of the same gun have it
//!   at once: [`TAKES`] for each gun in turn, so that two rounds in a row differ. How it dies away is determined by the shot ([`Ring`]).
//! - A kept sound is processed as a whole, not while it plays (studio.rs): it becomes as loud as the actuators allow without a limiter and
//!   without any distortion above the range that the hands feel. Saturation would add a buzz there, which is only heard.
//! - A gun without a sound yet has one that is made of resonances ([`Made`]).
//! - The metal has the range that the blow leaves free: nothing of the sum is clipped.
//! - Alternatively the sound keeps its own course ([`natural`]): what is felt of it are its deep part and, moved down into the range that the hands
//!   feel, the crack and the clatter of the metal, which are far above it. Its high part is added faintly. It is not felt, but heard from the
//!   controller, whose actuators otherwise sound like a knock on wood.

use std::f32::consts::TAU;

use super::rain::{Dice, RATE};
use super::studio::{COARSE, FINE, STEPS, dense, even, keeps, step};

/// A take has at most this many samples: 0.17 s. Shorter ones than the last value are not kept.
const LONG: usize = 2048;
const SHORTEST: usize = 260;
/// Number of takes of a gun, and of guns that have some.
const TAKES: usize = 3;
const GUNS: usize = 12;

/// The highest peak of a take.
const PEAK: f32 = 0.95;
/// A sound is kept from where it first exceeds this share of its highest level; and a take begins where it is this dense for the first time,
/// as a share of its highest peak, and this long before (s).
const BEGINS: f32 = 0.08;
const SOLID: f32 = 0.65;
const BEFORE: f32 = 0.001;

/// Time in which the metal sets in, and in which a take that ends goes out (s). Below the last value it is over.
const COMES: f32 = 0.003;
const GOES: f32 = 0.006;
const OVER: f32 = 0.02;
/// Range of the pitch from round to round.
const VARIES: f32 = 0.04;
/// Level of what is only heard, during the blow and after it.
const WITH: f32 = 0.20;
const HEARD: f32 = 0.45;
/// The largest number that rings at once: two of one round, and one of the next round.
const MOST: usize = 3;

/// The resonances of a gun whose sound is not known: a small, a medium or a large one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Made {
    Small,
    Medium,
    Large,
}
const RESONANCES: [&[f32]; 3] = [&[187.0, 251.0], &[160.0, 215.0], &[128.0, 176.0, 238.0]];
const SHARPNESS: f32 = 6.0;

/// How the metal of a shot rings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Ring {
    /// What rings as long as the gun's own sound is not known.
    pub(super) made: Made,
    /// For how long it has its full level, and the time constant with which it dies away (s).
    pub(super) long: f32,
    pub(super) dies: f32,
}

#[derive(Clone)]
struct Take {
    n: usize,
    x: [i16; LONG],
}

impl Take {
    fn of(from: &[f32]) -> Self {
        Self { n: from.len().min(LONG), x: std::array::from_fn(|i| from.get(i).map_or(0, |x| (x * 32767.0) as i16)) }
    }

    /// The sample at this place, between two of them on a straight line.
    fn at(&self, place: f32) -> f32 {
        let i = place as usize;
        let of = |i: usize| if i < self.n { f32::from(self.x[i]) / 32767.0 } else { 0.0 };
        of(i) + (of(i + 1) - of(i)) * (place - i as f32)
    }

    /// The same on a smooth curve through four of them: a straight line would add a hiss to high frequencies.
    fn between(&self, place: f32) -> f32 {
        let (i, t) = (place as usize, place.fract());
        let of = |i: usize| if (1..=self.n).contains(&i) { f32::from(self.x[i - 1]) / 32767.0 } else { 0.0 };
        let [a, b, c, d] = [of(i), of(i + 1), of(i + 2), of(i + 3)];
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    }
}

/// A sound that keeps its own course: what is felt, and what is only heard. Both begin with the sound.
#[derive(Clone)]
struct Whole {
    felt: Take,
    heard: Take,
}

/// The high parts of a sound (Hz) that are moved down, each to a frequency of its own (Hz). These have no common fundamental, so that their sum is
/// rough, as metal is, and not a tone. The follower of their level: rise and fall (s).
const PARTS: [([f32; 2], f32); 3] = [([1000.0, 1700.0], 233.0), ([1700.0, 2800.0], 287.0), ([2800.0, 4600.0], 353.0)];
const FOLLOWS: [f32; 2] = [0.0006, 0.004];
/// The deep part (Hz), the share of its differences in level that remains, and the shares of both in what is felt.
const DEEP: [f32; 2] = [90.0, 420.0];
const STEADIER: f32 = 0.5;
const SHARES: [f32; 2] = [0.55, 0.65];
/// What is heard begins at this frequency (Hz). The level of a shot falls by about 6 dB per octave above it, which is reversed by the difference
/// to this share of the sample before.
const HIGH: f32 = 500.0;
const BEFORE_IT: f32 = 0.85;
/// The time in which the highest peak of what is felt becomes [`LOUDEST`] (s): after the blow. A faint sound is not raised by more than the last
/// value.
const LOUDEST_IN: [f32; 2] = [0.014, 0.075];
const LOUDEST: f32 = 0.65;
const RAISED: f32 = 4.0;

fn top(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |top, x| top.max(x.abs()))
}

/// Brings the highest peak of `x` to 1.
fn full(x: &mut [f32]) {
    let top = top(x).max(1e-6);
    x.iter_mut().for_each(|x| *x /= top);
}

/// The sound `x` with its own course.
fn natural(x: &[f32]) -> Whole {
    let band = |[from, to]: [f32; 2]| {
        let mut x = x.to_vec();
        keeps(&mut x, from, true);
        keeps(&mut x, to, false);
        x
    };
    let mut felt = band(DEEP);
    even(&mut felt, STEADIER);
    full(&mut felt);
    felt.iter_mut().for_each(|x| *x *= SHARES[0]);
    let mut metal = vec![0.0f32; x.len()];
    let [rises, falls] = FOLLOWS.map(|s| 1.0 - (-1.0 / (s * FINE)).exp());
    for (n, (part, hz)) in PARTS.into_iter().enumerate() {
        let mut part = band(part);
        full(&mut part);
        let mut level = 0.0f32;
        for (i, (to, x)) in metal.iter_mut().zip(&part).enumerate() {
            let x = x.abs();
            level += (x - level) * if x > level { rises } else { falls };
            *to += level * (TAU * hz * i as f32 / FINE + 2.1 * n as f32).cos();
        }
    }
    full(&mut metal);
    felt.iter_mut().zip(&metal).for_each(|(to, x)| *to += SHARES[1] * x);
    let [from, to] = LOUDEST_IN.map(|s| ((s * FINE) as usize).min(felt.len()));
    let by = (LOUDEST / top(&felt[from..to]).max(1e-6)).min(RAISED * LOUDEST / top(&felt).max(1e-6));
    felt.iter_mut().for_each(|x| *x = (*x * by).clamp(-1.0, 1.0));
    let mut heard = x.to_vec();
    keeps(&mut heard, HIGH, true);
    (1..heard.len()).rev().for_each(|i| heard[i] -= BEFORE_IT * heard[i - 1]);
    even(&mut heard, STEADIER);
    full(&mut heard);
    Whole { felt: Take::of(&felt), heard: Take::of(&heard) }
}

/// The sound of a gun that is not known yet: the crack, and the slide or the bolt that strikes this long after it (s).
fn like(of: Made) -> Vec<f32> {
    let slides = [0.038, 0.044, 0.052][of as usize];
    let mut dice = Dice(0x5851_F42D_4C95_7F2D + of as u64);
    let mut deep: Vec<f32> = (0..LONG).map(|_| 2.0 * dice.roll() - 1.0).collect();
    keeps(&mut deep, 260.0, false);
    full(&mut deep);
    let dies = |t: f32, s: f32| if t < 0.0 { 0.0 } else { (-t / s).exp() };
    (0..LONG).map(|i| {
        let t = i as f32 / FINE;
        deep[i] * dies(t, 0.022) + 0.5 * (2.0 * dice.roll() - 1.0) * (dies(t, 0.004) + 0.7 * dies(t - slides, 0.007) + 0.05 * dies(t, 0.05))
    }).collect()
}

/// The resonances of a gun, excited by a noise.
fn made(of: Made) -> Take {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15 + of as u64);
    let mut all = vec![0.0f32; LONG];
    let mut noise: Vec<f32> = (0..LONG).map(|_| 2.0 * dice.roll() - 1.0).collect();
    noise[0] += 4.0;
    for (i, hz) in RESONANCES[of as usize].iter().enumerate() {
        let (w, r) = (TAU * hz / FINE, (-std::f32::consts::PI * hz / (SHARPNESS * FINE)).exp());
        let mut was = [0.0f32; 2];
        // The higher ones are as strong as the lower ones.
        let by = (1.0 - r) * (1.0 + 0.15 * i as f32);
        for (to, x) in all.iter_mut().zip(&noise) {
            let is = by * x + 2.0 * r * w.cos() * was[0] - r * r * was[1];
            was = [is, was[0]];
            *to += is;
        }
    }
    dense(&mut all);
    all.iter_mut().for_each(|x| *x *= PEAK);
    Take::of(&all)
}

/// A gun, its takes, and the one that the next round has.
struct Known {
    hash: u32,
    takes: Vec<(Take, Whole)>,
    next: usize,
}

/// A ring that sounds, or is to come.
struct One {
    take: Take,
    /// With a sound that keeps its own course: what is heard of it, and the time from its beginning until it is felt, after the blow (s).
    heard: Option<(Take, f32)>,
    ring: Ring,
    /// Next frame of it; negative: frames until it begins. Level in each hand, and pace of the take.
    at: i32,
    loud: [f32; 2],
    pace: f32,
}

impl One {
    /// Its level at this time after its beginning (s), as a share of its highest one.
    fn level(&self, t: f32) -> f32 {
        let left = (self.take.n as f32 / FINE / self.pace - t) / GOES;
        let from = self.heard.as_ref().map_or(0.0, |heard| heard.1);
        ((t - from) / COMES).clamp(0.0, 1.0) * left.clamp(0.0, 1.0) * if t <= self.ring.long { 1.0 } else { (-(t - self.ring.long) / self.ring.dies).exp() }
    }
}

/// All rings, and the sounds of the guns. Used on the audio thread.
pub(super) struct Metals {
    guns: Vec<Known>,
    made: [(Take, Whole); 3],
    /// The gun whose sound is being kept (0: none), its samples, and the sum of the frames of the next one.
    of: u32,
    raw: Vec<f32>,
    sum: (f32, usize),
    /// A sound that becomes a take, step by step: its gun, and the number of steps that are done.
    work: Option<(u32, Vec<f32>, usize, Option<Whole>)>,
    all: [Option<Box<One>>; MOST],
    dice: Dice,
}

impl Metals {
    pub(super) fn new(seed: u64) -> Self {
        Self { guns: Vec::with_capacity(GUNS), made: [Made::Small, Made::Medium, Made::Large].map(|of| (made(of), natural(&like(of)))), of: 0, raw: Vec::with_capacity(LONG), sum: (0.0, 0), work: None, all: [const { None }; MOST], dice: Dice(seed | 1) }
    }

    /// The sound of a round of this gun begins: what follows is kept ([`Metals::learns`]).
    pub(super) fn starts(&mut self, hash: u32) {
        self.ends();
        self.of = hash;
    }

    /// The next frames of the sound of a round. Each call also does one step for the sound that was kept before.
    pub(super) fn learns(&mut self, frames: &[[f32; 2]]) {
        self.works();
        for x in frames {
            if self.of == 0 {
                return;
            }
            self.sum = (self.sum.0 + 0.5 * (x[0] + x[1]), self.sum.1 + 1);
            if self.sum.1 == COARSE {
                self.raw.push(self.sum.0 / COARSE as f32);
                self.sum = (0.0, 0);
                if self.raw.len() == LONG {
                    self.ends();
                }
            }
        }
    }

    /// The sound that has been kept so far is complete. While another one is being processed it is dropped.
    fn ends(&mut self) {
        let hash = std::mem::take(&mut self.of);
        let mut raw = std::mem::replace(&mut self.raw, Vec::with_capacity(LONG));
        self.sum = (0.0, 0);
        let top = raw.iter().fold(0.0f32, |top, x| top.max(x.abs()));
        let Some(from) = raw.iter().position(|x| x.abs() > (BEGINS * top).max(1e-6)) else { return };
        raw.drain(..from.saturating_sub(4));
        if hash != 0 && raw.len() >= SHORTEST && self.work.is_none() {
            self.work = Some((hash, raw, 0, None));
        }
    }

    /// One step of the present work. The last one adds the take to those of the gun.
    fn works(&mut self) {
        let Some((hash, x, done, whole)) = &mut self.work else { return };
        if whole.is_none() {
            *whole = Some(natural(x));
            return;
        }
        if *done < STEPS {
            step(x, *done);
            *done += 1;
            return;
        }
        x.iter_mut().for_each(|x| *x *= PEAK);
        let solid = x.iter().position(|x| x.abs() > SOLID * PEAK).unwrap_or(0).saturating_sub((BEFORE * FINE) as usize);
        let (hash, take) = (*hash, Take::of(&x[solid.min(x.len() - SHORTEST)..]));
        let Some(whole) = self.work.take().and_then(|work| work.3) else { return };
        let i = self.guns.iter().position(|gun| gun.hash == hash).unwrap_or_else(|| {
            if self.guns.len() == GUNS {
                self.guns.remove(0);
            }
            self.guns.push(Known { hash, takes: Vec::with_capacity(TAKES), next: 0 });
            self.guns.len() - 1
        });
        let gun = &mut self.guns[i];
        if gun.takes.len() < TAKES {
            gun.takes.push((take, whole));
        } else if let Some(shortest) = (0..TAKES).filter(|&k| k != gun.next).min_by_key(|&k| gun.takes[k].0.n).filter(|&k| gun.takes[k].0.n <= take.n) {
            // The sound of a round that is followed by another one ends there: the longer ones remain.
            gun.takes[shortest] = (take, whole);
        }
    }

    /// Whether the sound of this gun is known.
    #[cfg(test)]
    pub(super) fn knows(&self, hash: u32) -> bool {
        self.guns.iter().any(|gun| gun.hash == hash)
    }

    /// Schedules a ring that begins `after` frames after the start of the next block. `hash`: the gun whose own sound it has, once that is
    /// known.
    pub(super) fn rings(&mut self, hash: u32, ring: Ring, after: i32, loud: [f32; 2]) {
        self.starts_one(hash, ring, after, loud, None);
    }

    /// The same with the own course of the sound, which begins together with the blow, `after` frames after the start of the next block. It is felt
    /// from `from` on (s after its beginning).
    pub(super) fn sounds(&mut self, hash: u32, ring: Ring, after: i32, from: f32, loud: [f32; 2]) {
        self.starts_one(hash, ring, after, loud, Some(from));
    }

    fn starts_one(&mut self, hash: u32, ring: Ring, after: i32, loud: [f32; 2], whole: Option<f32>) {
        let own = self.guns.iter_mut().find(|gun| gun.hash == hash);
        let one = match own {
            Some(gun) => {
                gun.next = (gun.next + 1) % gun.takes.len();
                &gun.takes[gun.next]
            }
            None => &self.made[ring.made as usize],
        };
        let (take, heard) = match whole {
            Some(from) => (one.1.felt.clone(), Some((one.1.heard.clone(), from))),
            None => (one.0.clone(), None),
        };
        let pace = 1.0 + VARIES * (self.dice.roll() - 0.5);
        // The oldest one makes room.
        let i = self.all.iter().position(Option::is_none).unwrap_or_else(|| (0..MOST).max_by_key(|&i| self.all[i].as_ref().map_or(0, |one| one.at)).unwrap_or(0));
        self.all[i] = Some(Box::new(One { take, heard, ring, at: -after, loud: loud.map(|x| x.clamp(0.0, 1.0)), pace }));
    }

    pub(super) fn plays(&self) -> bool {
        self.all.iter().any(Option::is_some)
    }

    /// Highest level of what rings now, or begins within `frames`.
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.all.iter().flatten().filter(|one| one.at > -frames).fold(0.0, |top, one| top.max(one.loud[0].max(one.loud[1]) * one.level((one.at.max(0) as f32 / RATE).max(COMES + one.heard.as_ref().map_or(0.0, |heard| heard.1)))))
    }

    /// Adds the rings to `block`, multiplied by `by`, in the range that the blow in it leaves free.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], by: f32) {
        for slot in &mut self.all {
            let Some(one) = slot else { continue };
            for to in block.iter_mut() {
                if one.at >= 0 {
                    let t = one.at as f32 / RATE;
                    let level = one.level(t);
                    let x = one.take.at(t * FINE * one.pace) * level;
                    let high = one.heard.as_ref().map_or(0.0, |(take, from)| take.between(t * FINE * one.pace) * if t < *from { WITH } else { HEARD * level });
                    for (to, loud) in to.iter_mut().zip(one.loud) {
                        let room = (1.0 - (*to / by).abs()).clamp(0.0, 1.0);
                        let x = x * loud.min(room);
                        *to += by * (x + (high * loud).clamp(x.abs() - room, room - x.abs()));
                    }
                }
                one.at += 1;
            }
            let t = one.at as f32 / RATE;
            if t > COMES + one.heard.as_ref().map_or(0.0, |heard| heard.1) && one.level(t) < OVER {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt;
    use super::super::studio::tests::heard_only;
    use super::*;

    fn top(of: &[f32]) -> f32 {
        of.iter().copied().fold(f32::MIN, f32::max)
    }

    /// The signal of a ring alone, in the right hand.
    fn alone(metals: &mut Metals, hash: u32, ring: Ring) -> Vec<f32> {
        metals.rings(hash, ring, 2400, [1.0; 2]);
        let mut all = vec![[0.0; 2]; 24_000];
        all.chunks_mut(240).for_each(|block| metals.add(block, 1.0));
        assert!(!metals.plays() && all.iter().all(|x| x[0] == x[1]));
        all.iter().map(|x| x[1]).collect()
    }

    const USUAL: Ring = Ring { made: Made::Medium, long: 0.045, dies: 0.035 };

    /// The ring of each made gun is as dense as an engine that starts, and it is over when the shot says so.
    #[test]
    fn made_metal_is_dense_and_dies_away() {
        for made in [Made::Small, Made::Medium, Made::Large] {
            let all = alone(&mut Metals::new(3), 1, Ring { made, ..USUAL });
            let [fine, over_25, over_100] = [3, 25, 100].map(|ms| top(&felt::levels(&all, ms)));
            let crisp = top(&felt::crisp(&all, 25));
            let db = felt::levels(&all, 3);
            let on = db.iter().filter(|db| **db > 25.0).count();
            println!("{made:?}: {fine:.1} {over_25:.1} {over_100:.1} dB, {crisp:.1} above 110 Hz, above 25 dB for {on} ms, {:.2} % above 450 Hz", 100.0 * heard_only(&all));
            assert!(fine > 41.0 && over_25 > 39.0 && over_100 > 36.0 && crisp > over_25 - 2.5 && heard_only(&all) < 0.01, "{made:?}");
            assert!((90..170).contains(&on) && top(&db[..48]) < 10.0 && top(&db[300..]) < 10.0 && top(&all) <= 1.0, "{made:?}: {on} ms");
        }
    }

    /// A sound with a loud beginning and a faint rest, at this frequency (Hz).
    fn sound(hz: f32, long: f32) -> Vec<[f32; 2]> {
        (0..(long * RATE) as usize).map(|i| i as f32 / RATE).map(|t| [0.03 * (TAU * hz * t).sin() * (0.1 + (-t / 0.008).exp()); 2]).collect()
    }

    /// The blocks in which a kept sound is processed.
    fn done(metals: &mut Metals) {
        (0..=STEPS + 1).for_each(|_| metals.learns(&[]));
    }

    /// The share of a signal at this frequency.
    fn at(x: &[f32], hz: f32) -> f32 {
        let [a, b] = [f32::sin, f32::cos].map(|f| x.iter().enumerate().map(|(i, x)| x * f(TAU * hz * i as f32 / RATE)).sum::<f32>());
        a.hypot(b)
    }

    /// The next round of a gun has the sound of the last one, made even; another gun does not, nor a shot without a gun.
    #[test]
    fn the_sound_of_a_gun_is_kept_for_its_next_round() {
        let mut metals = Metals::new(3);
        assert!(!metals.knows(7));
        metals.starts(7);
        // It is late, and is reported in blocks.
        metals.learns(&[[0.0; 2]; 700]);
        sound(300.0, 0.2).chunks(240).for_each(|part| metals.learns(part));
        assert!(metals.of == 0 && !metals.knows(7), "it takes some blocks");
        done(&mut metals);
        assert!(metals.knows(7) && metals.guns[0].takes[0].0.n > LONG - 200);
        let [own, other, made] = [7, 8, 9].map(|hash| alone(&mut metals, hash, USUAL));
        assert!(at(&own, 300.0) > 3.0 * at(&other, 300.0) && at(&own, 300.0) > 3.0 * at(&made, 300.0));
        let db = felt::levels(&own, 3);
        assert!(top(&db[52..95]) - db[62..95].iter().copied().fold(f32::MAX, f32::min) < 6.0, "it is even: {:?}", &db[50..95]);
    }

    /// Rounds that follow each other quickly leave short takes, which do not replace a longer one; and only the latest guns are kept.
    #[test]
    fn longer_takes_remain_and_old_guns_are_forgotten() {
        let mut metals = Metals::new(3);
        let round = |metals: &mut Metals, hash: u32, long: f32| {
            metals.starts(hash);
            metals.learns(&sound(200.0, long));
            metals.starts(0);
            done(metals);
        };
        (0..3).for_each(|_| round(&mut metals, 7, 0.2));
        (0..5).for_each(|_| round(&mut metals, 7, 0.06));
        assert!(metals.guns[0].takes.len() == TAKES && metals.guns[0].takes.iter().all(|take| take.0.n > LONG - 200));
        round(&mut metals, 8, 0.01);
        assert!(!metals.knows(8), "too short");
        (10..10 + GUNS as u32).for_each(|hash| round(&mut metals, hash, 0.2));
        assert!(!metals.knows(7) && metals.knows(10) && metals.guns.len() == GUNS);
        // Silence, and values that no sound has.
        metals.starts(9);
        metals.learns(&[[0.0; 2]; 9000]);
        done(&mut metals);
        assert!(!metals.knows(9));
    }

    /// The metal takes the range that the blow leaves free.
    #[test]
    fn the_sum_with_a_blow_stays_in_the_range() {
        let mut metals = Metals::new(3);
        metals.rings(1, USUAL, 0, [1.0; 2]);
        let mut all: Vec<[f32; 2]> = (0..9600).map(|i| [(i as f32 * 0.02).sin() * 1.0, -1.0]).collect();
        metals.add(&mut all, 1.0);
        assert!(all.iter().flatten().all(|x| x.abs() <= 1.0) && all.iter().all(|x| x[1] == -1.0));
        assert!(all.iter().enumerate().any(|(i, x)| (x[0] - (i as f32 * 0.02).sin()).abs() > 0.2));
    }
}
