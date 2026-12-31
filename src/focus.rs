//! Script side of the heartbeat in Focus, the slow motion that the player starts with L3 + R3. haptics/heart.rs
//! generates the beats.
//!
//! The title slows its time down to 40% in Focus, and to 15% while the player aims a gun in it, with or without a scope.
//! The weapon wheel and some kills slow it down to 10%. The speed is derived from the title's two clocks (pace.rs).
//! Focus with an aimed gun is recognized by either of:
//!
//! - The title's flag of an active ability, as soon as its time is slow at all. A flag that is set at normal speed belongs
//!   to another ability and is ignored.
//! - A steady speed of 15% in two consecutive periods of 80 ms, without that flag.
//!
//! Further conditions: a gun in hand, not in a vehicle, the title's aim input, L1 released (weapon wheel), the picture of
//! the player's own camera, and no cutscene. A paused game runs no script; the beats end without its reports.
//!
//! Focus as a whole, aimed or not, on foot or in a vehicle, begins with the title's flag and lasts as long as the title's
//! time remains slow, as the title withdraws the flag before the end. The weapon wheel only interrupts it.
//!
//! The light bar shows Focus as a whole as well, and how much of it is left (light.rs).

use std::ops::RangeInclusive;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::loader::peek;
use crate::pace::{TIMER, UNSCALED};
use crate::vh::Api;

/// IS_SPECIAL_ABILITY_ACTIVE (ped, slot) -> bool. A ped has two slots, 0 and 1.
const ABILITY: u64 = 0x8256_9A0F_4E9D_DC34;
/// GET_CONTROL_NORMAL (pad 0, control) -> float, and the control INPUT_AIM (shot.rs).
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const AIM: u64 = 0xF84F_A74F;
/// IS_FIRST_PERSON_AIM_CAM_ACTIVE () -> bool: the player looks through the scope of the gun (magic.rs).
const SCOPE: u64 = 0xB491_3DED_09CE_CB3A;
/// IS_GAMEPLAY_CAM_RENDERING () -> bool: false while the camera of a kill or of the player's death is shown.
const OWN_CAMERA: u64 = 0xB7CB_1BED_799F_158E;

/// _GET_PLAYER_SPECIAL_ABILITY_METER (ped, slot) -> float: how much of an ability is left, in the unit of the title. Focus is
/// that of the first slot.
const METER: u64 = 0xCB46_5154_10D6_6217;
/// The abilities of a ped are a component of this type; offset of the address of the first slot's ability in it. Offsets in an
/// ability: its two maximum values, the second one if it is above 0, then the value that [`METER`] returns; and flags, of which
/// `SHARED` marks an ability that uses the meter of another one.
const ABILITIES: usize = 0x41;
const FIRST: usize = 0x70;
const AMOUNTS: usize = 0x40;
const FLAGS: usize = 0xAC;
const SHARED: u8 = 0x10;

/// Values of the option (settings.rs).
const THROUGH_A_SCOPE: u8 = 1;
const EVERY_GUN: u8 = 2;
const ALWAYS: u8 = 3;

/// Length of a period over which the speed is measured (ms). The clocks have a resolution of 1 ms, so the error is 1.3%.
const PERIOD: u32 = 80;
/// Speed of the title's time, as a share of the normal one: while aiming in Focus, without the title's flag; largest
/// difference between two consecutive periods; as long as that state lasts; and with the title's flag.
const AIMED: RangeInclusive<f32> = 0.125..=0.185;
const STEADY: f32 = 0.03;
const STILL: RangeInclusive<f32> = 0.115..=0.24;
const SLOWED: RangeInclusive<f32> = 0.115..=0.60;
/// Speed while Focus is not aimed.
const UNAIMED: RangeInclusive<f32> = 0.35..=0.45;
/// An ability that is active for this long (ms) at more than this speed is not Focus.
const OTHER_ABILITY: u32 = 500;
const NORMAL_SPEED: f32 = 0.9;
/// No beat for this long after a round (ms).
const AFTER_A_ROUND: u64 = 450;

/// Readings of the title's two clocks.
struct Clocks {
    /// Time of the game and of the frames (ms), at least `APART` apart, and the place of the latest one.
    read: [[u32; 2]; Self::MANY],
    last: usize,
    many: usize,
}

impl Clocks {
    /// Number of readings; and the minimum distance of two (ms). Together they cover two periods.
    const MANY: usize = 32;
    const APART: u32 = 8;
    /// A gap of this length between two readings (ms) starts a new series.
    const GAP: u32 = 500;
    const NEW: Self = Self { read: [[0; 2]; Self::MANY], last: 0, many: 0 };

    /// Adds a reading. Returns the speed of the title's time in the last period and in the one before it, if known.
    fn step(&mut self, now: [u32; 2]) -> [Option<f32>; 2] {
        let since = |then: [u32; 2]| now[1].wrapping_sub(then[1]);
        if self.many > 0 && since(self.read[self.last]) > Self::GAP {
            self.many = 0;
        }
        if self.many == 0 || since(self.read[self.last]) >= Self::APART {
            self.last = (self.last + 1) % Self::MANY;
            self.read[self.last] = now;
            self.many = (self.many + 1).min(Self::MANY);
        }
        // The latest reading that is a whole period older.
        let before = |of: [u32; 2]| {
            let mut latest_first = (0..self.many).map(|n| self.read[(self.last + Self::MANY - n) % Self::MANY]);
            latest_first.find(|then| (PERIOD..=Self::GAP).contains(&of[1].wrapping_sub(then[1])))
        };
        let speed = |from: [u32; 2], to: [u32; 2]| to[0].wrapping_sub(from[0]) as f32 / to[1].wrapping_sub(from[1]) as f32;
        let one = before(now);
        let two = one.and_then(before);
        [one.map(|one| speed(one, now)), one.zip(two).map(|(one, two)| speed(two, one))]
    }
}

/// State read in one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seen {
    /// The title's clocks (ms): the game's time, and that of the frames.
    clocks: [u32; 2],
    /// Whether the player aims a gun, in the picture of the player's own camera; and the title's flag for each slot.
    aims: bool,
    slots: [bool; 2],
    /// The picture is that of the player's own camera, and no cutscene plays.
    own: bool,
}

struct Focus {
    clocks: Clocks,
    /// The player aims in Focus.
    on: bool,
    /// Focus is active, aimed or not; and the weapon wheel has interrupted it.
    any: bool,
    held: bool,
    /// The clock of the frames at the last frame (ms); and for each slot, how long its flag has been set at normal speed
    /// (ms).
    at: u32,
    normal: [u32; 2],
    /// The last measured speeds, for the log.
    speeds: [Option<f32>; 2],
}

impl Focus {
    const NEW: Self = Self { clocks: Clocks::NEW, on: false, any: false, held: false, at: 0, normal: [0; 2], speeds: [None; 2] };

    /// One frame. Returns whether the player aims in Focus.
    fn step(&mut self, seen: Seen) -> bool {
        self.speeds = self.clocks.step(seen.clocks);
        let passed = seen.clocks[1].wrapping_sub(std::mem::replace(&mut self.at, seen.clocks[1])).min(Clocks::GAP);
        let normal = self.speeds[0].is_some_and(|speed| speed > NORMAL_SPEED);
        for (time, set) in self.normal.iter_mut().zip(seen.slots) {
            *time = if !set { 0 } else if normal { time.saturating_add(passed) } else { *time };
        }
        let ability = self.normal.iter().zip(seen.slots).any(|(time, set)| set && *time < OTHER_ABILITY);
        self.on = match self.speeds {
            [Some(now), _] if seen.aims && ability => SLOWED.contains(&now),
            [Some(now), _] if seen.aims && self.on => STILL.contains(&now),
            [Some(now), Some(before)] if seen.aims => AIMED.contains(&now) && AIMED.contains(&before) && (now - before).abs() <= STEADY,
            _ => false,
        };
        let wheel = self.speeds[0].is_some_and(|now| now < *SLOWED.start());
        self.held = !normal && (self.held || self.any && wheel);
        self.any = self.on
            || seen.own
                && match self.speeds {
                    [Some(now), _] if ability || self.any => SLOWED.contains(&now),
                    [Some(now), Some(before)] if self.held => UNAIMED.contains(&now) && (now - before).abs() <= STEADY,
                    _ => false,
                };
        self.on
    }
}

/// Whether the option selects this moment. `aims`: the player aims a gun in Focus, `scope`: through its scope; `any`: Focus
/// is active.
fn chosen(option: u8, aims: bool, scope: bool, any: bool) -> bool {
    match option {
        THROUGH_A_SCOPE => aims && scope,
        EVERY_GUN => aims,
        ALWAYS => any,
        _ => false,
    }
}

/// Reads the state of one frame. `l1`: whether it is held, which opens the weapon wheel; `l2`: how far it is pressed;
/// `always`: Focus counts without an aimed gun as well. None: nothing can be recognized, as a clock is missing, or as the
/// player has no gun in hand or is in a vehicle and only aiming counts.
fn read(api: &Api, player: [u64; 2], l1: bool, l2: u8, always: bool) -> Option<Read> {
    let gun = crate::title::gun().1 && !crate::title::driving();
    if !gun && !always || ![TIMER, UNSCALED].iter().all(|&id| api.has(id)) {
        return None;
    }
    let (input, own) = (input(api, l2), own_camera(api));
    let aims = gun && input && !l1 && own;
    let slots = [0, 1].map(|slot| yes(api, ABILITY, &[player[0], player[1], slot]));
    let clocks = [TIMER, UNSCALED].map(|id| api.ask(id, &[])[0] as u32);
    Some(Read { seen: Seen { clocks, aims, slots, own }, scope: aims && yes(api, SCOPE, &[]), input })
}

fn yes(api: &Api, id: u64, cells: &[u64]) -> bool {
    api.has(id) && api.ask(id, cells)[0] & 0xFF != 0
}

/// Whether the title's aim input is active; `l2`: how far it is pressed.
fn input(api: &Api, l2: u8) -> bool {
    if api.has(NORMAL) { f32::from_bits(api.ask(NORMAL, &[0, AIM])[0] as u32) > 0.0 } else { l2 >= 128 }
}

/// Whether the picture is that of the player's own camera, and no cutscene plays.
fn own_camera(api: &Api) -> bool {
    (!api.has(OWN_CAMERA) || yes(api, OWN_CAMERA, &[])) && !crate::haptics::scenes::plays()
}

/// Whether the player aims a gun, in Focus or not, under the same conditions: not in a vehicle, L1 released, and the picture
/// of the player's own camera.
pub(crate) fn aims(api: &Api) -> bool {
    let (l1, [l2, _]) = crate::pad::for_triggers();
    crate::title::gun().1 && !crate::title::driving() && !l1 && input(api, l2) && own_camera(api)
}

/// Whether the hearts pause while the player aims: during a reload, and for a moment after a round.
pub(crate) fn waits() -> bool {
    crate::ammo::loading() || crate::shot::last_round().is_some_and(|(ago, _)| ago < Duration::from_millis(AFTER_A_ROUND))
}

/// What [`read`] returns: the state for [`Focus::step`]; whether the player looks through the scope; and for the log, the
/// title's aim input.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Read {
    seen: Seen,
    scope: bool,
    input: bool,
}

/// The amount of Focus that is left, as a share of its maximum (0 to 1). `meter`: the value that the title returns for it. None:
/// the maximum is not known, or belongs to another value.
fn share(base: usize, meter: f32) -> Option<f32> {
    let ability = peek::<usize>(crate::ground::player_component(base, ABILITIES)?.wrapping_add(FIRST)).filter(|at| *at != 0)?;
    let [first, second, now] = peek::<[f32; 3]>(ability.wrapping_add(AMOUNTS))?;
    let own = peek::<u8>(ability.wrapping_add(FLAGS))? & SHARED == 0;
    let most = if second > 0.0 { second } else { first };
    (own && most > 0.0 && (now - meter).abs() <= 0.02 * most && (0.0..=1.01).contains(&(now / most))).then(|| (now / most).min(1.0))
}

/// Focus as last reported by the script, for the light bar: the time (ms), and how much is left (percent; 255: not known). 0: it is
/// not active.
static LEFT: AtomicU64 = AtomicU64::new(0);
/// Time after the last report from which on Focus no longer counts as active (ms): the pause menu stops the script.
const STALE: u64 = 250;

/// While Focus is active: how much of it is left, in percent, if known.
pub(crate) fn left() -> Option<Option<u8>> {
    let is = LEFT.load(Relaxed);
    // SAFETY: only reads the clock.
    let ago = unsafe { GetTickCount64() }.saturating_sub(is >> 8);
    (is != 0 && ago < STALE).then_some(Some(is as u8).filter(|left| *left <= 100))
}

fn tells(api: &Api, player: [u64; 2], active: bool) {
    let left = || {
        let meter = f32::from_bits(if api.has(METER) { api.ask(METER, &[player[0], player[1], 0])[0] as u32 } else { return u8::MAX });
        let share = share(crate::title::base(), meter);
        static TOLD: AtomicU32 = AtomicU32::new(u32::MAX);
        let tenth = share.map_or(99, |share| (10.0 * share).round() as u32);
        if TOLD.swap(tenth, Relaxed) != tenth && crate::haptics::measure::ON {
            tracing::info!("focus: {meter:.3} left, a share of {share:.2?}");
        }
        share.map_or(u8::MAX, |share| (100.0 * share).round() as u8)
    };
    // SAFETY: only reads the clock.
    LEFT.store(if active { (unsafe { GetTickCount64() } << 8) | u64::from(left()) } else { 0 }, Relaxed);
}

/// Whether the speed of the title's time and Focus are needed: for the heartbeat, for the light bar, or for the second stage of L2.
pub(crate) fn wanted() -> bool {
    crate::haptics::heart::focus_enabled() || crate::settings::focus_light() || crate::settings::aim_focus() || timed()
}

/// Whether something is timed by the game's time ([`crate::pace::event_ms`]): flashes of the light bar, or the heat of the
/// brakes.
fn timed() -> bool {
    crate::settings::brake_fade() > 0 || crate::light::Flash::ALL.into_iter().any(crate::settings::flash_light)
}

/// Called by the script once per frame while Focus is [`wanted`].
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    static FOCUS: Mutex<Focus> = Mutex::new(Focus::NEW);
    let mut focus = FOCUS.lock().unwrap_or_else(|e| e.into_inner());
    let (l1, [l2, _]) = crate::pad::for_triggers();
    let option = if crate::haptics::heart::focus_enabled() { crate::settings::haptics_focus() } else { 0 };
    // The light bar and the second stage of L2 (second.rs) need Focus as a whole.
    let light = crate::settings::focus_light() || crate::settings::aim_focus();
    let Some(is) = read(api, player, l1, l2, option == ALWAYS || light || timed()) else {
        *focus = Focus::NEW;
        return rest();
    };
    let on = focus.step(is.seen);
    crate::pace::goes(focus.speeds[0]);
    tells(api, player, light && focus.any);
    let felt = chosen(option, on, is.scope, focus.any);
    crate::haptics::heart::focus(felt.then_some(!waits()));
    if crate::haptics::measure::ON {
        logs(&focus, [focus.any, felt, is.seen.aims, is.input, is.scope, l1, is.seen.slots[0], is.seen.slots[1]], l2);
    }
}

/// Called by the script instead of [`poll`] while there is nothing to recognize.
pub(crate) fn rest() {
    crate::haptics::heart::focus(None);
    crate::pace::goes(None);
    LEFT.store(0, Relaxed);
}

/// Diagnostic builds: a line for each change of the title's flag or of the result, and for each change while the title's
/// time is slow.
fn logs(focus: &Focus, now: [bool; 8], l2: u8) {
    static LAST: Mutex<[bool; 8]> = Mutex::new([false; 8]);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let slow = focus.speeds[0].is_some_and(|speed| speed < 0.8);
    let told = |i: &usize| slow || matches!(i, 0 | 1 | 6 | 7);
    if !(0..now.len()).filter(told).any(|i| now[i] != last[i]) || LINES.fetch_add(1, Relaxed) >= 300 {
        return;
    }
    *last = now;
    let [on, felt, aims, input, scope, l1, first, second] = now.map(u8::from);
    let [speed, before] = focus.speeds.map(|speed| speed.map_or(-1.0, |speed| 100.0 * speed));
    tracing::info!("focus: on {on}, beats {felt}; time at {speed:.0}%, before {before:.0}%; ability {first} {second}; aims {aims}, input {input}, L2 {l2}, scope {scope}, L1 {l1}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates the title's clocks and the frames of the script.
    struct Game {
        focus: Focus,
        /// Time (ms) of the game and of the frames, as the title counts them, and the length of a frame.
        clocks: [f64; 2],
        frame: f64,
        /// Speed of the title's time.
        speed: f64,
        /// Whether the title reports its flag; and whether another ability is active all the time.
        flag: bool,
        other: bool,
    }

    impl Game {
        fn new(fps: f64, flag: bool) -> Self {
            // Close to the end of the range, so that both clocks overflow.
            Self { focus: Focus::NEW, clocks: [f64::from(u32::MAX) - 700.0, f64::from(u32::MAX) - 300.0], frame: 1000.0 / fps, speed: 1.0, flag, other: false }
        }

        /// Runs for `ms`; the speed of the title's time changes linearly to `speed` within `blend` ms. Returns when
        /// aiming in Focus was recognized for the first time (ms), and in how many frames of all.
        fn goes(&mut self, ms: f64, speed: f64, blend: f64, aims: bool, ability: bool) -> (Option<f64>, usize, usize) {
            let (from, mut at, mut first, mut count, mut all) = (self.speed, 0.0, None, 0, 0);
            while at < ms {
                // The title limits the length of a very long frame on both clocks.
                let counted = self.frame.min(100.0);
                at += self.frame;
                self.speed = if at >= blend { speed } else { from + (speed - from) * at / blend };
                self.clocks = [self.clocks[0] + counted * self.speed, self.clocks[1] + counted];
                let clocks = self.clocks.map(|ms| (ms as u64 % (1 << 32)) as u32);
                all += 1;
                if self.focus.step(Seen { clocks, aims, slots: [ability && self.flag, self.other], own: true }) {
                    count += 1;
                    first.get_or_insert(at);
                }
            }
            (first, count, all)
        }
    }

    const FPS: [f64; 7] = [15.0, 24.0, 30.0, 37.0, 60.0, 144.0, 400.0];

    /// Aiming, then Focus; and Focus, then aiming. With and without the title's flag, recognition takes less than 0.4 s
    /// from 24 frames per second on, and ends within 0.2 s.
    #[test]
    fn aiming_in_slow_motion_is_recognized() {
        for (fps, flag) in FPS.into_iter().flat_map(|fps| [(fps, true), (fps, false)]) {
            let mut game = Game::new(fps, flag);
            assert_eq!(game.goes(1500.0, 1.0, 0.0, true, false).1, 0, "{fps}: normal speed");
            let (first, count, all) = game.goes(4000.0, 0.15, 60.0, true, true);
            let limit = if flag { 200.0 } else { 400.0 };
            assert!(first.is_some_and(|at| fps < 20.0 || at <= limit) && count + (0.4 * fps) as usize + 3 >= all, "{fps} {flag}: {first:?}, {count} of {all}");
            // The title's time returns to normal within a second.
            let (_, count, _) = game.goes(1500.0, 1.0, 900.0, true, false);
            assert!(count as f64 * game.frame <= 200.0 + game.frame, "{fps} {flag}: {count} frames after the end");
            // Not aimed at first: 40%.
            assert_eq!(game.goes(1000.0, 0.4, 100.0, false, true).1, 0);
            let (first, ..) = game.goes(2000.0, 0.15, 200.0, true, true);
            assert!(first.is_some_and(|at| fps < 20.0 || at <= if flag { 100.0 } else { 500.0 }), "{fps} {flag}: {first:?}");
            // L2 released.
            assert_eq!(game.goes(1000.0, 0.4, 200.0, false, true).1, 0);
        }
    }

    /// The weapon wheel and the moment after a kill: 10%, with fast and slow transitions. The same during Focus.
    #[test]
    fn other_slow_motion_is_not_focus() {
        for (fps, blend) in FPS.into_iter().flat_map(|fps| [0.0, 80.0, 250.0, 700.0].map(|blend| (fps, blend))) {
            let mut game = Game::new(fps, false);
            game.goes(500.0, 1.0, 0.0, true, false);
            assert_eq!(game.goes(1000.0, 0.10, blend, true, false).1, 0, "{fps} {blend}: begins");
            assert_eq!(game.goes(1000.0, 1.0, blend, true, false).1, 0, "{fps} {blend}: ends");
            // Focus without aiming, the camera of a kill (not the player's own one) and of the player's death.
            for speed in [0.40, 0.15, 0.20] {
                assert_eq!(game.goes(1000.0, speed, blend, false, true).1, 0, "{fps} {blend} {speed}");
            }
            game.goes(1000.0, 1.0, 100.0, true, false);
            assert!(game.goes(1000.0, 0.15, 60.0, true, false).1 > 0);
            let (_, count, _) = game.goes(1000.0, 0.10, 80.0, true, false);
            assert!(count as f64 * game.frame <= 120.0 + 2.0 * game.frame, "{fps}: {count} frames of the wheel");
        }
    }

    /// The title's flag alone is not sufficient: an ability can be active without slow motion.
    #[test]
    fn an_ability_without_slow_motion_is_not_focus() {
        for fps in FPS {
            let mut game = Game::new(fps, true);
            assert_eq!((game.goes(2000.0, 1.0, 0.0, true, true).1, game.goes(2000.0, 0.8, 100.0, true, true).1), (0, 0), "{fps}");
            // The weapon wheel during Focus.
            assert_eq!(game.goes(100.0, 0.10, 0.0, false, true).1, 0);
            assert_eq!(game.goes(1000.0, 0.10, 0.0, true, true).1, 0);
            // Another ability is active all the time: the moment after a kill is not Focus, and Focus is recognized as before.
            for flag in [false, true] {
                let mut game = Game { other: true, ..Game::new(fps, flag) };
                game.goes(1500.0, 1.0, 0.0, false, false);
                for blend in [0.0, 100.0, 300.0] {
                    assert_eq!((game.goes(1000.0, 0.10, blend, true, false).1, game.goes(1500.0, 1.0, blend, true, false).1), (0, 0), "{fps} {blend}");
                }
                assert!(game.goes(2000.0, 0.15, 60.0, true, true).0.is_some_and(|at| fps < 20.0 || at <= 400.0), "{fps} {flag}");
            }
        }
    }

    /// After a pause or a loaded save the clocks jump, and low frame rates alone are not slow motion.
    #[test]
    fn jumps_of_the_clocks_and_long_frames_are_not_focus() {
        for by in [[0.0, 0.0], [0.0, 5000.0], [90_000.0, 90_000.0], [-60_000.0, 400.0]] {
            let mut game = Game::new(30.0, false);
            game.goes(500.0, 1.0, 0.0, true, false);
            game.clocks = [game.clocks[0] + by[0], game.clocks[1] + by[1]];
            assert_eq!(game.goes(1000.0, 1.0, 0.0, true, false).1, 0, "{by:?}");
        }
        for fps in [3.0, 8.0, 12.0] {
            assert_eq!(Game::new(fps, false).goes(5000.0, 1.0, 0.0, true, false).1, 0, "{fps}");
        }
    }

    /// State of the title in one frame.
    #[derive(Clone, Copy)]
    struct World {
        /// Speed of its time; the aim input; the player's own camera; the scope; and the slot of the active ability.
        speed: f64,
        input: bool,
        own_camera: bool,
        scope: bool,
        slot: Option<u64>,
        /// Natives that the title does not have.
        lacks: &'static [u64],
    }

    /// Plays one second of `world` at 30 frames per second. Returns in how many frames aiming in Focus is recognized, and
    /// in how many of these through a scope.
    fn second(world: World, l1: bool, l2: u8) -> (usize, usize) {
        let clocks = std::sync::Arc::new(Mutex::new([5000.0f64, 9000.0]));
        let of = clocks.clone();
        let api = crate::vh::fake::game(Box::new(move |id, cells| {
            let flag = |yes: bool| Some([u64::from(yes), 0]);
            match (id, cells) {
                (TIMER, []) => Some([of.lock().unwrap()[0] as u64, 0]),
                (UNSCALED, []) => Some([of.lock().unwrap()[1] as u64, 0]),
                (NORMAL, [0, AIM]) => Some([f32::to_bits(if world.input { 0.7 } else { 0.0 }).into(), 0]),
                (OWN_CAMERA, []) => flag(world.own_camera),
                (SCOPE, []) => flag(world.scope),
                (ABILITY, [7, 1, slot @ (0 | 1)]) => flag(world.slot == Some(*slot)),
                _ => panic!("{id:x} {cells:?}"),
            }
        }));
        let api = crate::vh::fake::lacks(api, world.lacks);
        let (mut focus, mut count) = (Focus::NEW, (0, 0));
        for _ in 0..30 {
            {
                let mut clocks = clocks.lock().unwrap();
                *clocks = [clocks[0] + 33.3 * world.speed, clocks[1] + 33.3];
            }
            let is = read(&api, [7, 1], l1, l2, false);
            let on = is.is_some_and(|is| focus.step(is.seen));
            count = (count.0 + usize::from(on), count.1 + usize::from(on && is.unwrap().scope));
        }
        count
    }

    /// The conditions besides the speed of the title's time: a gun, on foot, the aim input, no weapon wheel, no other
    /// camera, no cutscene.
    #[test]
    fn only_an_aimed_gun_in_the_players_own_view_counts() {
        use crate::trigger::group;
        let hold = |of: u32| crate::title::as_if(false, (0x2F82_4957, of), [None; 2]);
        hold(group::SNIPER);
        let aims = World { speed: 0.15, input: true, own_camera: true, scope: true, slot: Some(0), lacks: &[] };
        let (all, scoped) = second(aims, false, 255);
        assert!(all >= 25 && scoped == all, "{all} {scoped}");
        // Without a scope; the other slot; without the title's flag; and with natives missing.
        assert_eq!(second(World { scope: false, ..aims }, false, 255), (all, 0));
        assert_eq!(second(World { slot: Some(1), ..aims }, false, 255), (all, all));
        assert!(second(World { slot: None, ..aims }, false, 255).0 >= 22);
        assert!(second(World { lacks: &[ABILITY, OWN_CAMERA, NORMAL], ..aims }, false, 255).0 >= 22);
        assert_eq!(second(World { lacks: &[NORMAL], ..aims }, false, 40), (0, 0));
        assert_eq!(second(World { lacks: &[UNSCALED], ..aims }, false, 255), (0, 0));
        // Not aimed: 40%. The weapon wheel, with and without the reports of the controller. The camera of a kill.
        assert_eq!(second(World { input: false, speed: 0.40, ..aims }, false, 0), (0, 0));
        assert_eq!((second(aims, true, 255), second(World { speed: 0.10, slot: None, ..aims }, false, 255)), ((0, 0), (0, 0)));
        assert_eq!(second(World { own_camera: false, ..aims }, false, 255), (0, 0));
        assert_eq!(second(World { speed: 1.0, ..aims }, false, 255), (0, 0));
        // A cutscene, a vehicle, no gun.
        crate::stage::as_if(true);
        assert_eq!(second(aims, false, 255), (0, 0));
        crate::stage::as_if(false);
        crate::title::drives(true);
        assert_eq!(second(aims, false, 255), (0, 0));
        crate::title::drives(false);
        for of in [0, group::MELEE] {
            hold(of);
            assert_eq!(second(aims, false, 255), (0, 0), "{of:x}");
        }
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    #[test]
    fn the_option_selects_the_guns() {
        // Through a scope, with another gun, and without an aimed gun.
        let of = |option| [chosen(option, true, true, true), chosen(option, true, false, true), chosen(option, false, false, true), chosen(option, false, false, false)];
        assert_eq!([0, THROUGH_A_SCOPE, EVERY_GUN, ALWAYS].map(of), [[false; 4], [true, false, false, false], [true, true, false, false], [true, true, true, false]]);
    }

    /// Focus as a whole: from the title's flag on, which is set for the first second only, until its time is normal again,
    /// whether the player aims or not. The weapon wheel and the camera of a kill interrupt it; without Focus neither of them
    /// is it.
    #[test]
    fn focus_lasts_from_its_flag_until_the_time_is_normal() {
        for fps in FPS {
            let mut game = Game::new(fps, true);
            // Share of the frames within `ms` in which it is active.
            let mut runs = |ms: f64, speed: f64, blend: f64, aims: bool, flag: bool| {
                let (mut on, step) = (0, 1000.0 / fps);
                let many = (ms / step).round() as usize;
                for n in 0..many {
                    game.goes(step * 0.5, if n as f64 * step >= blend { speed } else { game.speed + (speed - game.speed) * 0.5 }, 0.0, aims, flag);
                    on += usize::from(game.focus.any);
                }
                on as f64 / many as f64
            };
            assert_eq!(runs(1000.0, 1.0, 0.0, false, false), 0.0, "{fps}");
            assert!(runs(1000.0, 0.40, 100.0, false, true) > if fps < 20.0 { 0.6 } else { 0.8 }, "{fps}: it begins");
            assert!([runs(2000.0, 0.40, 0.0, false, false), runs(1500.0, 0.15, 100.0, true, false), runs(1000.0, 0.40, 100.0, false, false)].iter().all(|on| *on > 0.95), "{fps}: it goes on without the flag");
            // The weapon wheel, and back.
            assert!(runs(1000.0, 0.10, 60.0, false, false) < 0.35, "{fps}: the wheel");
            assert!(runs(1500.0, 0.40, 60.0, false, false) > 0.6, "{fps}: after the wheel");
            // The end. After that, neither the wheel nor slow motion without the flag counts.
            assert!(runs(1500.0, 1.0, 200.0, false, false) < 0.3, "{fps}: it ends");
            assert_eq!([runs(1000.0, 0.10, 60.0, false, false), runs(1000.0, 1.0, 100.0, false, false), runs(1000.0, 0.40, 60.0, false, false)], [0.0; 3], "{fps}");
        }
    }
}
