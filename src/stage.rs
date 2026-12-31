//! Stages of a mission that have effects of their own. The script of a mission plays a sound of the mission's set for as
//! long as a stage lasts, one after the other without a gap, and the title keeps a list of these sounds (phone.rs). The
//! names of the set and of the sound therefore identify the stage.
//!
//! Known is the mission in which the player loosens a pipe under a sink with a wrench, in five turns: one, and after a
//! scene four more. For each of them R2 is held for 1.5 s, against a resistance of its own that the title requests and
//! that is replaced ([`nut`]). The scenes before, between and after the turns are played by the script and are no
//! cutscenes for the title. Most of them belong to the stage with the wrench. Their sounds are rendered like those of a
//! cutscene (haptics/scenes.rs), among them drops of water and a box that is shut.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::trigger::Trigger;
use crate::vh::Api;

/// Name hash of the mission's sound set, and of its sounds "fixsink" for the stage with the wrench and "leavehouse" for
/// the one after it.
const SET: u32 = 0xA690_6C19;
const FIX_SINK: u32 = 0xCCE1_8DEB;
const LEAVE_HOUSE: u32 = 0x7833_2B72;
/// IS_GAMEPLAY_CAM_RENDERING () -> bool.
const GAME_CAM: u64 = 0xB7CB_1BED_799F_158E;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Stage {
    None,
    Sink,
    House,
}

static NOW: AtomicU8 = AtomicU8::new(Stage::None as u8);
/// Whether a scene of these stages is shown.
static SCENE: AtomicBool = AtomicBool::new(false);

/// The stage for the sounds of the set that are playing.
fn of(sounds: impl Iterator<Item = u32>) -> Stage {
    sounds.fold(Stage::None, |is, sound| match sound {
        LEAVE_HOUSE => Stage::House,
        FIX_SINK if is == Stage::None => Stage::Sink,
        _ => is,
    })
}

/// When the title last had an effect on R2 in the stage with the wrench (ms).
static RESISTED: AtomicU64 = AtomicU64::new(0);
/// The player does not turn the wrench once the title has had no effect on R2 for this time (ms).
const NO_TURN: u64 = 1500;

/// Whether a scene is shown: the picture is not that of the player's own camera, and the player does not turn the
/// wrench. `free`: for how long the title has had no effect on R2 (ms).
fn shown(is: Stage, free: u64, own_camera: impl FnOnce() -> bool) -> bool {
    match is {
        Stage::None => false,
        Stage::Sink => free >= NO_TURN && !own_camera(),
        Stage::House => !own_camera(),
    }
}

/// Called by the script in each frame; reads the title's list every `EACH` ms.
pub(crate) fn poll(api: &Api) {
    const EACH: u64 = 100;
    static READ: AtomicU64 = AtomicU64::new(0);
    let (at, base) = (unsafe { GetTickCount64() }, crate::title::base());
    if base == 0 || at.saturating_sub(READ.load(Relaxed)) < EACH {
        return;
    }
    READ.store(at, Relaxed);
    let is = of(crate::phone::from_set(base, SET));
    if NOW.swap(is as u8, Relaxed) != is as u8 {
        tracing::info!("stage: {is:?}");
    }
    SCENE.store(shown(is, at.saturating_sub(RESISTED.load(Relaxed)), || !api.has(GAME_CAM) || api.ask(GAME_CAM, &[])[0] & 0xFF != 0), Relaxed);
}

/// Whether a scene is shown that a script plays and that the title does not count as a cutscene.
pub(crate) fn scene() -> bool {
    SCENE.load(Relaxed)
}

/// For tests: whether such a scene is shown.
#[cfg(test)]
pub(crate) fn as_if(scene: bool) {
    SCENE.store(scene, Relaxed);
}

/// Whether the player is in the stage with the wrench.
pub(crate) fn at_the_sink() -> bool {
    NOW.load(Relaxed) == Stage::Sink as u8
}

/// The title's resistances for the five turns of the wrench, by the strength of their first zone, and the strength over the
/// whole travel in their place. The spring of the trigger adds to each of them, so that the last ones have to decrease by a
/// half to be told apart. The title sets the next one as a turn is completed, while R2 is still held at the end of its
/// travel, and none after the last turn. At the end of the travel its own have the strengths 8, 6, 5, 3 and 1.
const TURNS: [(u8, u8); 5] = [(8, 8), (7, 6), (5, 4), (4, 2), (2, 1)];

/// The resistance of the nut for the effect that the title has on R2. Which turn it is follows from the title's effect
/// alone: R2 can also be pulled between the turns, so its pulls do not count them. Other effects remain unchanged.
pub(crate) fn nut(of: Trigger) -> Trigger {
    let Trigger::MultiFeedback(zones) = of else { return of };
    TURNS.iter().find(|(first, _)| *first == zones[0]).map_or(of, |(_, ours)| Trigger::MultiFeedback([*ours; 10]))
}

/// Whether the player is in the stage with the wrench. `resists`: the title has an effect on R2, which is noted for
/// [`shown`].
pub(crate) fn wrench(resists: bool) -> bool {
    let is = at_the_sink();
    if is && resists {
        RESISTED.store(unsafe { GetTickCount64() }, Relaxed);
    }
    is
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stage_is_known_by_its_sound() {
        assert_eq!(of([0x3B64_3C5E, FIX_SINK].into_iter()), Stage::Sink);
        assert_eq!(of([0x3B64_3C5E, 0x5D40_B28D].into_iter()), Stage::None);
        assert_eq!(of([].into_iter()), Stage::None);
        // While both are listed, the later stage counts.
        for both in [[FIX_SINK, LEAVE_HOUSE], [LEAVE_HOUSE, FIX_SINK]] {
            assert_eq!(of(both.into_iter()), Stage::House);
        }
    }

    #[test]
    fn the_scene_is_shown_by_another_camera() {
        use Stage::*;
        for (is, free, own_camera, shows) in [(House, 0, false, true), (House, 9000, true, false), (Sink, 9000, false, true), (Sink, 500, false, false), (Sink, 9000, true, false), (None, 9000, false, false)] {
            assert_eq!(shown(is, free, || own_camera), shows, "{is:?} {free} {own_camera}");
        }
    }

    /// Each turn is clearly lighter than the one before it, over the whole travel and at its end.
    #[test]
    fn each_turn_is_lighter() {
        let titles = [[8; 10], [7, 7, 7, 7, 7, 6, 6, 6, 6, 6], [5; 10], [4, 4, 4, 4, 4, 3, 3, 3, 3, 3], [2, 2, 2, 2, 2, 1, 1, 1, 1, 1]];
        let ours = titles.map(|zones| match nut(Trigger::MultiFeedback(zones)) {
            Trigger::MultiFeedback(zones) => zones,
            other => panic!("{other:?}"),
        });
        assert_eq!((ours[0], ours[4]), ([8; 10], [1; 10]));
        for (now, next) in ours.iter().zip(&ours[1..]) {
            assert!(now.iter().zip(next).all(|(a, b)| 4 * b <= 3 * a), "{now:?} {next:?}");
        }
        // Effects other than these are not changed.
        for other in [Trigger::Off, Trigger::MultiFeedback([1; 10]), Trigger::MultiFeedback([0, 8, 8, 8, 8, 8, 6, 4, 2, 1]), Trigger::Weapon { start: 2, end: 6, strength: 3 }] {
            assert_eq!(nut(other), other);
        }
    }
}
