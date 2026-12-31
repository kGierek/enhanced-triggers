//! Scale of the title's mix for the controller. The title mixes its haptics 20 dB below the range of the actuators. Most
//! layers amplify the finished mix in their own output; some raise the gain of every voice inside the title instead, which
//! this module would amplify again: all of the title's sounds would be too strong, those that are meant to be faint would be
//! felt, and what is told by its level (seat.rs) would be taken for something else.
//!
//! The scale is determined from the click of the title's menus, which always has the same few levels there. The gains of
//! all voices are divided by it before anything else is done with them.
//!
//! In the world the same piece is part of the sounds of wood and metal that are struck, at any level, often many times
//! within a second. Only a click that begins in a menu is evaluated: while the script is suspended (the pause menu and the
//! map; a game that hangs starts no sounds), or before its first run (the start menu). Voices of the world that continue
//! after the menu, before the script does, are recognized by their frequency.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::FRAME;
use super::heard::{What, height};
use super::level::{CLICK, STRUCK};

/// The lowest and the highest peak level of the click in the title's own mix (measured).
const LEVELS: [f32; 2] = [0.0455, 0.1143];
/// Tolerance of these limits.
const ABOUT: f32 = 1.1;
/// Scales that exist: that of the title, and 20 dB. One of them applies if it is possible.
const USUAL: [f32; 2] = [1.0, 10.0];
/// A click that is stronger than the present scale allows by at least this factor changes the scale at once: until then all
/// sounds are too strong. Any other difference has to be confirmed by the next click.
const CLEARLY: f32 = 2.0;
/// Library of a layer that raises the gains by 20 dB. The scale is assumed until a click is heard.
const RAISES: &str = "tequila_native.dll";

/// The factor by which the gains are multiplied (`f32` bits), 1 at most.
static BY: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static STATE: Mutex<State> = Mutex::new(State::NEW);

/// A click that is playing: its source, whether it began in a menu, the peak level so far, and the position of its last
/// frame.
#[derive(Clone, Copy)]
struct Plays {
    id: u16,
    menu: bool,
    peak: f32,
    last: u64,
}

struct State {
    plays: [Option<Plays>; 24],
    is: f32,
    /// The possible range of the scale by a click that did not agree with it.
    odd: Option<[f32; 2]>,
}

impl State {
    const NEW: Self = Self { plays: [None; 24], is: 1.0, odd: None };

    /// One frame of a voice at `at`, with the level `loud` as the title mixes it. `menu`: whether a sound that begins now is
    /// one of a menu; evaluated for new clicks only. Returns whether the scale has changed.
    fn hears(&mut self, id: u16, what: What, loud: f32, at: u64, menu: impl FnOnce() -> bool) -> bool {
        let mut changed = self.over(at);
        let known = self.plays.iter().position(|one| one.is_some_and(|one| one.id == id));
        if what != What::Piece(CLICK) {
            // The source plays another sound now.
            return changed | known.is_some_and(|place| self.ends(place));
        }
        let Some(place) = known.or_else(|| self.plays.iter().position(Option::is_none)) else { return changed };
        let one = self.plays[place].get_or_insert_with(|| Plays { id, menu: menu(), peak: 0.0, last: at });
        (one.peak, one.last) = (one.peak.max(loud), at);
        // A click that is louder than possible does not have to be waited for.
        let least = one.peak / LEVELS[1];
        changed |= one.menu && least > CLEARLY * ABOUT * self.is && self.judge([least, f32::INFINITY]);
        changed
    }

    /// Evaluates the clicks that have ended by `at`.
    fn over(&mut self, at: u64) -> bool {
        (0..self.plays.len()).fold(false, |changed, place| {
            let ended = self.plays[place].is_some_and(|one| at.saturating_sub(one.last) > 2 * FRAME as u64);
            changed | (ended && self.ends(place))
        })
    }

    fn ends(&mut self, place: usize) -> bool {
        let Some(one) = self.plays[place].take() else { return false };
        // Without a level: a voice that the title has muted.
        one.menu && one.peak > 0.0 && self.judge([one.peak / LEVELS[1], one.peak / LEVELS[0]])
    }

    /// Compares the scale with the range that a click allows.
    fn judge(&mut self, [least, most]: [f32; 2]) -> bool {
        let [low, high] = [least / ABOUT, most * ABOUT];
        if (low..=high).contains(&self.is) {
            self.odd = None;
            return false;
        }
        let agree = self.odd.map(|[a, b]| [a.max(low), b.min(high)]).filter(|[a, b]| a <= b);
        if agree.is_none() && low < CLEARLY * self.is {
            self.odd = Some([low, high]);
            return false;
        }
        let [low, high] = agree.unwrap_or([low, high]);
        // A gain below that of the title is the player's choice in the title's own settings.
        let is = USUAL.into_iter().find(|usual| (low..=high).contains(usual)).unwrap_or(low * ABOUT).max(1.0);
        self.odd = None;
        std::mem::replace(&mut self.is, is) != is
    }
}

/// Called when the title's mixer is hooked. `library`: that of the layer, in a native build.
pub(super) fn starts(library: Option<&str>) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    *state = State { is: if library == Some(RAISES) { USUAL[1] } else { USUAL[0] }, ..State::NEW };
    tells(state.is, "assumed");
}

/// Called on the title's mixer thread for each voice in the group for the controller, in each frame. `loud`: its level as the
/// title mixes it; `at`: position of the frame; `samples`: those of the voice.
pub(super) fn hears(id: u16, what: What, loud: f32, at: u64, samples: &[f32; FRAME]) {
    let Ok(mut state) = STATE.try_lock() else { return };
    if state.hears(id, what, loud, at, || crate::in_a_menu() && height(samples) < STRUCK) {
        tells(state.is, "by the click of a menu");
    }
}

fn tells(is: f32, why: &str) {
    if BY.swap((1.0 / is).to_bits(), Relaxed) != (1.0 / is).to_bits() {
        tracing::info!("haptics: the voices in the title's mix for the controller are {is:.2} times as strong as usual ({why}): taken into account");
    }
}

/// The factor for the gains of the title's voices in that group.
pub(super) fn by() -> f32 {
    f32::from_bits(BY.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const THIS: What = What::Piece(CLICK);

    /// Plays these sounds one after another, 0.5 s apart; the scale after each of them.
    fn after(state: &mut State, menu: bool, sounds: &[(What, f32)]) -> Vec<f32> {
        let mut at = 1_000_000;
        sounds.iter().map(|&(what, peak)| {
            for part in [0.3, 1.0, 0.6, 0.1] {
                state.hears(7, what, part * peak, at, || menu);
                at += FRAME as u64;
            }
            at += 24_000;
            state.over(at);
            state.is
        }).collect()
    }

    fn clicks(state: &mut State, menu: bool, peaks: &[f32]) -> Vec<f32> {
        after(state, menu, &peaks.iter().map(|&peak| (THIS, peak)).collect::<Vec<_>>())
    }

    fn scale(is: f32) -> State {
        State { is, ..State::NEW }
    }

    #[test]
    fn the_titles_own_mix_stays_as_it_is() {
        let mut state = State::NEW;
        let sounds = [(THIS, 0.0573), (THIS, 0.1143), (What::Piece(0x0DD5_CAD2), 1.892), (THIS, 0.0455), (What::Piece(5), 9.0), (What::Bank(5), 9.0), (What::Made, 9.0)];
        assert!(after(&mut state, true, &sounds).iter().all(|is| *is == 1.0));
        // One click that is a little too strong does not change it, nor a mix that is weaker.
        assert!(clicks(&mut state, true, &[0.18, 0.1143, 0.18, 0.0573, 0.02, 0.02]).iter().all(|is| *is == 1.0));
    }

    /// In the world the piece has any level.
    #[test]
    fn what_is_struck_in_the_world_changes_nothing() {
        let levels = [0.0005, 0.0158, 0.0178, 0.0282, 0.0596, 0.0708, 0.1189, 0.2371, 0.6, 1.2, 1.2, 1.2, 5.0, 0.0188, 0.0188, 0.0188];
        for is in [1.0, 2.5, 10.0] {
            let mut state = scale(is);
            assert!(clicks(&mut state, false, &levels).iter().all(|now| *now == is), "{is}");
            // Several at once, more than are kept.
            for frame in 0..200 {
                for id in 0..40 {
                    assert!(!state.hears(id, THIS, levels[(usize::from(id) + frame / 20) % levels.len()], 9_000_000 + (frame * FRAME) as u64, || false));
                }
            }
            assert!(!state.over(20_000_000) && state.is == is && state.odd.is_none());
        }
    }

    /// The beginning counts: a sound of the world that is still playing when the menu opens is not one of the menu.
    #[test]
    fn a_click_belongs_to_a_menu_by_its_beginning() {
        for (menu, then) in [(false, 1.0), (true, 10.0)] {
            let mut state = State::NEW;
            for frame in 0..30 {
                state.hears(7, THIS, 1.1, 5000 + frame * FRAME as u64, || menu == (frame == 0));
            }
            state.over(1_000_000);
            assert_eq!(state.is, then);
        }
    }

    #[test]
    fn twenty_decibels_are_found_by_the_first_click() {
        for first in [0.573, 1.143] {
            assert_eq!(clicks(&mut scale(1.0), true, &[first, 0.455, 1.143]), [10.0; 3], "{first}");
        }
        // Already within the first frame, if it is louder than possible there.
        let mut state = State::NEW;
        assert!(state.hears(7, THIS, 1.1, 5000, || true) && state.is == 10.0);
    }

    #[test]
    fn any_other_scale_is_found_by_the_strongest_clicks() {
        let mut state = State::NEW;
        let by = 10f32.powf(8.0 / 20.0);
        let is = clicks(&mut state, true, &[0.0573, 0.1143, 0.0455, 0.1143, 0.0573, 0.1143].map(|peak| peak * by));
        assert!((is[5] / by - 1.0).abs() < 0.02, "{is:?}");
        // Changed back to that of the title: known as soon as two weak ones follow each other.
        assert_eq!(clicks(&mut state, true, &[0.0573, 0.1143, 0.0573, 0.0455])[3], 1.0);
    }

    #[test]
    fn a_wrong_assumption_is_corrected() {
        // Too low: by one click. Too high: by the second one in a row.
        assert_eq!(clicks(&mut scale(1.0), true, &[0.573, 0.573]), [10.0; 2]);
        assert_eq!(clicks(&mut scale(10.0), true, &[0.0573, 0.1143]), [10.0, 1.0]);
        assert_eq!(clicks(&mut scale(10.0), true, &[0.0573, 0.573, 0.0573, 1.143]), [10.0; 4]);
        // A voice that the title has muted says nothing, nor do sounds of the world in between.
        assert_eq!(clicks(&mut scale(10.0), true, &[0.0, 0.0]), [10.0; 2]);
        let mut state = scale(10.0);
        assert_eq!([(true, 0.0573), (false, 0.7), (true, 0.0573)].map(|(menu, peak)| clicks(&mut state, menu, &[peak])[0]), [10.0, 10.0, 1.0]);
    }
}
