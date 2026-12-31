//! Nitrous injection in the grips. src/nitrous.rs reports when it begins and ends.
//!
//! The title sends nothing to the controller for it. Its sound of the injection is rendered instead (flames.rs): a blast, and the
//! flame at the exhaust. If that sound is not found, the exhaust crackles: single pops at irregular intervals, as a continuous signal is
//! perceived as a hum. They come alternately nearer to one hand and to the other, each at the moment and with the level of a pop in the
//! title's sound, if there is one, and become weaker and rarer.

use std::sync::atomic::{AtomicU64, Ordering::{Acquire, Relaxed, Release}};

use super::flames::Flames;
use super::grain::{Grains, Shape::{Crisp, Heavy}, bends};
use super::heard::What;
use super::listen::{Tap, Wants};
use super::rain::{RATE, mix};
use super::LOUDER;

/// What happens to the injection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Does {
    Begins,
    /// After so many ms.
    Ends(u64),
}

// Levels are shares of the range of the actuators at 100 %; the values in dB are above the perception threshold (felt.rs).
/// The pops: frequency (Hz) and level of click and body, and the delay of the body (s).
const POP: [(f32, f32); 2] = [(150.0, 0.42), (104.0, 0.44)];
const LATE: f32 = 0.003;
/// Relative level and shortest interval (s) of the pops at the beginning and after `FADES` seconds.
const FROM: (f32, f32) = (1.0, 0.075);
const TO: (f32, f32) = (0.58, 0.150);
const FADES: f32 = 3.0;
/// Random addition to the interval (s), the first pop after the beginning (s), and the longest wait for a pop of the title's
/// sound, after which one is played without it (s).
const JITTER: f32 = 0.060;
const FIRST: f32 = 0.05;
const WAITS: f32 = 0.050;
/// Time after the title's sound was rendered until a pop is generated in its place (s).
const GONE: f32 = 0.20;
/// Bank and waveforms of the exhaust's pops in the title's sound, the level of a loud one, and the range of the relative
/// level that follows from it.
static EXHAUST: Wants = Wants(&[What::Bank(31)]);
const WAVES: [u16; 2] = [52, 314];
const LOUD: f32 = 0.11;
const RANGE: [f32; 2] = [0.85, 1.20];
/// Random variation of frequency and level, and the position of the pops between the hands.
const UNLIKE: [f32; 2] = [0.12, 0.08];
const SIDES: [f32; 2] = [0.10, 0.35];

/// Events from the title's thread: 1 the beginning, 2 the end.
static EVENTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static COUNT: AtomicU64 = AtomicU64::new(0);

/// Whether the effect is enabled and has an output.
pub(crate) fn wanted() -> bool {
    super::plays() && super::is_new() && crate::settings::haptics_nitro() > 0.0
}

/// Called on the title's thread at the moment of the event.
pub(crate) fn does(what: Does) {
    let n = COUNT.load(Relaxed);
    let event = match what {
        Does::Begins => 1,
        Does::Ends(_) => 2,
    };
    EVENTS[n as usize % EVENTS.len()].store(event, Relaxed);
    COUNT.store(n + 1, Release);
}

/// The current injection: its beginning, the ring position from which the next pop may come, and the hand of the last one.
#[derive(Clone, Copy)]
struct Burns {
    began: u64,
    due: u64,
    side: f32,
}

/// Source of the effect, used on the audio thread.
pub(super) struct Nitrous {
    grains: Grains,
    read: u64,
    burns: Option<Burns>,
    /// The title's sound of the injection, and its pops as they are detected while it is not rendered.
    flames: Flames,
    exhaust: Option<Tap>,
    /// For the log: injections and pops.
    count: [u32; 2],
    log: log::Log,
}

impl Nitrous {
    pub(super) fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), read: COUNT.load(Acquire), burns: None, flames: Flames::new(seed.rotate_left(13)), exhaust: None, count: [0; 2], log: log::Log::default() }
    }

    /// Called before each block of `frames` frames, which starts at the ring position `from`. `strong`: the configured strength, 0
    /// if disabled.
    pub(super) fn turn(&mut self, from: u64, frames: usize, strong: f32) {
        let count = COUNT.load(Acquire);
        if !(strong > 0.0) {
            (self.read, self.burns, self.exhaust) = (count, None, None);
            self.flames.hears(from, frames, 0.0, None);
            return;
        }
        for n in self.read.max(count.saturating_sub(EVENTS.len() as u64))..count {
            let event = EVENTS[n as usize % EVENTS.len()].load(Relaxed);
            self.log.event(event, from);
            self.burns = if event == 1 { self.count[0] += 1; Some(Burns { began: from, due: from + (FIRST * RATE) as u64, side: 1.0 }) } else { None };
        }
        self.read = count;
        self.log.listens(from);
        let halts = crate::nitrous::halts(crate::pedals::ticks());
        self.flames.hears(from, frames, strong, self.burns.filter(|_| !halts).map(|burns| burns.began));
        if let Some(burns) = self.burns.as_mut().filter(|_| self.flames.plays()) {
            burns.due = from + (GONE * RATE) as u64;
        }
        self.crackles(from, frames, strong, halts);
    }

    /// The next pop, if it is due. `halts`: the script has stopped, as in the pause menu; there is none until it goes on.
    fn crackles(&mut self, from: u64, frames: usize, strong: f32, halts: bool) {
        let Some(burns) = self.burns else { return self.exhaust = None };
        let heard = self.exhaust.get_or_insert_with(|| Tap::new(&EXHAUST)).filter(|v| !v.already && WAVES.contains(&v.wave)).map(|v| v.loud()).reduce(f32::max);
        let late = burns.due + (WAITS * RATE) as u64;
        if halts || from + (frames as u64) <= burns.due || heard.is_none() && from < late {
            return;
        }
        let faded = ((from.saturating_sub(burns.began)) as f32 / RATE / FADES).min(1.0);
        let level = mix([FROM.0, TO.0], faded) * heard.map_or(0.85, |loud| (loud / LOUD).clamp(RANGE[0], RANGE[1]));
        self.count[1] += 1;
        let g = &mut self.grains;
        let level = level * strong * g.unlike(UNLIKE[1]);
        let pitch = g.unlike(UNLIKE[0]);
        let [click, body] = POP.map(|(hz, loud)| (hz * pitch, loud * level));
        let side = -burns.side.signum() * mix(SIDES, g.dice.roll());
        g.strike(0.0, (click.0, Crisp, click.1), (body.0, Heavy, body.1), LATE, side);
        let next = mix([FROM.1, TO.1], faded) + JITTER * g.dice.roll();
        self.burns = Some(Burns { due: from + (next * RATE) as u64, side, ..burns });
    }

    /// Adds the effect to a piece of the block, limited to the range of the actuators, and returns its level in the near future
    /// (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let loud = self.grains.soon(super::order::AHEAD).min(1.0) / LOUDER;
        if loud > 0.0 || !self.grains.rests() {
            for piece in to.chunks_mut(PIECE) {
                let mut own = [[0.0f32; 2]; PIECE];
                self.grains.add(&mut own[..piece.len()], 1.0);
                piece.iter_mut().zip(own).for_each(|(to, x)| *to = [0, 1].map(|i| to[i] + bends(x[i]) / LOUDER));
            }
        } else {
            self.grains.add(to, 1.0);
        }
        self.flames.add(to);
        loud.max(self.flames.loud())
    }

    /// Text for the log about the time since the last call. None: there was nothing.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([injections, pops], [blasts, heard]) = (std::mem::take(&mut self.count), self.flames.told());
        (injections > 0).then(|| format!("nitrous: {injections} injections, {pops} pops of the exhaust; as they sound: {blasts} blasts, {heard} pops"))
    }
}
/// Frames processed at once.
const PIECE: usize = 128;

/// Diagnostic builds: the voices of the title that begin together with an injection, or at its end.
mod log {
    use super::super::listen::{Begun, Tap};
    use super::super::measure::ON;

    /// Range around the event in which a voice is listed (frames: 100 ms before to 300 ms after it), the number of voices per line, the
    /// level below which a voice is not listed, and the number of lines.
    const RANGE: [u64; 2] = [4800, 14_400];
    const LISTED: usize = 8;
    const FAINT: f32 = 0.01;
    const LINES: u32 = 60;

    #[derive(Default)]
    pub(super) struct Log {
        tap: Option<Tap>,
        voices: Vec<Begun>,
        event: Option<(u64, u64)>,
        lines: u32,
    }

    impl Log {
        pub(super) fn event(&mut self, event: u64, at: u64) {
            if ON && self.lines < LINES {
                self.tells();
                self.event = Some((event, at));
            }
        }

        pub(super) fn listens(&mut self, now: u64) {
            if !ON || self.lines >= LINES {
                self.tap = None;
                return;
            }
            self.voices.extend(self.tap.get_or_insert_with(Tap::all).filter(|v| !v.already));
            if self.event.is_some_and(|(_, at)| now > at + RANGE[1]) {
                self.tells();
            }
            let from = self.event.map_or(now, |(_, at)| at).saturating_sub(RANGE[0]);
            self.voices.retain(|v| v.at >= from);
        }

        fn tells(&mut self) {
            let Some((event, at)) = self.event.take() else { return };
            self.lines += 1;
            let mut near: Vec<_> = self.voices.iter().filter(|v| v.at + RANGE[0] >= at && v.loud() > FAINT).collect();
            near.sort_by(|a, b| b.loud().total_cmp(&a.loud()));
            let near: Vec<_> = near.iter().take(LISTED).map(|v| format!("{:+} ms {v}", (v.at as i64 - at as i64) / 48)).collect();
            let what = ["beginning", "end"][event.clamp(1, 2) as usize - 1];
            tracing::info!("nitrous: {what}: voices: {}", if near.is_empty() { "none".into() } else { near.join("; ") });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, RING, felt, tests::one};
    use super::*;

    /// The effect (at 100%, as at the actuators) of events at given times (s), over so many seconds.
    fn plays(seed: u64, events: &[(f32, Does)], seconds: f32, strong: f32) -> (Vec<[f32; 2]>, Nitrous) {
        let (mut nitrous, mut all) = (Nitrous::new(seed), vec![]);
        for n in 0..(seconds * RATE) as usize / FRAME {
            events.iter().filter(|e| (e.0 * RATE) as usize / FRAME == n).for_each(|e| does(e.1));
            let mut block = [[0.0; 2]; FRAME];
            nitrous.turn(RING.got(), FRAME, strong);
            nitrous.add(&mut block);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            all.extend(block.map(|x| x.map(|x| x * LOUDER)));
        }
        (all, nitrous)
    }

    fn hand(of: &[[f32; 2]], from: f32, to: f32, i: usize) -> Vec<f32> {
        of[(from * RATE) as usize..((to * RATE) as usize).min(of.len())].iter().map(|x| x[i]).collect()
    }

    /// Start (s) and length (s) of each separate event: output after at least 40 ms of silence.
    fn events(of: &[[f32; 2]]) -> Vec<(f32, f32)> {
        let (mut all, mut last) = (vec![], None::<(usize, usize)>);
        for i in (0..of.len()).filter(|&i| of[i][0].abs().max(of[i][1].abs()) > 0.004) {
            match &mut last {
                Some((_, end)) if i - *end < 1920 => *end = i,
                _ => {
                    all.extend(last);
                    last = Some((i, i));
                }
            }
        }
        all.extend(last);
        all.into_iter().map(|(from, to)| (from as f32 / RATE, (to - from) as f32 / RATE)).collect()
    }

    const LASTS: Does = Does::Ends(3000);

    #[test]
    fn the_exhaust_crackles() {
        let _one = one();
        for seed in 1..20 {
            let (of, mut nitrous) = plays(seed * 7919, &[(0.2, Does::Begins), (3.2, LASTS)], 3.6, 1.0);
            let level = |from: f32, to: f32| [0, 1].map(|i| felt::over(&hand(&of, from, to, i)));
            // The pops: strong ones, weaker towards the end, and separate from each other.
            let [first, last] = [level(0.20, 0.80), level(2.5, 3.1)].map(|l| l[0].max(l[1]));
            assert!(first > 34.0 && last > 29.0 && last < first - 1.5, "{first} {last}");
            let pops = nitrous.count[1];
            assert!((15..30).contains(&pops), "{pops}");
            // Nothing else: no event before the first pop, and none for the end.
            assert!(hand(&of, 0.0, 0.24, 0).iter().chain(&hand(&of, 3.3, 3.6, 0)).all(|x| x.abs() < 0.004));
            assert_eq!(nitrous.told(), Some(format!("nitrous: 1 injections, {pops} pops of the exhaust; as they sound: 0 blasts, 0 pops")));
            assert_eq!(nitrous.told(), None);
        }
    }

    /// After the end there are no more pops, and an injection that is shorter than the time to the first pop has none.
    #[test]
    fn the_end_stops_the_pops() {
        let _one = one();
        for seed in 1..20 {
            let (of, _) = plays(seed * 104_729, &[(0.2, Does::Begins), (0.24, Does::Ends(40))], 3.0, 1.0);
            assert_eq!(events(&of).len(), 0);
        }
    }

    /// There are no pops while the script stands still, nor after an injection whose end was not observed, although the
    /// title's sound can no longer end them.
    #[test]
    fn the_pops_stop_with_the_script() {
        let _one = one();
        let mut nitrous = Nitrous::new(3);
        does(Does::Begins);
        nitrous.turn(0, FRAME, 1.0);
        let mut pops = |halts: bool| {
            let had = nitrous.count[1];
            (0..400).for_each(|n| nitrous.crackles(n * FRAME as u64, FRAME, 1.0, halts));
            nitrous.count[1] - had
        };
        assert_eq!((pops(true), pops(false) > 4), (0, true));
        let (of, nitrous) = plays(7, &[(0.2, Does::Begins), (0.24, Does::Ends(0))], 2.0, 1.0);
        assert!(events(&of).is_empty() && nitrous.burns.is_none() && nitrous.exhaust.is_none());
    }

    /// Each pop comes with one of the title's, and a louder one is stronger.
    #[test]
    fn the_pops_follow_the_titles_sound() {
        let _one = one();
        let top = [0.05f32, 0.14].map(|loud| {
            let mut nitrous = Nitrous::new(11);
            does(Does::Begins);
            let mut top = 0.0f32;
            for n in 0..(1.0 * RATE) as usize / FRAME {
                let mut block = [[0.0; 2]; FRAME];
                nitrous.turn(RING.got(), FRAME, 1.0);
                nitrous.add(&mut block);
                if n * FRAME > 7200 {
                    top = block.iter().flatten().fold(top, |t, x| t.max(x.abs() * LOUDER));
                }
                super::super::listen::heard_in_tests(930, What::Bank(31), 0, 0.01, RING.got());
                if n % 6 == 0 {
                    super::super::listen::heard_in_tests(900 + (n / 6 % 8) as u16, What::Bank(31), [52, 314][(n / 6 + n / 48) % 2], loud, RING.got());
                }
                super::super::listen::frame();
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            }
            println!("{loud}: {top:.2}, {} pops", nitrous.count[1]);
            assert!((6..14).contains(&nitrous.count[1]));
            top
        });
        assert!(top[1] > 1.05 * top[0], "{top:?}");
    }

    #[test]
    fn the_configured_strength_applies() {
        let _one = one();
        let top = |strong: f32| plays(5, &[(0.1, Does::Begins)], 0.24, strong).0.iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let [off, half, whole, most] = [0.0, 0.5, 1.0, 3.0].map(top);
        println!("{off:.2} {half:.2} {whole:.2} {most:.2}");
        assert!(off == 0.0 && (half / whole - 0.5).abs() < 0.03 && (0.25..0.5).contains(&whole) && most > 0.85 && most <= 1.0, "{off} {half} {whole} {most}");
    }
}
