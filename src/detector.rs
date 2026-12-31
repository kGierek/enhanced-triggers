//! The metal detector: the state of its lamp for the light bar, and its tones for the haptics.
//!
//! The title runs the detector from a script. While it is aimed, the lamp is red without a signal. With a signal it is
//! off and lights green with each tone; the tones follow each other faster the closer the find is. While it is not
//! aimed, the lamp is off. No native reports the lamp, so its state is derived from what the script does: each tone is
//! an entry in the title's list of script sounds (phone.rs), and the signal is the result of the native that rates how
//! precisely the player points at an object. The time for which the lamp is on depends on the interval between two
//! tones ([`on_time`]).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use crate::haptics::measure::ON;
use crate::haptics::small::{Does, does};
use crate::vh::Api;

/// The detector's weapon hash.
const DETECTOR: u32 = 0xD17E_2826;
/// Name of the script sound that is one tone (196 ms, 2.1 kHz).
const TONE: u32 = 0xA2D6_2A1D;
/// _GET_DEGREE_OF_PED_FOCUS_ON_ENTITY (ped, entity, position, detector only) -> float, 0 to 1: rates the distance and
/// the angle to an object. The script calls it for every candidate; its results are read through a watcher.
const SCORE: u64 = 0xC2C6_F549_CEA5_6D14;
/// GET_CONTROL_NORMAL (pad 0, INPUT_AIM) -> float (shot.rs); IS_PLAYER_FREE_AIMING (player 0) -> bool.
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const AIM: u64 = 0xF84F_A74F;
const FREE_AIMING: u64 = 0xB41E_3162_6C90_6982;
/// L2 position (of 255) from which the detector counts as aimed if neither native reports it.
const PULLED: u8 = 150;

/// State of the lamp while the detector is aimed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Lamp {
    Off,
    Red,
    Green,
}

impl Lamp {
    pub(crate) fn colour(self) -> [u8; 3] {
        match self {
            Lamp::Off => [0; 3],
            Lamp::Red => crate::light::RED,
            Lamp::Green => crate::light::PALETTE[7],
        }
    }
}

/// How the light bar follows the lamp.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Follows {
    /// Every flash of it, up to 7.5 per second.
    Exactly,
    /// At most 3 flashes per second: with shorter intervals the bar stays lit.
    Slowly,
}

/// Delay from the detection of a tone in the script to the moment at which it is heard and felt (s): 52 to 62 ms at 30
/// frames per second. The lamp on the screen changes one to three frames after the script's frame, so the light bar
/// uses the same delay.
const LAG: f64 = 0.055;
/// Duration of the raise animation (s): the lamp stays off for this long after aiming begins.
const RAISES: f64 = 0.28;
/// On-time of the lamp by the interval between two tones (s): 0.1 s at the shortest, 0.65 s at an interval of 2.8 s.
const SHORTEST: f64 = 0.10;
const SHARE: f64 = 0.195;
const LONGEST_ON: f64 = 0.70;
/// The lamp changes with the game's frames: half a frame is added on average, and the lamp is off for at least one
/// frame between two tones.
const FRAME: f64 = 1.0 / 30.0;
/// Tones further apart than this (s) do not belong to one series: the interval is then taken as [`USUAL`], the usual
/// one when a signal is found. If the signal is not reported, it counts as lost after the same time.
const SERIES: f64 = 3.3;
const USUAL: f64 = 2.4;
/// After a signal is found the lamp stays red until the first tone, at most this long (s).
const FOUND: f64 = 0.12;
/// A rating of the signal is valid for this long (s).
const VALID: f64 = 0.15;
/// Below this interval (s) flashes would exceed 3 per second.
const FAST: f64 = 0.36;

/// One tone: when the script started it, the interval before it, and until when the lamp is on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Tone {
    at: f64,
    interval: f64,
    until: f64,
}

/// All times in seconds on one clock.
#[derive(Clone, Copy, Debug)]
struct Detector {
    /// Start of the current aim.
    aimed: Option<f64>,
    /// The last two tones, the newest first: at the shortest interval, the second one is detected before the lamp is
    /// off after the first one.
    tones: [Option<Tone>; 2],
    /// The last rating of the signal: its time, whether there is a signal, and since when.
    signal: Option<(f64, bool, f64)>,
    /// Time of the last update.
    read: f64,
}

impl Detector {
    const NEW: Self = Self { aimed: None, tones: [None; 2], signal: None, read: 0.0 };

    /// One frame of the script. `aims`: the detector is aimed; `score`: the best rating of the title in this frame,
    /// None if the native was not called; `tone`: a tone has just been started. Returns the interval before this tone.
    fn step(&mut self, at: f64, aims: bool, score: Option<f32>, tone: bool) -> Option<f64> {
        self.read = at;
        self.aimed = if aims { self.aimed.or(Some(at)) } else { None };
        if let Some(score) = score {
            let found = score > 0.0;
            let since = self.signal.filter(|s| s.1 == found).map_or(at, |s| s.2);
            self.signal = Some((at, found, since));
        }
        if !tone {
            return None;
        }
        let interval = self.tones[0].map(|t| at - t.at).filter(|i| *i < SERIES).unwrap_or(USUAL);
        // Detected ahead of its display, so that the lamp is off for a frame before it even if the interval has become
        // shorter.
        let last = self.tones[0].map(|t| Tone { until: t.until.min(at - 0.9 * FRAME), ..t });
        self.tones = [Some(Tone { at, interval, until: at + on_time(interval) }), last];
        Some(interval)
    }

    /// State of the lamp at `at`; None while the detector is not aimed.
    fn lamp(&self, at: f64, follows: Follows) -> Option<Lamp> {
        let ready = self.aimed? + RAISES;
        if at < ready {
            return Some(Lamp::Off);
        }
        let at = at - LAG;
        let tone = self.tones.into_iter().flatten().find(|t| t.at <= at);
        if let Some(tone) = tone {
            let held = follows == Follows::Slowly && tone.interval < FAST && at < tone.at + FAST + FRAME;
            // A tone that starts before the detector is raised does not light the lamp.
            if (at < tone.until || held) && tone.at + LAG >= ready {
                return Some(Lamp::Green);
            }
        }
        let signal = match self.signal.filter(|s| at - s.0 < VALID) {
            // The first tone follows within a frame or two.
            Some((_, true, from)) => at - from >= FOUND || tone.is_some_and(|t| t.at >= from - FRAME),
            Some((_, false, _)) => false,
            None => tone.is_some_and(|t| at - t.at < SERIES),
        };
        Some(if signal { Lamp::Off } else { Lamp::Red })
    }
}

/// On-time of the lamp (s) for tones `interval` seconds apart.
fn on_time(interval: f64) -> f64 {
    let on = SHORTEST + SHARE * (interval - SHORTEST);
    (on.clamp(SHORTEST, LONGEST_ON) + 0.5 * FRAME).min(interval - FRAME).max(0.5 * FRAME)
}

/// Best rating since the last frame of the script (bits of a float: positive ones sort alike), and the number of calls.
static BEST: AtomicU32 = AtomicU32::new(0);
static SCORES: AtomicU32 = AtomicU32::new(0);

/// Watcher of [`SCORE`], on the threads of the game's scripts.
unsafe extern "C" fn scored(_: u64, _: *const u64, _: i32, gave: *const u64) {
    if gave.is_null() {
        return;
    }
    // SAFETY: the result of the call, by contract.
    let score = f32::from_bits(unsafe { *gave } as u32);
    if score.is_finite() {
        BEST.fetch_max(score.clamp(0.0, 1.0).to_bits(), Relaxed);
        SCORES.fetch_add(1, Relaxed);
    }
}

static STATE: Mutex<Detector> = Mutex::new(Detector::NEW);
/// Whether the detector is in hand, so that nothing is locked otherwise.
static HELD: AtomicBool = AtomicBool::new(false);
static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now() -> f64 {
    BEGAN.elapsed().as_secs_f64()
}

fn locked<T>(of: &'static Mutex<T>) -> MutexGuard<'static, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// State of the lamp for the light bar; None while the detector is not aimed, or while the script is suspended.
pub(crate) fn lamp(follows: Follows) -> Option<Lamp> {
    /// Longest gap between two frames of the script (s).
    const STALE: f64 = 0.4;
    if !HELD.load(Relaxed) {
        return None;
    }
    let (state, at) = (locked(&STATE), now());
    if at - state.read < STALE { state.lamp(at, follows) } else { None }
}

/// Handles of the last tones: a handle that is not among them is a new tone.
struct Tones([usize; 16], usize);

impl Tones {
    fn new(&mut self, playing: impl Iterator<Item = usize>) -> bool {
        let mut new = false;
        for handle in playing {
            if !self.0.contains(&handle) {
                self.0[self.1 % 16] = handle;
                self.1 += 1;
                new = true;
            }
        }
        new
    }
}

/// Registers for the title's scoring of the detector. Also called in the script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) -> bool {
    api.has(SCORE) && api.watch(SCORE, scored)
}

/// Called by the script once per frame.
pub(crate) fn poll(api: &Api) {
    static TONES: Mutex<Tones> = Mutex::new(Tones([0; 16], 0));
    /// When the watchers were last registered (ms, from 1 on). A reload of the script host discards them.
    static WATCHED: AtomicU64 = AtomicU64::new(0);
    static SOUND_KNOWN: AtomicBool = AtomicBool::new(false);
    let felt = crate::haptics::plays();
    let held = (felt || crate::settings::detector_light().is_some()) && crate::title::gun().0 == DETECTOR && !crate::title::driving();
    if HELD.swap(held, Relaxed) != held {
        *locked(&STATE) = Detector::NEW;
        tell(format_args!("{}", if held { "in hand" } else { "put away" }));
    }
    if !held {
        return;
    }
    let at = now();
    let ms = (at * 1000.0) as u64 + 1;
    if WATCHED.load(Relaxed) == 0 || ms.saturating_sub(WATCHED.load(Relaxed)) >= 10_000 {
        let first = WATCHED.swap(ms, Relaxed) == 0;
        let heard = listen(api);
        if ON {
            trace::watch(api);
        }
        if first {
            tell(format_args!("the title's scoring is {}", if heard { "watched" } else { "not available: the signal is taken from the tones" }));
        }
    }
    let normal = if api.has(NORMAL) { f32::from_bits(api.ask(NORMAL, &[0, AIM])[0] as u32) } else { 0.0 };
    let free = api.has(FREE_AIMING) && api.ask(FREE_AIMING, &[0])[0] & 0xFF != 0;
    let l2 = crate::pad::for_triggers().1[0];
    let aims = normal > 0.0 || free || l2 >= PULLED;
    let (calls, best) = (SCORES.swap(0, Relaxed), f32::from_bits(BEST.swap(0, Relaxed)));
    let score = (calls > 0).then_some(best);
    let tone = locked(&TONES).new(crate::phone::playing(crate::title::base(), TONE));
    let mut state = locked(&STATE);
    let was = *state;
    let interval = state.step(at, aims, score, tone);
    if let Some(interval) = interval
        && felt
    {
        does(Does::Tone((interval * 100.0).min(255.0) as u8));
    }
    if ON {
        let (state, changed) = (*state, was.aimed.is_some() != state.aimed.is_some());
        if changed {
            tell(format_args!("{}: INPUT_AIM {normal:.2}, free aiming {free}, L2 {l2}", if aims { "aimed" } else { "not aimed" }));
        }
        if let (Some(interval), Some(tone)) = (interval, state.tones[0]) {
            tell(format_args!("tone after {interval:.3} s, lamp on for {:.3} s by the model; score {}", tone.until - tone.at, Score(score)));
        }
        if let Some(what) = crate::haptics::small::tone_is()
            && !SOUND_KNOWN.swap(true, Relaxed)
        {
            tell(format_args!("the title's haptic sound of a tone is {what:X?}"));
        }
        if was.signal.map(|s| s.1) != state.signal.map(|s| s.1) {
            tell(format_args!("signal {:?}, score {}, {calls} calls", state.signal.map(|s| s.1), Score(score)));
        }
        let shows = |state: Detector, at: f64| state.lamp(at, Follows::Exactly);
        if shows(was, was.read) != shows(state, at) {
            tell(format_args!("lamp {:?}", shows(state, at)));
        }
        trace::tell(api, at);
    }
}

/// Formats a rating for the diagnostic output.
struct Score(Option<f32>);

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.0 {
            Some(score) => write!(f, "{score:.4}"),
            None => f.write_str("not called"),
        }
    }
}

/// Diagnostic output.
fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if ON && LINES.fetch_add(1, Relaxed) < 500 {
        tracing::info!("detector: {what}");
    }
}

/// Diagnostic builds only: calls of the natives with which a script can switch a lamp, to identify the one used. The
/// calls are stored on the threads of the game's scripts and reported once per frame.
mod trace {
    use super::*;

    const NATIVES: [(&str, u64); 19] = [
        ("DRAW_LIGHT_WITH_RANGE", 0xF206_D80B_2D26_1FB3),
        ("_SET_LIGHTS_COLOR_FOR_ENTITY", 0x9DD6_90B6_913D_5986),
        ("SET_ENTITY_LIGHTS", 0xE2F8_6545_1423_ED79),
        ("_SET_FLASHLIGHT_ON_WEAPON_OBJECT", 0xF293_FF17_8DF6_CD4B),
        ("_SET_OBJECT_EFFECT_PARAM_BOOL", 0xF96D_5A8E_41EF_EA9D),
        ("_SET_OBJECT_EFFECT_PARAM_FLOAT", 0x95D8_CC32_BFAF_CE0B),
        ("_SET_OBJECT_EFFECT_PARAM_INT", 0x76F4_E177_36AD_DD93),
        ("SET_OBJECT_TINT_INDEX", 0xACDB_2FCC_68E2_5FFA),
        ("_SET_ITEM_COLOUR_TINT", 0x95D7_E0D2_5958_9299),
        ("_FORCE_PROP_STATE", 0x3C83_4822_9426_3CEA),
        ("_SET_HIGHLIGHT_FOR_ENTITY", 0xD770_CEF9_B796_C4AF),
        ("SET_PARTICLE_FX_LOOPED_COLOUR", 0x9E39_EF33_DC67_8603),
        ("SET_PARTICLE_FX_NON_LOOPED_COLOUR", 0x9A88_5CA4_9F47_A412),
        ("STOP_PARTICLE_FX_LOOPED", 0xF774_ECC4_DD68_F0C5),
        ("SET_PARTICLE_FX_LOOPED_EVOLUTION", 0x4F05_327F_C98B_0C76),
        ("_START_PTFX_LOOPED_ON_ENTITY", 0x5841_BD56_08DD_AE5F),
        ("_START_PTFX_LOOPED_ON_ENTITY_BONE", 0x4F8D_9BFB_6F79_73B3),
        ("_START_PARTICLE_FX_NON_LOOPED_ON_ENTITY", 0xECCB_F9DE_A319_8DF7),
        ("_START_PARTICLE_FX_NON_LOOPED_ON_ENTITY_BONE", 0x57CE_79C1_E5D7_7DA6),
    ];
    /// GET_CURRENT_PED_WEAPON_ENTITY_INDEX (ped, 0) -> entity.
    const IN_HAND: u64 = 0x650F_4A03_C4C6_F56C;

    /// One call: which native, when, and its first cells.
    #[derive(Clone, Copy)]
    struct Call(usize, f64, [u64; 7]);
    static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

    unsafe extern "C" fn called(id: u64, cells: *const u64, many: i32, _: *const u64) {
        let Some(which) = NATIVES.iter().position(|n| n.1 == id) else { return };
        if cells.is_null() || !HELD.load(Relaxed) {
            return;
        }
        // SAFETY: that many cells, by contract.
        let given = std::array::from_fn(|i| if (i as i32) < many { unsafe { *cells.add(i) } } else { 0 });
        if let Ok(mut calls) = CALLS.try_lock()
            && calls.len() < 256
        {
            calls.push(Call(which, now(), given));
        }
    }

    pub(super) fn watch(api: &Api) {
        for (_, id) in NATIVES.iter().filter(|n| !crate::vh::slow() && api.has(n.1)) {
            let _ = api.watch(*id, called);
        }
    }

    /// Reports the calls since the last frame: all calls for the detector's own object, and the first ones of each
    /// native for any object.
    pub(super) fn tell(api: &Api, at: f64) {
        static TOLD: [[AtomicU32; 2]; NATIVES.len()] = [const { [const { AtomicU32::new(0) }; 2] }; NATIVES.len()];
        let calls = std::mem::take(&mut *locked(&CALLS));
        if calls.is_empty() || !api.has(crate::ammo::PLAYER_PED_ID) || !api.has(IN_HAND) {
            return;
        }
        let player = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
        let own = api.ask(IN_HAND, &[player[0], player[1], 0]);
        for Call(which, then, given) in calls {
            // An entity takes two cells and is the first or the second parameter.
            let its = own != [0; 2] && given.windows(2).any(|two| two == own);
            if TOLD[which][usize::from(its)].fetch_add(1, Relaxed) < if its { 60 } else { 10 } {
                let given: Vec<String> = given.iter().map(|c| format!("{c:X}")).collect();
                super::tell(format_args!("{}{} ({}), {:.0} ms ago", NATIVES[which].0, if its { " of the detector" } else { "" }, given.join(" "), 1000.0 * (at - then)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference values measured in the game: the states of the lamp, each with its number of frames at 30 frames per
    /// second, the times of the tones (s), the time of the first frame on the same clock (determined to within two
    /// frames), the periods in which the detector is aimed, and the time from which on there is a signal.
    struct Recording {
        lamp: &'static [(Lamp, usize)],
        tones: &'static [f64],
        first: f64,
        aimed: &'static [(f64, f64)],
        signal: f64,
    }
    use Lamp::{Green as G, Off as O, Red as R};

    /// Search: a signal is found, then the player stands still. The detector is lowered between the two periods of
    /// aiming.
    const SEARCHES: Recording = Recording {
        lamp: &[(R, 18), (O, 21), (R, 33), (G, 17), (O, 55), (G, 19), (O, 47)],
        tones: &[9.432, 11.865, 14.707],
        first: 7.068,
        aimed: &[(0.0, 7.690), (8.090, 99.0)],
        signal: 9.40,
    };
    /// Approach to a find: intervals from 0.45 to 0.13 s.
    const APPROACHES: Recording = Recording {
        lamp: &[
            (O, 9), (G, 6), (O, 31), (G, 5), (O, 7), (G, 6), (O, 6), (G, 7), (O, 6), (G, 7), (O, 7), (G, 6), (O, 7), (G, 6), (O, 6), (G, 5), (O, 6), (G, 5), (O, 5), (G, 5),
            (O, 5), (G, 5), (O, 4), (G, 5), (O, 4), (G, 5), (O, 3), (G, 4), (O, 3), (G, 4), (O, 2), (G, 5), (O, 2), (G, 4), (O, 2), (G, 4), (O, 1), (G, 4), (O, 1), (G, 4),
            (O, 1), (G, 4), (O, 1), (G, 4), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 2), (O, 2), (G, 3), (O, 1), (G, 2), (O, 2), (G, 2), (O, 2), (G, 2),
            (O, 2), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 2), (O, 2), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3), (O, 1), (G, 3),
            (O, 1), (G, 3), (O, 1), (G, 3),
        ],
        // The tone at 27.604 s is derived from the lamp and from the intervals.
        tones: &[
            17.273, 18.062, 18.633, 19.396, 19.833, 20.261, 20.708, 21.129, 21.572, 21.999, 22.404, 22.767, 23.104, 23.434, 23.743, 24.031, 24.303, 24.527, 24.761, 24.969, 25.172, 25.332, 25.503,
            25.668, 25.833, 25.999, 26.143, 26.261, 26.399, 26.537, 26.671, 26.804, 26.943, 27.060, 27.193, 27.337, 27.471, 27.604, 27.727, 27.860, 27.999, 28.137, 28.271, 28.404, 28.527, 28.660,
        ],
        first: 18.362,
        aimed: &[(0.0, 18.800), (19.330, 99.0)],
        signal: 0.0,
    };

    /// The state of the lamp for each frame: the reference, and the state derived from the same tones. `scored`: the
    /// rating of the signal is available; otherwise the signal is derived from the tones.
    fn compare(of: &Recording, scored: bool, follows: Follows) -> Vec<(Lamp, Lamp)> {
        let (mut state, mut tones, mut shown) = (Detector::NEW, of.tones.iter().peekable(), Vec::new());
        let frames: Vec<Lamp> = of.lamp.iter().flat_map(|&(lamp, n)| std::iter::repeat_n(lamp, n)).collect();
        // The script's frames, starting five seconds before the first frame of the reference.
        let (mut at, mut next) = (of.first - 5.0, 0);
        while next < frames.len() {
            at += FRAME;
            // A tone is detected 55 ms before it is felt, in the frame after it was started.
            let tone = tones.next_if(|t| **t - LAG <= at).is_some();
            let aims = of.aimed.iter().any(|a| (a.0..a.1).contains(&at));
            state.step(at, aims, scored.then_some(if at >= of.signal - LAG { 0.3 } else { 0.0 }), tone);
            while next < frames.len() && of.first + next as f64 * FRAME < at + FRAME {
                let picture = of.first + next as f64 * FRAME;
                shown.push((frames[next], state.lamp(picture, follows).unwrap_or(Lamp::Off)));
                next += 1;
            }
        }
        shown
    }

    /// Number of frames that differ. Frames next to a change of the lamp are not counted, as the reference is accurate
    /// to one frame.
    fn wrong(shown: &[(Lamp, Lamp)]) -> usize {
        (0..shown.len()).filter(|&i| {
            let near = |by: isize| i.checked_add_signed(by).and_then(|j| shown.get(j)).is_some_and(|s| s.0 == shown[i].1);
            shown[i].0 != shown[i].1 && !near(-1) && !near(1)
        }).count()
    }

    #[test]
    fn the_lamp_of_both_measured_courses_is_reproduced() {
        for (of, name) in [(&SEARCHES, "search"), (&APPROACHES, "approach")] {
            for scored in [true, false] {
                let shown = compare(of, scored, Follows::Exactly);
                let (all, equal) = (shown.len(), shown.iter().filter(|s| s.0 == s.1).count());
                println!("{name}, scoring {scored}: {equal} of {all} frames equal, {} off by more than one frame", wrong(&shown));
                assert!(wrong(&shown) == 0 && equal * 100 >= all * 96, "{name} {scored}: {equal} of {all}, {}", wrong(&shown));
            }
        }
    }

    /// Every flash of the lamp is reproduced, up to the highest rate.
    #[test]
    fn no_flash_is_lost() {
        let flashes = |shown: &[(Lamp, Lamp)], which: fn(&(Lamp, Lamp)) -> Lamp| shown.windows(2).filter(|two| which(&two[0]) != G && which(&two[1]) == G).count();
        let shown = compare(&APPROACHES, true, Follows::Exactly);
        let (lamp, model) = (flashes(&shown, |s| s.0), flashes(&shown, |s| s.1));
        assert_eq!((lamp, model), (42, 42));
    }

    /// Never more than 3 flashes per second, and lit without a gap while the tones are fast.
    #[test]
    fn slow_following_stays_under_three_flashes_a_second() {
        let shown = compare(&APPROACHES, true, Follows::Slowly);
        let starts: Vec<usize> = (1..shown.len()).filter(|&i| shown[i - 1].1 != G && shown[i].1 == G).collect();
        assert!(starts.windows(4).all(|w| w[3] - w[0] >= 30), "{starts:?}");
        assert!(starts.len() > 6 && shown[160..300].iter().all(|s| s.1 == G), "{starts:?}");
    }

    #[test]
    fn the_on_time_follows_the_interval() {
        // On-times (s) measured for intervals (s) to the next tone.
        for (interval, on) in [(2.843, 0.65), (2.433, 0.56), (0.447, 0.21), (0.421, 0.20), (0.363, 0.16), (0.330, 0.16), (0.272, 0.16), (0.224, 0.125), (0.165, 0.125), (0.135, 0.10)] {
            assert!((on_time(interval) - on).abs() < 0.034, "{interval}: {:.3} instead of {on}", on_time(interval));
        }
        assert!([0.0, 0.01, 0.05, 99.0].iter().all(|i| (0.01..=0.72).contains(&on_time(*i))));
    }

    #[test]
    fn nothing_is_shown_unless_the_detector_is_aimed() {
        let mut state = Detector::NEW;
        assert_eq!(state.lamp(1.0, Follows::Exactly), None);
        state.step(1.0, false, Some(0.5), true);
        assert_eq!(state.lamp(1.1, Follows::Exactly), None);
        state.step(2.0, true, Some(0.0), false);
        assert_eq!((state.lamp(2.05, Follows::Exactly), state.lamp(2.1, Follows::Exactly)), (Some(O), Some(O)), "raised");
        (0..40).for_each(|n| _ = state.step(2.0 + f64::from(n) * FRAME, true, Some(0.0), false));
        assert_eq!(state.lamp(3.3, Follows::Exactly), Some(R));
        state.step(3.4, false, Some(0.0), false);
        assert_eq!(state.lamp(3.41, Follows::Exactly), None);
    }

    /// The lamp stays red until the first tone, and turns red again once the signal is lost.
    #[test]
    fn a_signal_begins_with_a_tone_and_ends_red() {
        let mut state = Detector::NEW;
        let mut run = |from: i32, to: i32, score: f32, tone: Option<i32>| -> Vec<Lamp> {
            (from..to).map(|n| {
                let at = f64::from(n) * FRAME;
                state.step(at, true, Some(score), tone == Some(n));
                state.lamp(at + 0.5 * FRAME, Follows::Exactly).unwrap()
            }).collect()
        };
        assert!(run(0, 60, 0.0, None)[15..].iter().all(|l| *l == R));
        let found = run(60, 90, 0.2, Some(62));
        let green = found.iter().position(|l| *l == G).unwrap();
        assert!((3..=5).contains(&green) && found[..green].iter().all(|l| *l == R) && found[29] == O, "{found:?}");
        let lost = run(90, 100, 0.0, None);
        assert!(lost[4..].iter().all(|l| *l == R), "{lost:?}");
        // A signal without a tone: red for a moment, then off.
        let silent = run(100, 130, 0.01, None);
        assert!(silent[0] == R && silent[10..].iter().all(|l| *l == O), "{silent:?}");
    }

    #[test]
    fn a_new_handle_is_a_new_tone() {
        let mut tones = Tones([0; 16], 0);
        assert!(!tones.new([].into_iter()) && tones.new([5].into_iter()) && !tones.new([5].into_iter()));
        // Two overlap at the fastest rate.
        assert!(tones.new([5, 6].into_iter()) && !tones.new([5, 6].into_iter()) && !tones.new([6].into_iter()) && tones.new([6, 7].into_iter()));
        assert!((100..200).all(|n| tones.new([n, n + 1].into_iter())));
    }

    /// The best rating within a frame is kept.
    #[test]
    fn the_best_score_counts() {
        let give = |score: f32| unsafe { scored(SCORE, std::ptr::null(), 0, &u64::from(score.to_bits())) };
        (BEST.store(0, Relaxed), SCORES.store(0, Relaxed));
        [0.0, 0.31, 0.12, f32::NAN, -4.0].into_iter().for_each(give);
        unsafe { scored(SCORE, std::ptr::null(), 0, std::ptr::null()) };
        assert_eq!((f32::from_bits(BEST.swap(0, Relaxed)), SCORES.swap(0, Relaxed)), (0.31, 4));
    }
}
