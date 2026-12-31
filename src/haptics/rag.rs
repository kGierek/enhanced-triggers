//! Whether the rag of a molotov cocktail in the player's hand burns, for the light bar (src/light.rs). The title does not
//! report this. It is detected from the title's sounds, which are available only while the haptics play, with any feel.
//!
//! The title lights the rag when the player aims or begins to throw, not when the bottle is taken. It plays its haptic click
//! for guns then, and in the same frame of its mixer an ignition. The same click without an ignition belongs to taking the
//! bottle. Shortly after the ignition the sound of a flame begins, which is assumed to last for as long as the rag burns.
//!
//! The flame ends when the bottle is no longer in the hand, or when its sound has ended although the player does not aim.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::*};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use super::clicks::{ITS_OWN, MOLOTOV, RAG, TAKEN};
use super::heard::{Reader, What};
use super::listen::{Begun, Tap, Wants};
use super::rain::RATE;
use super::{FRAME, RING, measure};
use crate::vh::Api;

/// Sound banks of the title: single sounds of a fire, among them the ignition of a rag; and flames, with the waveform of the
/// flame of a rag.
const SPARKS: u32 = 442;
const FLAMES: u32 = 223;
const FLAME: u16 = 65;
static FIRES: Wants = Wants(&[What::Bank(SPARKS), What::Bank(FLAMES)]);

// Times in samples (48 kHz).
/// Maximum distance between the click and its ignition.
const SAME: u64 = 2 * FRAME as u64;
/// Maximum time from the click to the beginning of the flame's sound (measured: 133 to 149 ms).
const FOLLOWS: u64 = 19_200;
/// Time without that sound after which the rag is out.
const SILENT: u64 = 14_400;

/// Position of L2 or R2 (0 to 255) from which on the player aims or throws.
const PULLED: u8 = 60;
/// Duration of the fade-out of the light (ms).
const FADES: u64 = 250;

/// The rag burns now; beginning and end of the last flame (ms), and its number.
static BURNS: AtomicBool = AtomicBool::new(false);
static BEGAN: AtomicU64 = AtomicU64::new(0);
static ENDED: AtomicU64 = AtomicU64::new(0);
static NUMBER: AtomicU8 = AtomicU8::new(0);

fn ticks() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// Diagnostic builds: a limited number of log lines.
fn says(line: impl FnOnce() -> String) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if measure::ON && SAID.fetch_add(1, Relaxed) < 80 {
        tracing::info!("rag: {}", line());
    }
}

/// The rag catches fire in `after` seconds.
fn lights(after: f32) {
    NUMBER.fetch_add(1, Relaxed);
    BEGAN.store(ticks() + (after.max(0.0) * 1000.0) as u64, Relaxed);
    BURNS.store(true, Release);
}

fn goes_out(why: &str) {
    if BURNS.swap(false, AcqRel) {
        ENDED.store(ticks(), Relaxed);
        says(|| format!("out after {} ms: {why}", ticks().saturating_sub(BEGAN.load(Relaxed))));
    }
}

/// For the light bar: number of the flame, time since the rag caught fire (ms), and progress of the fade-out after the end
/// of the flame, in tenths. None: there is no flame.
pub(crate) fn flame() -> Option<(u8, u64, u8)> {
    if BURNS.load(Acquire) && crate::title::gun().0 != MOLOTOV {
        goes_out("the bottle has left the hand");
    }
    let ended = (!BURNS.load(Acquire)).then(|| ENDED.load(Relaxed));
    shown(ticks(), BEGAN.load(Relaxed), ended).map(|(ms, over)| (NUMBER.load(Relaxed), ms, over))
}

/// Time since `began` and progress of the fade-out, at the time `at`. `ended`: None while it burns. At the end the fade-out is
/// complete for a moment (10), so that no rest of the light remains until the next change of the light bar.
fn shown(at: u64, began: u64, ended: Option<u64>) -> Option<(u64, u8)> {
    let over = ended.map_or(0, |ended| 10 * at.saturating_sub(ended) / FADES);
    let ms = at.checked_sub(began).filter(|_| began != 0)?;
    (over <= 10).then_some((ms, over as u8))
}

/// Tests only: the bottle is in the hand, and its rag was lit `ms` ago.
#[cfg(test)]
pub(crate) fn lit(ms: u64) {
    crate::title::as_if(false, (MOLOTOV, 0), [None; 2]);
    lights(0.0);
    BEGAN.store(ticks() - ms, Relaxed);
}

/// Called by the script in each frame: the flame ends when the player dies and when a save is loaded.
pub(crate) fn poll(api: &Api) {
    use crate::{ammo::PLAYER_PED_ID, watch::IS_DEAD};
    if !BURNS.load(Acquire) {
        return;
    }
    if crate::watch::loading(api) {
        return goes_out("a save is loaded");
    }
    if api.has(PLAYER_PED_ID) && api.has(IS_DEAD) && api.ask(IS_DEAD, &api.ask(PLAYER_PED_ID, &[]))[0] & 0xFF == 1 {
        goes_out("the player is dead");
    }
}

/// A bottle in the hand. Positions in the ring (samples).
struct Held {
    taken: u64,
    pad: Reader,
    fires: Tap,
    /// The title's last click, unless it has been evaluated already, and the last ignition.
    click: Option<u64>,
    spark: Option<u64>,
    /// The click with which the rag was lit; and the sound of the flame, with the position at which it was last active.
    lit: Option<u64>,
    flame: Option<(Begun, u64)>,
    /// Since when L2 and R2 have been pulled.
    pulled: [Option<u64>; 2],
}

impl Held {
    fn new(taken: u64) -> Self {
        Self { taken, pad: Reader::new(), fires: Tap::new(&FIRES), click: None, spark: None, lit: None, flame: None, pulled: [None; 2] }
    }

    fn hears(&mut self, got: u64, pulls: [u8; 2]) {
        for (since, pull) in self.pulled.iter_mut().zip(pulls) {
            *since = (pull >= PULLED).then(|| since.unwrap_or(got));
        }
        self.click = self.pad.by_ref().filter(|b| b.what == What::Piece(ITS_OWN[0])).last().map(|b| b.at).or(self.click);
        for b in self.fires.by_ref().filter(|b| !b.already) {
            if b.what == What::Bank(SPARKS) {
                // The ignition is not among the sounds for the controller.
                self.spark = if b.pad { self.spark } else { Some(b.at) };
            } else if b.wave == FLAME && self.flame.is_none() && self.lit.and_then(|lit| b.at.checked_sub(lit)).is_some_and(|after| after < FOLLOWS) {
                self.flame = Some((b, b.at));
            }
        }
        // In the first second, only a click with an ignition counts, as the other one belongs to taking the bottle.
        let sparks = |click: u64| self.spark.is_some_and(|spark| spark.abs_diff(click) <= SAME);
        if let Some(click) = self.click.filter(|&click| click >= self.taken + TAKEN || sparks(click)) {
            let (after, ignites) = (|from: u64| got.saturating_sub(from) as f32 / RATE, sparks(click));
            if !BURNS.load(Acquire) {
                lights(RAG - after(click));
                (self.lit, self.flame) = (Some(click), None);
                says(|| {
                    let [l2, r2] = self.pulled.map(|since| since.map_or("not pulled".into(), |since| format!("pulled for {:.2} s", after(since))));
                    format!("lit {:.2} s after the bottle was taken, {} an ignition; L2 {l2}, R2 {r2}", after(self.taken), if ignites { "with" } else { "without" })
                });
            }
            self.click = None;
        }
        if let Some((sound, heard)) = &mut self.flame {
            if !sound.over() {
                *heard = got;
            } else if got.saturating_sub(*heard) > SILENT && pulls.iter().all(|p| *p < PULLED) {
                goes_out("its sound has ended");
                (self.lit, self.flame) = (None, None);
            }
        }
    }
}

/// Runs on the sound thread, for each block.
pub(super) struct Rag(Option<Held>);

impl Rag {
    pub(super) fn new() -> Self {
        Self(None)
    }

    /// `on`: the light bar shows the flame. `pulls`: how far L2 and R2 are pulled.
    pub(super) fn hears(&mut self, on: bool, pulls: [u8; 2]) {
        let got = RING.got();
        // In a vehicle the sound of the lighter's click is also that of a joint of the road.
        if on && crate::title::gun().0 == MOLOTOV && !crate::title::driving() {
            return self.0.get_or_insert_with(|| Held::new(got)).hears(got, pulls);
        }
        if let Some(Held { lit: Some(lit), flame, .. }) = self.0.take() {
            let ms = |from: u64, to: u64| to.saturating_sub(from) / 48;
            says(|| match flame {
                Some((sound, heard)) => format!("its sound began {} ms after the click and was last active {} ms before the bottle left the hand", ms(lit, sound.at), ms(heard, got)),
                None => "without a sound of its flame".into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{heard, kinds::Kind::Other, listen, tests::one};
    use super::*;

    const CLICK: What = What::Piece(ITS_OWN[0]);
    const FREE: [u8; 2] = [0, 31];
    const PULLS: [u8; 2] = [0, 255];

    /// The mixer and the detector, with the bottle in the hand from the beginning. Sources: 1 the controller's sounds, 2 a
    /// single sound of a fire, 3 a flame, 4 a sound that is always there.
    struct Game {
        rag: Rag,
        pulls: [u8; 2],
    }

    impl Game {
        fn new() -> Self {
            crate::title::as_if(false, (MOLOTOV, 0), [None; 2]);
            goes_out("");
            [&BEGAN, &ENDED].iter().for_each(|t| t.store(0, Relaxed));
            let mut game = Self { rag: Rag::new(), pulls: FREE };
            game.runs(4, &[]);
            game
        }

        /// `frames` frames of the mixer with these voices: source, sound, waveform; and one block after each frame.
        fn runs(&mut self, frames: usize, voices: &[(u16, What, u32)]) {
            for _ in 0..frames {
                let at = RING.got();
                listen::heard_in_tests(4, What::Bank(9), 0, 0.1, at);
                for &(id, what, wave) in voices {
                    if id == 1 {
                        heard::plays(id, what, wave, [0.06; 2], at, || (Other, 455.0));
                    } else {
                        listen::heard_in_tests(id, what, wave, 0.02, at);
                    }
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                listen::frame();
                self.rag.hears(true, self.pulls);
            }
        }

        /// The lighter, as the title plays it: the click with the ignition, and the flame 28 frames later.
        fn lights(&mut self) {
            self.runs(20, &[(1, CLICK, 0), (2, What::Bank(SPARKS), 21)]);
            self.runs(8, &[]);
            self.runs(4, &[(3, What::Bank(FLAMES), u32::from(FLAME))]);
        }
    }

    fn burns() -> bool {
        BURNS.load(Relaxed)
    }

    /// Frames of the mixer in `ms`.
    fn frames(ms: usize) -> usize {
        ms * 48 / FRAME
    }

    #[test]
    fn the_rag_burns_from_the_lighter_on_until_the_bottle_leaves_the_hand() {
        let _one = one();
        let mut game = Game::new();
        // The click of taking the bottle, 0.43 s after it is in the hand; then the bottle is only held.
        game.runs(frames(430), &[]);
        game.runs(20, &[(1, CLICK, 0)]);
        game.runs(frames(25_000), &[]);
        assert!(!burns() && flame().is_none(), "held, but not lit");
        game.pulls = PULLS;
        game.lights();
        assert!(burns());
        // The time at which the rag catches fire: 0.1 s after the first sample of the click.
        assert!(BEGAN.load(Relaxed).abs_diff(ticks() + 100) < 60);
        BEGAN.store(ticks() - 700, Relaxed);
        let (n, ms, over) = flame().unwrap();
        assert!((690..900).contains(&ms) && over == 0);
        // The arm swings: the sound goes on, R2 is released, the bottle is still in the hand.
        game.pulls = FREE;
        game.runs(frames(600), &[(3, What::Bank(FLAMES), u32::from(FLAME))]);
        assert!(burns() && flame().is_some());
        // Thrown: the light fades out from the next report on.
        crate::title::as_if(false, (0, 0), [None; 2]);
        let (m, _, over) = flame().unwrap();
        assert!(!burns() && m == n && over <= 2);
        ENDED.store(ticks() - FADES - 25, Relaxed);
        assert!(flame().is_none());
        // The next bottle is not lit before the lighter is heard again, and has a flame of its own.
        crate::title::as_if(false, (MOLOTOV, 0), [None; 2]);
        game.rag.hears(false, FREE);
        game.runs(frames(2000), &[]);
        assert!(!burns() && flame().is_none());
        game.lights();
        assert!(burns() && NUMBER.load(Relaxed) == n.wrapping_add(1));
        goes_out("");
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// Lit within the first second: the ignition distinguishes it from taking the bottle. Fires nearby have no such click.
    #[test]
    fn an_ignition_distinguishes_an_early_lighter_from_taking_the_bottle() {
        let _one = one();
        let mut game = Game::new();
        game.runs(frames(100), &[(2, What::Bank(SPARKS), 4), (3, What::Bank(FLAMES), u32::from(FLAME))]);
        game.runs(frames(300), &[]);
        game.runs(4, &[(1, CLICK, 0)]);
        assert!(!burns(), "a click without an ignition");
        game.runs(20, &[]);
        game.runs(1, &[(2, What::Bank(SPARKS), 8)]);
        assert!(!burns(), "an ignition 0.1 s after a click");
        game.runs(20, &[]);
        game.lights();
        assert!(burns(), "both in one frame, 0.7 s after the bottle was taken");
        goes_out("");
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// The throw is cancelled and the bottle stays in the hand: the rag is out when its sound ends, but not while L2 or R2 is
    /// pulled, and not if no such sound has been found. Then only the end of the bottle in the hand counts.
    #[test]
    fn without_its_sound_the_rag_burns_only_while_aiming() {
        let _one = one();
        for (pulls, sound, still) in [(FREE, true, false), (PULLS, true, true), ([200, 0], true, true), (FREE, false, true)] {
            let mut game = Game::new();
            game.runs(frames(1500), &[]);
            game.pulls = PULLS;
            if sound {
                game.lights();
            } else {
                game.runs(20, &[(1, CLICK, 0), (2, What::Bank(SPARKS), 21)]);
            }
            game.pulls = pulls;
            game.runs(frames(200), &[]);
            assert!(burns(), "{pulls:?} {sound}: a short gap");
            game.runs(frames(300), &[]);
            assert_eq!(burns(), still, "{pulls:?} {sound}");
            // Lit again.
            game.runs(frames(500), &[]);
            goes_out("");
            game.lights();
            assert!(burns());
            goes_out("");
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// The option is off, or another weapon is in the hand.
    #[test]
    fn nothing_else_is_a_burning_rag() {
        let _one = one();
        let mut game = Game::new();
        game.runs(frames(1500), &[]);
        for hash in [0, 0x82AC_E2D4] {
            crate::title::as_if(false, (hash, 0), [None; 2]);
            game.lights();
            assert!(!burns(), "{hash:#x}");
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    #[test]
    fn the_light_fades_out_in_a_quarter_of_a_second() {
        assert_eq!((shown(5000, 0, None), shown(900, 1000, None), shown(1000, 1000, None), shown(1400, 1000, None)), (None, None, Some((0, 0)), Some((400, 0))));
        let after = |ms: u64| shown(2000 + ms, 1000, Some(2000));
        assert_eq!([0, 25, 125, 249, 250, 275, 9000].map(after), [Some((1000, 0)), Some((1025, 1)), Some((1125, 5)), Some((1249, 9)), Some((1250, 10)), None, None]);
        assert_eq!(shown(1010, 1100, Some(1000)), None, "thrown before it caught fire");
    }
}
