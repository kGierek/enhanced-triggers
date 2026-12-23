//! The parachute: L2 pulls its left line down and R2 its right one (the title's own help
//! calls them so, its settings "Brake Left" and "Brake Right"). The title gives the triggers
//! nothing there. Asked of it from the script, on foot only.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::vh::Api;

/// GET_PED_PARACHUTE_STATE (ped) -> int, identified by name in ViceHook's and VISE's lists. Values as
/// in GTA V (confirmed by a jump in game): -1 none, 0 falling with a parachute on the back,
/// 1 opening, 2 open, 3 parachute discarded.
const STATE: u64 = 0x8336_8649_8630_267D;
/// IS_PED_IN_PARACHUTE_FREE_FALL (ped) -> bool: for the log only.
const FREE_FALL: u64 = 0xF0E3_EDFF_8231_7425;
/// GET_ENTITY_SPEED (m/s).
const SPEED: u64 = 0x5ACC_207E_0494_5AEF;

const OPENS: i32 = 1;
const OPEN: i32 = 2;
/// The canopy catches the air: the player decelerates at this rate (m/s²), over this period (ms). In a
/// jump measured in game it was open 1.6 s after the cord was pulled, and sustained deceleration began
/// only then; a short dip at 0.8 s (26 to 24 m/s) is not the canopy catching the air.
const CAUGHT: f32 = 15.0;
const OVER: u64 = 200;
/// How long that is felt (ms).
const JOLT: u64 = 350;
/// The state is asked this often (ms); every frame while it opens.
const EVERY: u64 = 50;

/// Under a canopy or not.
struct Canopy {
    state: i32,
    /// Since when there is one, and when it caught the air.
    since: u64,
    caught: Option<u64>,
    /// The player's fall speed over the most recent period.
    past: Vec<(u64, f32)>,
}

impl Canopy {
    const fn new() -> Canopy {
        Canopy { state: -1, since: 0, caught: None, past: Vec::new() }
    }

    /// From the state at `ms` and the player's speed at that time: whether the lines are present, and
    /// whether the canopy has just caught the air: on deceleration, at the latest once it is open.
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

/// What the script last found: 0 nothing, 1 the lines, 2 the jolt too; and when.
static NOW: AtomicU64 = AtomicU64::new(0);
static ASKED_AT: AtomicU64 = AtomicU64::new(0);

fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

/// Whether L2 and R2 pull the lines, and whether the canopy has just caught the air. Not by
/// an old look: the script stands still in the pause menu.
pub(crate) fn now() -> (bool, bool) {
    let now = NOW.load(Relaxed);
    let fresh = now != 0 && ticks().saturating_sub(ASKED_AT.load(Relaxed)) < 500;
    (fresh, fresh && now == 2)
}

/// The first parachute openings, for the log: used to refine the timing of later ones.
struct Told {
    lines: u32,
    openings: u32,
    /// The player's fall speed, every tenth of a second since the parachute began to open.
    speeds: Vec<i32>,
    done: bool,
    /// Under the parachute: when it was last checked, and for each setting of the lines how long (ms) it
    /// was active and how far L2 and R2 were pulled.
    seen: u64,
    had: [(u64, [u8; 2]); 5],
    /// What the pad itself said while the lines were on: how often it was looked at, and for
    /// L2 and R2 how often they had a resistance and how often the finger pushed against it.
    said: (u32, [[u32; 2]; 2]),
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, driving: bool) {
    static CANOPY: Mutex<Canopy> = Mutex::new(Canopy::new());
    static TOLD: Mutex<Told> = Mutex::new(Told { lines: 0, openings: 0, speeds: Vec::new(), done: false, seen: 0, had: [(0, [0; 2]); 5], said: (0, [[0; 2]; 2]) });
    let o = crate::settings::options();
    let mut canopy = CANOPY.lock().unwrap_or_else(|e| e.into_inner());
    if driving || o.chute == 0 && o.chute_jolt == 0 || !api.has(STATE) {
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
    if felt == 2 && before != 2 && told.lines < 100 {
        tracing::info!("parachute: it caught the air after {:.1} s, {speed:.0} m/s", since as f32 / 1000.0);
    }
    if up && !matches!(was, OPENS | OPEN) {
        (told.speeds, told.done, told.seen, told.had, told.said) = (Vec::new(), false, ms, Default::default(), Default::default());
    }
    if up {
        // Not the pause menu's time.
        let gone = ms.saturating_sub(std::mem::replace(&mut told.seen, ms)).min(500);
        let (time, most) = &mut told.had[usize::from(o.chute.min(4))];
        *time += gone;
        for (most, pull) in most.iter_mut().zip(crate::pad::for_triggers().1) {
            *most = pull.max(*most);
        }
        // A moment after they were put on: by then the pad has them.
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
            tracing::info!("parachute: his speed every tenth of a second since it began to open: {:?}", told.speeds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each frame of `ms` a state and a speed: when the lines are there and when it jolts.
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
        // Falling at 55 m/s, the cord pulled at 1 s; it catches the air half a second later,
        // is open at 2.5 s and lands at 9 s.
        let state = |ms: u64| match ms { 0..1000 => 0, 1000..2500 => 1, 2500..9000 => 2, _ => -1 };
        let speed = |ms: u64| if ms < 1500 { 55.0 } else { (55.0 - (ms - 1500) as f32 * 0.03).max(8.0) };
        let all = || (0..12_000).step_by(20).map(|ms| (ms, state(ms), speed(ms)));
        let (lines, jolts) = run(all());
        assert_eq!((lines[0], *lines.last().unwrap()), (1000, 8980));
        assert!((1580..1720).contains(&jolts[0]) && jolts.last().unwrap() - jolts[0] < JOLT && jolts.len() == 18, "{jolts:?}");
        // A jump recorded in game, from a helicopter close to the ground: speed sampled every tenth of a second.
        const HIS: [f32; 26] = [22., 23., 24., 25., 25., 25., 26., 26., 24., 24., 24., 25., 25., 25., 25., 24., 23., 22., 21., 20., 19., 18., 18., 17., 17., 17.];
        let (lines, jolts) = run((0..2600).step_by(20).map(|ms| (ms, if ms < 1560 { 1 } else { 2 }, HIS[ms as usize / 100])));
        assert_eq!((lines[0], jolts[0]), (0, 1560), "as it is open, not at the dip");
        // Opened slowly, just off a roof: once it is open. The same where no speed is told.
        for slow in [|_: u64| 9.0, |_: u64| f32::NAN] {
            let (_, jolts) = run((0..12_000).step_by(20).map(|ms| (ms, state(ms), slow(ms))));
            assert_eq!((jolts[0], jolts.len()), (2500, 18));
        }
        // No parachute, one on the player's back, or one cut away: no effect.
        assert_eq!(run((0..5000).step_by(20).map(|ms| (ms, [-1, 0, 3][ms as usize / 2000], 60.0 - ms as f32 * 0.02))), (vec![], vec![]));
        // Twice in one game: twice.
        let (_, twice) = run(all().chain(all().map(|(ms, s, v)| (ms + 20_000, s, v))));
        assert_eq!(twice.len(), 36);
    }
}
