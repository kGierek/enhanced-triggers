//! Taking cocaine: determines once per frame when the vial is tipped over the back of the hand (haptics/vial.rs).
//!
//! The title reports the interaction by one state from its beginning to its end. It plays a sound for each of the two shakes of the
//! vial, but none when the vial is tipped over before that. This moment is therefore timed by the game's clock: it is a fixed time before
//! the first shake. The time of the first shake after the start of the interaction is measured each time, separately for both
//! characters, and used for the next interaction.

use std::fmt::Write;
use std::ops::Range;
use std::sync::Mutex;

use crate::haptics::{measure, vial};
use crate::pace::TIMER;
use crate::vh::Api;
use crate::watch::{COCAINE, ITEM_STATE};

/// Time from the start of the interaction to the sound of the first shake (s), until it has been measured.
const SHAKE: f32 = 1.78;
/// The vial has been tipped over this long before that sound (s).
const TIPPED: f32 = 0.31;
/// The contact is announced this long before it is due (s), more than a frame, and not later than this after it.
const AHEAD: f32 = 0.040;
const LATE: f32 = 0.25;
/// Measured times outside of this range are not used (s).
const PLAUSIBLE: Range<f32> = 0.8..4.0;
/// Sounds closer together than this are the same shake (s).
const SAME: f32 = 0.10;
/// After a gap of this length between two frames (ms) the state belongs to another interaction.
const GAP: u32 = 1000;

/// An interaction in progress.
struct Interaction {
    /// Start and last frame by the game's clock (ms), and the character: 0 Jason, 1 Lucia.
    since: u32,
    seen: u32,
    who: usize,
    /// When the contact was due (s after the start); None: not announced.
    tipped: Option<f32>,
    /// Times of the shakes so far (s after the start).
    shakes: Vec<f32>,
    /// Diagnostic builds: the course of the hands.
    course: String,
}

struct Tracker {
    now: Option<Interaction>,
    /// Time of the first shake for each character (s after the start).
    shake: [f32; 2],
    lines: u32,
}

impl Tracker {
    const NEW: Self = Self { now: None, shake: [SHAKE; 2], lines: 0 };

    /// One frame during the interaction at `ms` of the game's clock. `heard`: seconds since the last sound of a shake began. Returns
    /// the time until the vial is tipped over (s), once per interaction.
    fn step(&mut self, ms: u32, who: usize, heard: Option<f32>) -> Option<f32> {
        self.now.take_if(|is| ms.wrapping_sub(is.seen) > GAP);
        let is = self.now.get_or_insert_with(|| Interaction { since: ms, seen: ms, who, tipped: None, shakes: vec![], course: String::new() });
        is.seen = ms;
        let at = ms.wrapping_sub(is.since) as f32 / 1000.0;
        if let Some(shake) = heard.map(|ago| at - ago).filter(|shake| *shake > is.shakes.last().map_or(0.0, |last| last + SAME)) {
            if is.shakes.is_empty() && PLAUSIBLE.contains(&shake) {
                self.shake[is.who] = shake;
            }
            is.shakes.push(shake);
        }
        let due = self.shake[is.who] - TIPPED;
        if is.tipped.is_some() || !is.shakes.is_empty() || !(due - AHEAD..due + LATE).contains(&at) {
            return None;
        }
        is.tipped = Some(due);
        Some((due - at).max(0.0))
    }
}

/// GET_PED_BONE_COORDS (ped, bone, x, y, z) -> vector; the base of the right middle finger and the left wrist.
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const HANDS: [u64; 2] = [16_731, 34_606];
/// Diagnostic builds: the part of the interaction in which the height of the hands is logged (s), and the number of interactions.
const LOGGED: Range<f32> = 1.0..2.7;
const LINES: u32 = 12;

/// Called from src/small.rs every frame while the effect is enabled.
pub(crate) fn poll(api: &Api, ped: [u64; 2]) {
    static TRACKER: Mutex<Tracker> = Mutex::new(Tracker::NEW);
    if !api.has(ITEM_STATE) || !api.has(TIMER) {
        return;
    }
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    if api.ask(ITEM_STATE, &ped)[0] as u32 != COCAINE {
        if let Some(is) = tracker.now.take().filter(|_| measure::ON && tracker.lines < LINES) {
            tracker.lines += 1;
            tracing::info!(
                "vial: {}, tipped over after {} s, shaken after {:.2?} s; height of the right hand over the left one (ms cm):{}",
                ["Jason", "Lucia"][is.who], is.tipped.map_or("-".into(), |at| format!("{at:.2}")), is.shakes, is.course
            );
        }
        return;
    }
    let ms = api.ask(TIMER, &[])[0] as u32;
    if let Some(after) = tracker.step(ms, usize::from(crate::watch::lucia() == Some(true)), vial::shaken()) {
        vial::tips(after);
    }
    if measure::ON && tracker.lines < LINES && api.has(BONE_COORDS) && let Some(is) = &mut tracker.now {
        let at = ms.wrapping_sub(is.since);
        if LOGGED.contains(&(at as f32 / 1000.0)) {
            // A vector is returned in two cells: x and y in the first, z in the second.
            let [right, left] = HANDS.map(|bone| f32::from_bits(api.ask(BONE_COORDS, &[ped[0], ped[1], bone, 0, 0])[1] as u32));
            let _ = write!(is.course, " {at} {:.1};", 100.0 * (right - left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> Tracker {
        Tracker::NEW
    }

    /// One interaction at `fps` frames per second, whose sounds begin at `shakes` (s after the start) and which ends after `lasts`
    /// seconds. Returns when the contact was announced and when it was due (s after the start).
    fn takes(tracker: &mut Tracker, who: usize, fps: f32, shakes: &[f32], lasts: f32) -> Vec<[f32; 2]> {
        let mut told = vec![];
        for n in 0..(lasts * fps) as u32 {
            let ms = 900_000 + (n as f32 * 1000.0 / fps) as u32;
            let at = (ms - 900_000) as f32 / 1000.0;
            // A sound from an earlier interaction is known, too.
            let heard = shakes.iter().rev().find(|s| **s <= at).map_or(60.0 + at, |s| at - s);
            told.extend(tracker.step(ms, who, Some(heard)).map(|after| [at, at + after]));
        }
        tracker.now = None;
        told
    }

    #[test]
    fn the_vial_is_tipped_over_once_a_fixed_time_before_the_first_shake() {
        for fps in [120.0, 60.0, 37.0, 25.0] {
            let told = takes(&mut new(), 1, fps, &[1.78, 2.04], 6.5);
            assert!(told.len() == 1 && (told[0][1] - 1.47).abs() < 0.002 && told[0][0] < 1.47, "{fps}: {told:?}");
        }
        // At a low frame rate it is announced late, by less than a frame.
        let told = takes(&mut new(), 1, 12.0, &[1.78, 2.04], 6.5);
        assert!(told.len() == 1 && (1.47..1.56).contains(&told[0][1]), "{told:?}");
    }

    /// The time of the first shake is measured, for each character separately; the second shake changes nothing.
    #[test]
    fn the_next_interaction_uses_the_measured_time() {
        let mut tracker = Tracker::NEW;
        let mut due = |who: usize, shakes: &[f32]| takes(&mut tracker, who, 40.0, shakes, 6.5).first().map(|t| t[1]);
        assert!(due(0, &[2.10, 2.40]).is_some_and(|due| (due - 1.47).abs() < 0.002));
        assert!(due(0, &[2.10, 2.40]).is_some_and(|due| (due - 1.79).abs() < 0.002));
        assert!(due(1, &[1.78, 2.04]).is_some_and(|due| (due - 1.47).abs() < 0.002));
        // No shakes at all, and one at an implausible time.
        assert!(due(0, &[]).is_some_and(|due| (due - 1.79).abs() < 0.002) && due(0, &[5.0]).is_some());
        assert!(due(0, &[2.10]).is_some_and(|due| (due - 1.79).abs() < 0.002));
        // The first shake is earlier than the contact would be: there is none this time.
        assert_eq!(due(0, &[1.30, 1.60]), None);
        assert!(due(0, &[1.30, 1.60]).is_some_and(|due| (due - 0.99).abs() < 0.002));
    }

    #[test]
    fn an_interaction_that_is_interrupted_before_that_gives_nothing() {
        assert!(takes(&mut new(), 1, 40.0, &[], 1.4).is_empty());
    }

    /// The frames stop during an interaction, for example while another save is loaded.
    #[test]
    fn after_a_gap_it_is_another_interaction() {
        let mut tracker = Tracker::NEW;
        let mut told = |from: u32| (from..from + 3000).step_by(25).filter_map(|ms| Some(ms as f32 / 1000.0 + tracker.step(ms, 1, None)?)).collect::<Vec<_>>();
        // The last time, the clock itself starts again.
        for from in [10_000, 20_000, 500] {
            let told = told(from);
            assert!(told.len() == 1 && (told[0] - from as f32 / 1000.0 - 1.47).abs() < 0.003, "{from}: {told:?}");
        }
    }
}
