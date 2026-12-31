//! The heart of a player with low health: the clock of its beats, for the light bar and for the grips.
//!
//! The light bar pulses with each beat while the health is low (light.rs). While the player also aims a gun, the beats are
//! felt in the left grip, and the right hand trembles (haptics/frail.rs), unless adrenaline is in effect. The grips have a
//! latency, by which the light bar is delayed as long as the beats are felt.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::haptics::{frail as grips, measure};
use crate::vh::Api;

/// Interval between two beats without any health and at the threshold of low health (ms).
const EVERY: [f32; 2] = [700.0, 1200.0];
/// Time after the last report from which on the clock no longer counts (ms): the script does not run in the pause menu.
const STALE: u64 = 1000;

struct Beats {
    /// When the current beat began, the interval from the one before it (0: it is the first one), and the interval to the next
    /// one (ms).
    began: Option<u64>,
    was: u64,
    every: u64,
    /// The latency of the grips for the beat before it and for the current one (ms). It applies to a whole beat, so that the
    /// light bar does not jump when the player begins to aim.
    late: [u64; 2],
    /// Time of the last report (ms).
    told: u64,
}

impl Beats {
    const NEW: Self = Self { began: None, was: 0, every: 0, late: [0; 2], told: 0 };

    /// `left`: the health as a share of the threshold (0 to 1), None: it is not low; `late`: the latency of the grips if the
    /// beats are felt there, otherwise 0 (ms). Returns whether a beat begins. The interval and the latency are determined
    /// anew with each beat only.
    fn step(&mut self, at: u64, left: Option<f32>, late: u64) -> bool {
        let gone = at.saturating_sub(std::mem::replace(&mut self.told, at)) >= STALE;
        let Some(left) = left else {
            self.began = None;
            return false;
        };
        let next = self.began.filter(|_| !gone).map(|began| began + self.every);
        if next.is_some_and(|next| at < next) {
            return false;
        }
        // A late frame does not delay the beats that follow.
        self.began = Some(next.filter(|next| at - next < 100).unwrap_or(at));
        self.was = if next.is_some() { self.every } else { 0 };
        self.late = [self.late[1], late];
        self.every = (EVERY[0] + (EVERY[1] - EVERY[0]) * left.clamp(0.0, 1.0)) as u64;
        true
    }

    /// The beat that is visible at `at`: the time since it began, and the interval to the next one (ms). Until a beat is felt,
    /// it is the end of the one before it. Before the first one it is the end of a beat as well: the light bar would otherwise
    /// rise by its own clock, and once more with the grips.
    fn shown(&self, at: u64) -> Option<(u64, u64)> {
        let began = self.began.filter(|_| at.saturating_sub(self.told) < STALE)?;
        let since = at.saturating_sub(began);
        match since.checked_sub(self.late[1]) {
            Some(since) => Some((since, self.every)),
            None if self.was == 0 => Some((self.every, self.every)),
            None => Some(((since + self.was).saturating_sub(self.late[0]).min(self.was), self.was)),
        }
    }
}

static BEATS: Mutex<Beats> = Mutex::new(Beats::NEW);

/// Called by the script in every frame. `player`: the player's ped; `at`: the time (ms); `left`: the health as a share of the
/// threshold, None: it is not low; `adrenaline`: whether a shot, cocaine or a joint is in effect. The beats go on whether they
/// are felt or not.
pub(crate) fn poll(api: &Api, player: [u64; 2], at: u64, left: Option<f32>, adrenaline: bool) {
    let dead = || api.has(crate::watch::IS_DEAD) && api.ask(crate::watch::IS_DEAD, &player)[0] & 0xFF == 1;
    let aims = left.filter(|_| !adrenaline && grips::wanted() && crate::focus::aims(api) && !dead());
    let may = aims.is_some() && !crate::focus::waits();
    grips::aims(aims, may);
    if BEATS.lock().unwrap_or_else(|e| e.into_inner()).step(at, left, grips::late()) {
        grips::beat();
    }
    if measure::ON {
        logs(left, [left.is_some(), adrenaline, aims.is_some(), aims.is_some() && !may]);
    }
}

/// Diagnostic builds: a line for each change.
fn logs(left: Option<f32>, now: [bool; 4]) {
    static LAST: Mutex<[bool; 4]> = Mutex::new([false; 4]);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if now == *last || LINES.fetch_add(1, Relaxed) >= 300 {
        return;
    }
    *last = now;
    let [low, adrenaline, aims, waits] = now.map(u8::from);
    let left = left.map_or(-1.0, |left| 100.0 * left);
    tracing::info!("low health: {low}, {left:.0}% of the threshold; adrenaline {adrenaline}, aims {aims}, waits {waits}; the grips are {} ms late", grips::late());
}

/// The beat that the light bar shows now: the time since it began, and the interval to the next one (ms).
pub(crate) fn beat() -> Option<(u64, u64)> {
    // SAFETY: only reads the clock.
    BEATS.lock().unwrap_or_else(|e| e.into_inner()).shown(unsafe { GetTickCount64() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_heart_is_faster_the_less_health_there_is() {
        let mut beats = Beats::NEW;
        // Frames of 16 ms; the health falls from the threshold to nothing after 5 s.
        let begun: Vec<u64> = (0..12_000).step_by(16).filter(|&at| beats.step(10_000 + at, Some(if at < 5000 { 1.0 } else { 0.0 }), 0)).collect();
        let every: Vec<u64> = begun.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(begun[0], 0);
        // The beat at 4.8 s still has the long interval, the next one the short one.
        assert!(every[..5].iter().all(|ms| ms.abs_diff(1200) <= 16) && every[5..].iter().all(|ms| ms.abs_diff(700) <= 16), "{every:?}");
        // The intervals do not add up the delays of the frames.
        assert!((begun[4] - begun[0]).abs_diff(4800) <= 16);
        assert!(!beats.step(23_000, None, 0) && beats.shown(23_000).is_none(), "no longer low");
        assert!(beats.step(23_016, Some(0.5), 0) && (beats.was, beats.every) == (0, 950));
    }

    #[test]
    fn the_light_follows_the_grips() {
        let mut beats = Beats::NEW;
        assert_eq!(beats.shown(0), None);
        // Felt after 60 ms: the end of a beat until then, so that the light rises only once.
        beats.step(10_000, Some(1.0), 60);
        assert_eq!([10_000, 10_059, 10_060, 10_100].map(|at| beats.shown(at)), [(1200, 1200), (1200, 1200), (0, 1200), (40, 1200)].map(Some));
        let light = |at: u64| beats.shown(at).map(|(ms, every)| crate::light::throb([255, 0, 0], std::time::Duration::from_millis(ms), every)[0]).unwrap();
        assert!((10_000..10_060).all(|at| light(at) == light(10_060)) && light(10_140) == 255);
        let on = |beats: &mut Beats, from: u64, to: u64, late: u64| (from..to).step_by(16).for_each(|at| assert!(!beats.step(at, Some(0.0), late)));
        on(&mut beats, 10_016, 11_200, 60);
        assert!(beats.step(11_200, Some(0.0), 60));
        // Until the next one is felt, the end of the beat before it.
        assert_eq!([11_200, 11_220, 11_259, 11_260, 11_270].map(|at| beats.shown(at)), [(1140, 1200), (1160, 1200), (1199, 1200), (0, 700), (10, 700)].map(Some));
        // The player no longer aims: that applies from the next beat on, which is shown at once.
        on(&mut beats, 11_216, 11_900, 0);
        assert_eq!(beats.shown(11_899), Some((639, 700)));
        assert!(beats.step(11_900, Some(0.0), 0));
        assert_eq!([11_900, 11_950].map(|at| beats.shown(at)), [(0, 700), (50, 700)].map(Some));
        // The player aims again: the light bar waits at the end of the beat.
        on(&mut beats, 11_916, 12_600, 60);
        assert_eq!(beats.shown(12_599), Some((699, 700)));
        assert!(beats.step(12_600, Some(0.0), 60));
        assert_eq!([12_600, 12_659, 12_660].map(|at| beats.shown(at)), [(700, 700), (700, 700), (0, 700)].map(Some));
        // The script has stopped: nothing is shown, and it begins anew.
        assert_eq!(beats.shown(13_700), None);
        assert!(beats.step(13_700, Some(0.0), 60) && beats.began == Some(13_700) && beats.shown(13_710) == Some((700, 700)));
    }
}
