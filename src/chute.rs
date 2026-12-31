//! Trigger effects for the parachute: L2 pulls its left line down, R2 its right one (called lines in the title's help,
//! and "Brake Left" and "Brake Right" in its settings). The title has no trigger effect for them. The script queries
//! the state, on foot only.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::vh::Api;

/// GET_PED_PARACHUTE_STATE (ped) -> int (name from ViceHook's and VISE's lists). Values as in GTA V: -1 no parachute, 0
/// falling with the parachute on the back, 1 opening, 2 open, 3 discarded.
const STATE: u64 = 0x8336_8649_8630_267D;
/// IS_PED_IN_PARACHUTE_FREE_FALL (ped) -> bool; only for the log.
const FREE_FALL: u64 = 0xF0E3_EDFF_8231_7425;
/// GET_ENTITY_SPEED (m/s).
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;

const OPENS: i32 = 1;
const OPEN: i32 = 2;
/// The canopy counts as filled when the player decelerates at this rate (m/s²) over this period (ms). Measured: the
/// parachute is open 1.6 s after the cord is pulled, and the sustained deceleration begins only then. A short dip after
/// 0.8 s (from 26 to 24 m/s) must not be taken for it.
const CAUGHT: f32 = 15.0;
const OVER: u64 = 200;
/// Duration of the jolt as the canopy fills (ms).
const JOLT: u64 = 350;
/// Interval at which the state is queried (ms); in every frame while the parachute opens.
const EVERY: u64 = 50;

/// State of the parachute.
struct Canopy {
    state: i32,
    /// When it began to open, and when the canopy filled (ms).
    since: u64,
    caught: Option<u64>,
    /// Recent speeds of the player, with their times.
    past: Vec<(u64, f32)>,
}

impl Canopy {
    const fn new() -> Canopy {
        Canopy { state: -1, since: 0, caught: None, past: Vec::new() }
    }

    /// Processes the state and the player's speed at the time `ms`. Returns whether the lines can be pulled, and
    /// whether the canopy has just filled. The latter is detected by the deceleration, at the latest when the parachute
    /// is open.
    fn step(&mut self, ms: u64, state: i32, speed: f32) -> (bool, bool) {
        let up = matches!(state, OPENS | OPEN);
        if !up {
            *self = Canopy { state, ..Canopy::new() };
            return (false, false);
        }
        if !matches!(self.state, OPENS | OPEN) {
            (self.since, self.caught) = (ms, None);
            self.past.clear();
        }
        self.state = state;
        if self.caught.is_none() {
            self.past.retain(|p| ms.saturating_sub(p.0) <= OVER + 150);
            let slows = self.past.iter().rev().find(|p| ms.saturating_sub(p.0) >= OVER).map(|&(at, was)| (was - speed) * 1000.0 / ms.saturating_sub(at) as f32);
            self.past.push((ms, speed));
            if state == OPEN || slows.is_some_and(|s| s >= CAUGHT) {
                self.caught = Some(ms);
            }
        }
        (true, self.caught.is_some_and(|at| ms.saturating_sub(at) < JOLT))
    }
}

/// Last result of the script: 0 no parachute, 1 the lines, 2 the lines and the jolt; and when it was obtained.
static NOW: AtomicU64 = AtomicU64::new(0);
static ASKED_AT: AtomicU64 = AtomicU64::new(0);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Whether L2 and R2 pull the lines, and whether the canopy has just filled. An old result is not used, as the script
/// is suspended in the pause menu.
pub(crate) fn now() -> (bool, bool) {
    let now = NOW.load(Relaxed);
    let fresh = now != 0 && ticks().saturating_sub(ASKED_AT.load(Relaxed)) < 500;
    (fresh, fresh && now == 2)
}

/// Statistics for the log.
struct Told {
    lines: u32,
    openings: u32,
    /// The player's speed for each tenth of a second since the parachute began to open (m/s).
    speeds: Vec<i32>,
    done: bool,
    /// With the parachute open or opening: time of the last query; and for each setting of the lines, how long it was
    /// active (ms) and the maximum positions of L2 and R2.
    seen: u64,
    had: [(u64, [u8; 2]); 5],
    /// What the controller reported while the effect of the lines was active: number of queries; and, for L2 and R2,
    /// how many of them showed a resistance, and how many showed the trigger being pressed against it.
    said: (u32, [[u32; 2]; 2]),
}

/// Called by the script each frame.
pub(crate) fn poll(api: &Api, driving: bool) {
    static CANOPY: Mutex<Canopy> = Mutex::new(Canopy::new());
    static TOLD: Mutex<Told> = Mutex::new(Told { lines: 0, openings: 0, speeds: Vec::new(), done: false, seen: 0, had: [(0, [0; 2]); 5], said: (0, [[0; 2]; 2]) });
    let o = crate::settings::options();
    let mut canopy = CANOPY.lock().unwrap_or_else(|e| e.into_inner());
    if driving || !api.has(STATE) {
        if canopy.state != -1 {
            *canopy = Canopy::new();
        }
        NOW.store(0, Relaxed);
        return;
    }
    let ms = ticks();
    let opening = matches!(canopy.state, OPENS | OPEN) && ms.saturating_sub(canopy.since) < 3000;
    if !opening && ms.saturating_sub(ASKED_AT.load(Relaxed)) < EVERY {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let state = api.ask(STATE, &[a, b])[0] as i32;
    let up = matches!(state, OPENS | OPEN);
    let was = canopy.state;
    let speed = if (up || state != was) && api.has(SPEED) { f32::from_bits(api.ask(SPEED, &[a, b])[0] as u32) } else { f32::NAN };
    let (lines, jolt) = canopy.step(ms, state, speed);
    let felt = u64::from(lines) + u64::from(jolt);
    let before = NOW.swap(felt, Relaxed);
    ASKED_AT.store(ms, Relaxed);
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if state != was && told.lines < 100 {
        told.lines += 1;
        let falls = api.has(FREE_FALL) && api.ask(FREE_FALL, &[a, b])[0] & 0xFF != 0;
        tracing::info!("parachute: state {was} -> {state}, free fall {falls}, {speed:.0} m/s");
    }
    let since = ms.saturating_sub(canopy.since);
    if felt == 2 && before != 2 {
        crate::haptics::canopy::fills();
    }
    if felt == 2 && before != 2 && told.lines < 100 {
        tracing::info!("parachute: it caught the air after {:.1} s, {speed:.0} m/s", since as f32 / 1000.0);
    }
    if up && !matches!(was, OPENS | OPEN) {
        (told.speeds, told.done, told.seen, told.had, told.said) = (Vec::new(), false, ms, Default::default(), Default::default());
    }
    if up {
        // Limited, so that the time in the pause menu is not counted.
        let gone = ms.saturating_sub(std::mem::replace(&mut told.seen, ms)).min(500);
        let (time, most) = &mut told.had[usize::from(o.chute.min(4))];
        *time += gone;
        for (most, pull) in most.iter_mut().zip(crate::pad::for_triggers().1) {
            *most = pull.max(*most);
        }
        // Not directly after the effect begins, as the controller has to receive it first.
        if o.chute > 0 && felt == 1 && before == 1 && let Some(plays) = crate::pad::plays(100) {
            let (looks, each) = &mut told.said;
            *looks += 1;
            for ([on, pushed], (kind, status)) in each.iter_mut().zip(plays) {
                *on += u32::from(kind == 1);
                *pushed += u32::from(kind == 1 && status == 1);
            }
        }
    } else if matches!(was, OPENS | OPEN) && told.lines < 100 {
        told.lines += 1;
        let had = told.had.map(|(time, [l2, r2])| format!("{:.0} s, L2 {l2}, R2 {r2}", time as f32 / 1000.0));
        tracing::info!("parachute: under it with the lines off: {}; light from half: {}; light: {}; medium: {}; firm: {}", had[0], had[1], had[2], had[3], had[4]);
        let (looks, [l2, r2]) = told.said;
        if looks > 0 {
            let share = |n: u32| n * 100 / looks;
            tracing::info!(
                "parachute: with the lines on the pad itself said ({looks} looks, last {:06x}): L2 has a resistance {}% of the time, pushed against {}%; R2 {}%, {}%",
                crate::pad::plays_raw(), share(l2[0]), share(l2[1]), share(r2[0]), share(r2[1])
            );
        }
    }
    if up && !told.done && told.openings < 10 {
        while (told.speeds.len() as u64) * 100 <= since && told.speeds.len() < 26 {
            told.speeds.push(speed.round() as i32);
        }
        if told.speeds.len() == 26 {
            (told.done, told.openings) = (true, told.openings + 1);
            tracing::info!("parachute: the speed every tenth of a second since it began to open: {:?}", told.speeds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Processes these frames (time, state, speed). Returns the times at which the lines can be pulled, and those of
    /// the jolt.
    fn run(steps: impl Iterator<Item = (u64, i32, f32)>) -> (Vec<u64>, Vec<u64>) {
        let mut canopy = Canopy::new();
        let (mut lines, mut jolts) = (Vec::new(), Vec::new());
        for (ms, state, speed) in steps {
            let (line, jolt) = canopy.step(ms, state, speed);
            assert!(line || !jolt);
            if line { lines.push(ms) }
            if jolt { jolts.push(ms) }
        }
        (lines, jolts)
    }

    #[test]
    fn the_canopy_jolts_once_as_it_catches_the_air() {
        // Falling at 55 m/s; the cord is pulled at 1 s, the canopy fills half a second later, the parachute is open at
        // 2.5 s, and the player lands at 9 s.
        let state = |ms: u64| match ms { 0..1000 => 0, 1000..2500 => 1, 2500..9000 => 2, _ => -1 };
        let speed = |ms: u64| if ms < 1500 { 55.0 } else { (55.0 - (ms - 1500) as f32 * 0.03).max(8.0) };
        let all = || (0..12_000).step_by(20).map(|ms| (ms, state(ms), speed(ms)));
        let (lines, jolts) = run(all());
        assert_eq!((lines[0], *lines.last().unwrap()), (1000, 8980));
        assert!((1580..1720).contains(&jolts[0]) && jolts.last().unwrap() - jolts[0] < JOLT && jolts.len() == 18, "{jolts:?}");
        // A jump from a helicopter close to the ground: measured speed for each tenth of a second.
        const DESCENT: [f32; 26] = [22., 23., 24., 25., 25., 25., 26., 26., 24., 24., 24., 25., 25., 25., 25., 24., 23., 22., 21., 20., 19., 18., 18., 17., 17., 17.];
        let (lines, jolts) = run((0..2600).step_by(20).map(|ms| (ms, if ms < 1560 { 1 } else { 2 }, DESCENT[ms as usize / 100])));
        assert_eq!((lines[0], jolts[0]), (0, 1560), "as it is open, not at the dip");
        // At a low speed, as after a jump off a roof, the canopy counts as filled when the parachute is open. The same
        // applies if the speed is not known.
        for slow in [|_: u64| 9.0, |_: u64| f32::NAN] {
            let (_, jolts) = run((0..12_000).step_by(20).map(|ms| (ms, state(ms), slow(ms))));
            assert_eq!((jolts[0], jolts.len()), (2500, 18));
        }
        // No parachute, one on the player's back, or a discarded one: no effect.
        assert_eq!(run((0..5000).step_by(20).map(|ms| (ms, [-1, 0, 3][ms as usize / 2000], 60.0 - ms as f32 * 0.02))), (vec![], vec![]));
        // Two jumps in succession: two jolts.
        let (_, twice) = run(all().chain(all().map(|(ms, s, v)| (ms + 20_000, s, v))));
        assert_eq!(twice.len(), 36);
    }
}
