//! The clicks in the title's sounds of a scroll or of a zoom ring, each at the time at which it is heard.
//!
//! Such a sound begins with a faint rustle, and its click follows 15 to 60 ms later, depending on the wave and on the pitch at which it
//! is played. A haptic click at the beginning of the sound would be an echo ahead of it. The samples are known before they are mixed
//! (ahead.rs): the click is in the loudest of the windows of 1.33 ms, if that stands out from the others.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::ahead::{self, Reader, Told};
use super::heard::What;
use super::scenes;

/// Who needs the clicks of a bank: the map of the pause menu (map.rs), and the scope of a gun (small.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(super) enum For {
    Map,
    Scope,
}
/// The bank whose sounds are analysed for each of them (0: none).
static BANKS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

pub(super) fn listens() -> bool {
    BANKS.iter().any(|bank| bank.load(Relaxed) != 0)
}

/// For ahead.rs: whether the windows of this sound are needed.
pub(super) fn wants(what: What) -> bool {
    matches!(what, What::Bank(n) if n != 0 && BANKS.iter().any(|bank| bank.load(Relaxed) == n))
}

/// Number of sounds that are followed at once.
const SOUNDS: usize = 12;
/// A window is a click if its peak is this many times the mean peak of all windows of the sound. Clicks have 3.3 to 11, noise up to 2.5.
const STANDS: f32 = 3.0;
/// Number of windows after it that have to be known, so that it is certain that the sound does not become louder still.
const AFTER: f64 = 4.0;
/// A click that is found later than this after its time (frames) is left out.
const LATEST: f64 = 1440.0;

/// A wave with a click, and the earliest time of the click (ms after the beginning of the sound). The first part of a sound may contain
/// a fainter one, and only 20 ms of it are known when it begins.
pub(super) type Wave = (u16, u16);

/// What is known of a sound: its source, the number of this sound there, and its wave; the peak of its loudest window, the time of that
/// (frames of the ring), and the sum and the number of the peaks of all windows; the end of the last one; and whether its click has been
/// found or left out.
#[derive(Clone, Copy, Default)]
struct Sound {
    id: u16,
    run: u16,
    wave: u16,
    top: f32,
    at: f64,
    sum: f32,
    many: u32,
    until: f64,
    done: bool,
}

/// A click: the wave of its sound, in how many frames after the start of the block it is due, and its peak level in the title's mix.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Click {
    pub(super) wave: u16,
    pub(super) after: u64,
    pub(super) loud: f32,
}

pub(super) struct Ticks {
    of: For,
    told: Reader,
    sounds: [Sound; SOUNDS],
    /// The slot that is reused next.
    next: usize,
}

impl Ticks {
    pub(super) fn new(of: For) -> Self {
        BANKS[of as usize].store(0, Relaxed);
        Self { of, told: Reader::new(), sounds: [Sound { done: true, ..Sound::default() }; SOUNDS], next: 0 }
    }

    /// Called before each block of `frames`, whose first one is the frame `from` of the ring. `bank`: whose sounds are analysed (None:
    /// not needed now); `waves`: those with a click. Passes on each click that is due in this block.
    pub(super) fn hears(&mut self, bank: Option<u32>, waves: &[Wave], from: u64, frames: usize, mut each: impl FnMut(Click)) {
        if BANKS[self.of as usize].swap(bank.unwrap_or(0), Relaxed) != bank.unwrap_or(0) {
            (self.told, self.sounds) = (Reader::new(), [Sound { done: true, ..Sound::default() }; SOUNDS]);
        }
        let Some(bank) = bank else { return };
        while let Some(told) = self.told.next() {
            if told.what == What::Bank(bank) && told.began != 0 && let Some((_, ms)) = waves.iter().find(|(wave, _)| *wave == told.wave) {
                self.takes(&told, (told.began + 48 * u64::from(*ms)) as f64);
            }
        }
        let from = (from + scenes::sooner()) as f64;
        for sound in self.sounds.iter_mut().filter(|s| !s.done && s.top > 0.0 && s.at < from + frames as f64) {
            let found = sound.top * sound.many as f32 >= STANDS * sound.sum;
            if !found && sound.at > from - LATEST || sound.until < sound.at + AFTER * f64::from(ahead::LOOK as u32) {
                // What follows it is not known yet.
                continue;
            }
            sound.done = true;
            // A sound that has been stopped before its click is silent then.
            let gain = ahead::gains(sound.id, sound.run, sound.at as u64).map_or(0.0, |gains| gains[0].max(gains[1]));
            if found && gain > 0.0 && sound.at > from - LATEST {
                each(Click { wave: sound.wave, after: (sound.at - from).max(0.0) as u64, loud: gain * sound.top });
            }
        }
    }

    /// Further windows of a sound, whose click is not before the time `earliest` (frames of the ring).
    fn takes(&mut self, told: &Told, earliest: f64) {
        let known = self.sounds.iter().position(|s| s.many > 0 && (s.id, s.run) == (told.id, told.run));
        let i = known.unwrap_or_else(|| {
            let i = (self.next..self.next + SOUNDS).map(|i| i % SOUNDS).find(|&i| self.sounds[i].done).unwrap_or(self.next % SOUNDS);
            (self.sounds[i], self.next) = (Sound { id: told.id, run: told.run, wave: told.wave, ..Sound::default() }, i + 1);
            i
        });
        let (sound, step) = (&mut self.sounds[i], f64::from(told.step));
        for (n, look) in told.looks[..told.n.min(told.looks.len())].iter().enumerate() {
            let at = told.at as f64 + n as f64 * step;
            if look.top > sound.top && at >= earliest {
                // The peak is somewhere in the window.
                (sound.top, sound.at) = (look.top, at + 0.5 * step);
            }
            (sound.sum, sound.many, sound.until) = (sound.sum + look.top, sound.many + 1, at + step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::rain::RATE;
    use super::super::{FRAME, RING, latency};
    use super::*;

    const BANK: u32 = 425;
    /// The wave of a [`Player`].
    const WAVE: u16 = 9;

    /// A faint rustle of `long` ms, with a click of 2 ms at each of these times (ms) and with these levels.
    fn rustle(long: f32, clicks: &[(f32, f32)]) -> Vec<f32> {
        let mut dice = 7u32;
        (0..(long * RATE / 1000.0) as usize)
            .map(|i| {
                dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let (t, noise) = (1000.0 * i as f32 / RATE, (dice >> 16) as f32 / 32768.0 - 1.0);
                0.01 * noise + clicks.iter().map(|(at, loud)| if (0.0..2.0).contains(&(t - at)) { loud * noise.signum() } else { 0.0 }).sum::<f32>()
            })
            .collect()
    }

    /// Plays these sounds, each from its time on (ms) and with this gain, and up to the third value (ms, after its beginning). Returns
    /// the time of each click that is found, how long after the start of its block it is due (ms), and its level.
    fn finds(delay: f32, waves: &[Wave], sounds: &[(f32, f32, f32, Vec<f32>)], bank: u32) -> Vec<(f32, f32, f32)> {
        let _title = title();
        latency::reset(delay);
        let mut ticks = Ticks::new(For::Scope);
        ticks.hears(Some(BANK), waves, RING.got(), 0, |_| ());
        for _ in 0..3 {
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        }
        let mut players: Vec<_> = sounds.iter().enumerate().map(|(i, (at, gain, until, wave))| (*at, *gain, *until, Player::one(40 + i as u16, What::Bank(bank), wave.clone()))).collect();
        let (began, mut fed, mut found) = (RING.got(), RING.got(), Vec::new());
        while RING.got() < began + 48 * 400 {
            let now = (RING.got() - began) as f32 / 48.0;
            for (at, gain, until, player) in &mut players {
                if now >= *at && now < *at + *until {
                    player.frame([*gain, 0.5 * *gain]);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 240 + 480 <= RING.got() {
                let heard = fed + scenes::sooner();
                ticks.hears(Some(BANK), waves, fed, 240, |click| found.push(((heard + click.after - began) as f32 / 48.0, click.after as f32 / 48.0, click.loud)));
                fed += 240;
            }
        }
        ticks.hears(None, waves, fed, 0, |_| ());
        assert!(!listens());
        ahead::frame([0; 3], true);
        latency::reset(0.0);
        found
    }

    #[test]
    fn the_click_of_a_sound_is_found_at_its_time() {
        for delay in [20.0, 31.0] {
            // A fainter click before it; two sounds that overlap; and the same source again.
            let sounds = [(10.0, 0.5, 400.0, rustle(53.0, &[(17.0, 0.12), (44.0, 0.3)])), (40.0, 0.3, 400.0, rustle(48.0, &[(25.0, 0.4)])), (150.0, 0.5, 400.0, rustle(60.0, &[(40.0, 0.2)]))];
            let found = finds(delay, &[(WAVE, 20)], &sounds, BANK);
            println!("{delay}: {found:.2?}");
            assert_eq!(found.len(), 3, "{found:?}");
            for ((at, _, loud), (begins, after, top)) in found.iter().zip([(10.0, 44.0, 0.15), (40.0, 25.0, 0.12), (150.0, 40.0, 0.1)]) {
                // It begins with the next frame of the mixer.
                let is = (begins * 48.0 / FRAME as f32).ceil() * FRAME as f32 / 48.0 + after;
                assert!((at - is - 1.0).abs() < 1.5 && (loud / top - 1.0).abs() < 0.15, "{found:?}, not {is}");
            }
        }
    }

    #[test]
    fn noise_and_other_sounds_have_no_click() {
        let click = || rustle(53.0, &[(30.0, 0.3)]);
        assert_eq!(finds(20.0, &[(WAVE, 20)], &[(10.0, 0.5, 400.0, rustle(200.0, &[]))], BANK), []);
        assert_eq!(finds(20.0, &[(WAVE + 1, 20)], &[(10.0, 0.5, 400.0, click())], BANK), [], "another wave");
        assert_eq!(finds(20.0, &[(WAVE, 20)], &[(10.0, 0.5, 400.0, click())], BANK + 1), [], "another bank");
        // It is stopped before its click.
        assert_eq!(finds(20.0, &[(WAVE, 20)], &[(10.0, 0.5, 12.0, click())], BANK), []);
        assert_eq!(finds(20.0, &[(WAVE, 20)], &[(10.0, 0.5, 400.0, click())], BANK).len(), 1);
        assert!(!wants(What::Bank(BANK)) && !wants(What::Bank(0)));
    }
}
