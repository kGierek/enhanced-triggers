//! The speed of the game's time while the mod's menu is open (option `menu_slow_motion`), and the speed at which it really
//! runs ([`pace`]), for effects whose decisions depend on the time between two events of the game.
//!
//! The title combines several speeds, of which the lowest one applies: that of its scripts, and those of Focus, the weapon wheel
//! and others. Only the first one is changed here, so the others keep their effect. When the menu closes, the value from before
//! is restored. If a script of the title sets a speed meanwhile, that one stays.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use crate::vh::Api;

/// SET_TIME_SCALE (float), and the native that returns the value last set with it: () -> float.
const SET: u64 = 0xAF7A_B7A9_697D_509F;
const GET: u64 = 0xAC6F_A543_38A2_1472;
/// "pid before ours": the speeds, as `f32` bits, while this module has changed the title's one. A copy of the mod that is loaded
/// while the menu of the one before it was open restores it.
const SHARED: &str = "ENHANCED_TRIGGERS_SPEED";
/// Largest difference between two equal speeds.
const SAME: f32 = 0.001;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tempo {
    /// Nothing is changed.
    Free,
    /// The title's speed from before, and the one set here.
    Slowed { before: f32, ours: f32 },
    /// A script of the title has set a speed while the menu is open, or had set a lower one before: nothing is changed until the
    /// menu is closed.
    Yields,
}

impl Tempo {
    /// One frame. `wanted`: the speed for the open menu, None: it is closed, or the option is off; `now`: the title's speed.
    /// Returns the speed to be set.
    fn step(&mut self, wanted: Option<f32>, now: f32) -> Option<f32> {
        let (next, set) = match (*self, wanted) {
            (Tempo::Slowed { ours, .. }, _) if (now - ours).abs() > SAME => (if wanted.is_some() { Tempo::Yields } else { Tempo::Free }, None),
            (Tempo::Slowed { before, .. }, None) => (Tempo::Free, Some(before)),
            (Tempo::Slowed { before, ours }, Some(speed)) => (Tempo::Slowed { before, ours: speed }, (speed != ours).then_some(speed)),
            (_, None) => (Tempo::Free, None),
            (Tempo::Free, Some(speed)) if now > speed + SAME => (Tempo::Slowed { before: now, ours: speed }, Some(speed)),
            (_, Some(_)) => (Tempo::Yields, None),
        };
        *self = next;
        set
    }

    /// The state that another copy of the mod in this process has left behind.
    fn left_behind(shared: &str, pid: u32) -> Option<Tempo> {
        let mut parts = shared.split(' ').map(|p| p.parse::<u32>().ok());
        (parts.next()?? == pid).then_some(())?;
        let [before, ours] = [parts.next()??, parts.next()??].map(f32::from_bits);
        [before, ours].iter().all(|v| (0.0..=2.0).contains(v)).then_some(Tempo::Slowed { before, ours })
    }

    fn shared(self, pid: u32) -> Option<String> {
        if let Tempo::Slowed { before, ours } = self { Some(format!("{pid} {} {}", before.to_bits(), ours.to_bits())) } else { None }
    }
}

/// GET_FRAME_TIME () -> duration of the frame (s of game time).
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
/// Speed of the game's time relative to the clock (`f32` bits).
static PACE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
/// Range of the durations of a frame (s) from which it is determined, and the time constant of their average (s).
const FRAMES: [f32; 2] = [0.004, 0.25];
const AVERAGE: f32 = 0.08;

/// The speed of the game's time relative to the clock: 1 as a rule, less in slow motion, whatever has caused it.
pub(crate) fn pace() -> f32 {
    f32::from_bits(PACE.load(Relaxed))
}

/// The next value after a frame that took `real` seconds by the clock and `game` seconds of game time.
fn next(pace: f32, real: f32, game: f32) -> f32 {
    let is = (game / real).clamp(0.05, 1.0);
    if !(FRAMES[0]..=FRAMES[1]).contains(&real) || !is.is_finite() {
        return pace;
    }
    let to = pace + (is - pace) * (real / AVERAGE).min(1.0);
    // Frames vary in duration: a speed close to the usual one is the usual one.
    if to > 0.9 && is > 0.8 { 1.0 } else { to }
}

/// Called by the script in every frame.
pub(crate) fn measures(api: &Api) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    // The unit tests run at the same time: none of them changes the pace of the others.
    if !api.has(FRAME_TIME) || cfg!(test) {
        return;
    }
    let (now, game) = (Instant::now(), f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32));
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now);
    if let Some(last) = last {
        PACE.store(next(pace(), now.duration_since(last).as_secs_f32(), game).to_bits(), Relaxed);
    }
}

/// None: before the first frame.
static TEMPO: Mutex<Option<Tempo>> = Mutex::new(None);

/// Called by the script in every frame: the speed for the open menu; None: the menu is closed, or the option is off.
pub(crate) fn poll(api: &Api, wanted: Option<f32>) {
    let mut held = TEMPO.lock().unwrap_or_else(|e| e.into_inner());
    if *held == Some(Tempo::Free) && wanted.is_none() || !api.has(SET) || !api.has(GET) {
        return;
    }
    // SAFETY: a plain query.
    let pid = unsafe { GetCurrentProcessId() };
    let mut tempo = held.unwrap_or_else(|| std::env::var(SHARED).ok().and_then(|told| Tempo::left_behind(&told, pid)).unwrap_or(Tempo::Free));
    let was = tempo;
    let now = f32::from_bits(api.ask(GET, &[])[0] as u32);
    if let Some(speed) = tempo.step(wanted, now) {
        api.ask(SET, &[speed.to_bits().into()]);
    }
    *held = Some(tempo);
    if tempo != was {
        // SAFETY: a variable in the environment of this process.
        unsafe {
            match tempo.shared(pid) {
                Some(told) => std::env::set_var(SHARED, told),
                None => std::env::remove_var(SHARED),
            }
        }
        tracing::info!("time: {tempo:?} (the title's speed was {now:.2})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the frames against a title with one speed. Returns that speed after each frame.
    fn run(tempo: &mut Tempo, title: &mut f32, frames: &[Option<f32>]) -> Vec<f32> {
        frames
            .iter()
            .map(|&wanted| {
                if let Some(speed) = tempo.step(wanted, *title) {
                    *title = speed;
                }
                *title
            })
            .collect()
    }

    #[test]
    fn the_speed_of_the_time_is_measured() {
        let run = |from: f32, frames: u32, speed: f32| (0..frames).fold(from, |pace, i| next(pace, 0.025 + 0.004 * (i % 3) as f32, (0.027 + 0.003 * (i % 2) as f32) * speed));
        assert_eq!(run(1.0, 40, 1.0), 1.0);
        assert!((0.08..0.13).contains(&run(1.0, 20, 0.1)) && (0.4..0.6).contains(&run(1.0, 20, 0.5)));
        assert_eq!(run(0.1, 30, 1.0), 1.0);
        // A pause or a frame that is too long says nothing.
        assert_eq!([next(0.5, 2.0, 0.0), next(0.5, 0.001, 0.02), next(0.5, 0.03, f32::NAN)], [0.5; 3]);
    }

    #[test]
    fn it_is_slow_while_the_menu_is_open() {
        let (mut tempo, mut title) = (Tempo::Free, 1.0);
        assert_eq!(run(&mut tempo, &mut title, &[None, Some(0.25), Some(0.25), None, None]), [1.0, 0.25, 0.25, 1.0, 1.0]);
        // Another choice in the open menu, and off.
        assert_eq!(run(&mut tempo, &mut title, &[Some(0.5), Some(0.1), None]), [0.5, 0.1, 1.0]);
        // The title was slower than normal already: that is what comes back. Slower than the menu: nothing changes.
        title = 0.6;
        assert_eq!(run(&mut tempo, &mut title, &[Some(0.25), None]), [0.25, 0.6]);
        title = 0.2;
        assert_eq!(run(&mut tempo, &mut title, &[Some(0.25), Some(0.25), None]), [0.2; 3]);
    }

    #[test]
    fn a_script_of_the_title_goes_first() {
        let (mut tempo, mut title) = (Tempo::Free, 1.0);
        run(&mut tempo, &mut title, &[Some(0.25)]);
        // It sets a speed of its own, frame by frame.
        for speed in [0.9, 0.7, 0.5] {
            title = speed;
            assert_eq!(run(&mut tempo, &mut title, &[Some(0.25), Some(0.25)]), [speed; 2]);
        }
        assert_eq!(run(&mut tempo, &mut title, &[None]), [0.5]);
        // The next time the menu is opened, it is slow again.
        title = 1.0;
        assert_eq!(run(&mut tempo, &mut title, &[Some(0.25), None]), [0.25, 1.0]);
        // Set in the very frame in which the menu closes.
        run(&mut tempo, &mut title, &[Some(0.25)]);
        title = 0.8;
        assert_eq!((run(&mut tempo, &mut title, &[None]), tempo), (vec![0.8], Tempo::Free));
    }

    #[test]
    fn a_new_copy_of_the_mod_restores_the_speed() {
        let slowed = Tempo::Slowed { before: 1.0, ours: 0.25 };
        let told = slowed.shared(77).unwrap();
        let mut tempo = Tempo::left_behind(&told, 77).unwrap();
        let mut title = 0.25;
        assert_eq!((tempo, run(&mut tempo, &mut title, &[None])), (slowed, vec![1.0]));
        assert!(Tempo::left_behind(&told, 78).is_none(), "of another process");
        for wrong in ["", "77", "77 x y", "77 1", "77 4294967295 5"] {
            assert_eq!(Tempo::left_behind(wrong, 77), None, "{wrong}");
        }
        assert_eq!((Tempo::Free.shared(1), Tempo::Yields.shared(1)), (None, None));
    }
}
