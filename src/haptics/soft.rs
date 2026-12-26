//! What makes the title's haptics soft. Many of its sounds are nearly all above 250 Hz (steps, water, blows, a gun
//! handled): there the actuators are small loudspeakers, which is heard and tickles, but is no push. So what is low
//! stays as it is. Of what is above only how it comes and goes is taken, and that is a push of its own.

/// Frames a second.
const RATE: f32 = 48_000.0;
/// How it is to feel, in the order of the option: up to how many Hz the title's own waves stay. None: all as it is.
const FEELS: [Option<f32>; 4] = [Some(110.0), Some(180.0), Some(350.0), None];
/// How fast what is above may come and go to be followed, Hz.
const COMES: f32 = 90.0;
/// What stays longer than a wave of this is no push any more, Hz.
const STAYS: f32 = 25.0;
/// How strong the push is.
const PUSH: f32 = 1.6;

/// A filter of the second order: its numbers, and what it keeps of each side.
#[derive(Clone, Copy)]
struct Filter {
    b: [f32; 3],
    a: [f32; 2],
    kept: [[f32; 2]; 2],
}

impl Filter {
    /// Through below (or above) so many Hz; `q` 0.707: as flat as can be.
    fn new(hz: f32, q: f32, above: bool) -> Self {
        let (sin, cos) = (std::f32::consts::TAU * hz / RATE).sin_cos();
        let (alpha, all) = (sin / (2.0 * q), 1.0 + sin / (2.0 * q));
        let (outer, middle) = if above { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        Self { b: [outer / all, middle / all, outer / all], a: [-2.0 * cos / all, (1.0 - alpha) / all], kept: [[0.0; 2]; 2] }
    }

    fn step(&mut self, side: usize, x: f32) -> f32 {
        let [one, two] = &mut self.kept[side];
        let y = self.b[0] * x + *one;
        *one = self.b[1] * x - self.a[0] * y + *two;
        *two = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The filters of one feel: two for what stays, two for what is above, how that comes and goes, and what of it is no push.
struct Way {
    low: [Filter; 2],
    high: [Filter; 2],
    comes: Filter,
    stays: [f32; 2],
}

impl Way {
    fn new(hz: f32) -> Self {
        // As flat as can be, both. What stays is not to count as above, too: there a fifth higher.
        let steep = |hz, above| [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, above));
        Self { low: steep(hz, false), high: steep(1.5 * hz, true), comes: Filter::new(COMES, 0.707_107, false), stays: [0.0; 2] }
    }

    fn step(&mut self, side: usize, x: f32) -> f32 {
        let low = self.low.iter_mut().fold(x, |x, f| f.step(side, x));
        let comes = self.comes.step(side, self.high.iter_mut().fold(x, |x, f| f.step(side, x)).abs());
        let stays = &mut self.stays[side];
        *stays += (comes - *stays) * (std::f32::consts::TAU * STAYS / RATE);
        low + PUSH * (comes - *stays)
    }

    /// Next to nothing is slow to reckon with.
    fn rest(&mut self) {
        let clean = |x: &mut f32| if x.abs() < 1e-12 { *x = 0.0 };
        for f in self.low.iter_mut().chain(&mut self.high).chain([&mut self.comes]) {
            f.kept.as_flattened_mut().iter_mut().for_each(clean);
        }
        self.stays.iter_mut().for_each(clean);
    }
}

/// Whether that feel makes them soft at all.
pub(super) fn softens(feel: usize) -> bool {
    FEELS[feel.min(FEELS.len() - 1)].is_some()
}

pub(super) struct Soft {
    feel: usize,
    /// None: all as it is.
    way: Option<Way>,
    /// Nothing is left in it.
    calm: bool,
    /// The feel was changed: it comes in.
    fresh: bool,
}

impl Soft {
    pub(super) fn new(feel: usize) -> Self {
        let feel = feel.min(FEELS.len() - 1);
        Self { feel, way: FEELS[feel].map(Way::new), calm: true, fresh: false }
    }

    /// The title's haptics, as they are to feel now. Another feel than before: out over this block, in over the next one.
    pub(super) fn step(&mut self, block: &mut [[f32; 2]], feel: usize) {
        let feel = feel.min(FEELS.len() - 1);
        let silent = block.iter().flatten().all(|x| *x == 0.0);
        if let Some(way) = &mut self.way && !(silent && self.calm) {
            let mut loudest = 0.0f32;
            for x in block.iter_mut() {
                *x = [way.step(0, x[0]), way.step(1, x[1])];
                loudest = loudest.max(x[0].abs()).max(x[1].abs());
            }
            way.rest();
            self.calm = silent && loudest < 1e-7;
            if self.calm {
                *way = Way::new(FEELS[self.feel].unwrap_or(RATE));
                block.fill([0.0; 2]);
            }
        }
        let n = block.len() as f32;
        if std::mem::take(&mut self.fresh) {
            (1..).zip(block.iter_mut()).for_each(|(i, x)| *x = x.map(|x| x * i as f32 / n));
        }
        if feel != self.feel {
            (1..).zip(block.iter_mut()).for_each(|(i, x)| *x = x.map(|x| x * (1.0 - i as f32 / n)));
            *self = Self { fresh: true, ..Self::new(feel) };
        }
    }

    /// Whether nothing of it is to be cut off: that would make it buzz again.
    pub(super) fn whole(&self) -> bool {
        self.way.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: usize = 3;

    fn felt(of: &[[f32; 2]], n: usize, feel: usize) -> Vec<[f32; 2]> {
        let (mut soft, mut out) = (Soft::new(feel), of.to_vec());
        out.chunks_mut(n).for_each(|block| soft.step(block, feel));
        out
    }

    fn tone(hz: f32, seconds: f32) -> Vec<[f32; 2]> {
        (0..(seconds * RATE) as usize).map(|i| [0.5 * (std::f32::consts::TAU * hz * i as f32 / RATE).sin(); 2]).collect()
    }

    fn peak(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |l, x| l.max(x.abs()))
    }

    /// How much of it is above so many Hz: what a steep filter leaves.
    fn above(of: &[[f32; 2]], hz: f32) -> f32 {
        let mut f = [0.541_196, 1.306_563].map(|q| Filter::new(hz, q, true));
        let (mut high, mut all) = (0.0, 0.0);
        for x in of {
            let y = f.iter_mut().fold(x[0], |x, f| f.step(0, x));
            (high, all) = (high + y * y, all + x[0] * x[0]);
        }
        high / all
    }

    #[test]
    fn what_is_low_stays_and_a_steady_high_tone_goes() {
        for feel in 0..3 {
            assert!((peak(&felt(&tone(50.0, 0.5), 480, feel)[12_000..]) - 0.5).abs() < 0.02, "{feel}");
            assert!(peak(&felt(&tone(1500.0, 0.5), 480, feel)[12_000..]) < 0.02, "{feel}");
        }
        assert_eq!(felt(&tone(1500.0, 0.1), 480, RAW), tone(1500.0, 0.1), "as it is");
    }

    /// A step or a blow as in the in-game recordings: a short burst of noise with almost no low frequencies.
    #[test]
    fn a_hiss_that_comes_and_goes_becomes_a_push() {
        let mut dice = 7u32;
        let hiss: Vec<[f32; 2]> = (0..24_000)
            .map(|i| {
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = (i % 12_000) as f32 / RATE;
                [(dice as f32 / u32::MAX as f32 - 0.5) * (-t / 0.02).exp(); 2]
            })
            .collect();
        let out = felt(&hiss, 480, 1);
        assert!(above(&hiss, 250.0) > 0.9 && above(&out, 250.0) < 0.03, "{} {}", above(&hiss, 250.0), above(&out, 250.0));
        assert!(peak(&out) > 0.08, "{}", peak(&out));
    }

    #[test]
    fn the_blocks_do_not_matter_and_it_ends_in_silence() {
        let of: Vec<[f32; 2]> = tone(70.0, 0.2).into_iter().zip(tone(900.0, 0.2)).map(|(a, b)| [a[0], b[0] * a[0]]).collect();
        let whole = felt(&of, 480, 1);
        for n in [1, 37, 4800] {
            assert!(felt(&of, n, 1).iter().flatten().zip(whole.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5), "{n}");
        }
        let mut soft = Soft::new(1);
        soft.step(&mut of.clone(), 1);
        let last = (0..200).filter(|_| { let mut b = [[0.0; 2]; 480]; soft.step(&mut b, 1); peak(&b) > 0.0 }).count();
        assert!(last < 40 && soft.calm, "{last}");
    }

    #[test]
    fn another_feel_comes_in_softly() {
        let of = tone(60.0, 0.4);
        for (from, to) in [(1, RAW), (RAW, 0), (2, 1)] {
            let (mut soft, mut out) = (Soft::new(from), of.clone());
            for (i, block) in out.chunks_mut(480).enumerate() {
                soft.step(block, if i < 15 { from } else { to });
            }
            let steepest = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
            assert!(steepest < 0.008 && (peak(&out[14_400..]) - 0.5).abs() < 0.02, "{from} {to}: {steepest}");
            assert_eq!(soft.whole(), to != RAW);
        }
    }
}
