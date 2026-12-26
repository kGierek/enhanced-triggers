//! Priority of the haptic effects: the most important one is felt, the others are attenuated. Rain, steps, an
//! engine and a shot at once are indistinct, as two actuators can convey one thing at a time. Each group of
//! effects has a rank in a configurable order, and is attenuated by those before it as far as they mask it:
//!
//! - By the relative loudness of the two, never the absolute one, which depends on the configured strengths.
//!   An effect that is far quieter than a group after it does not attenuate that group.
//! - Continuous effects (rain, snow, engine, road, water) are muted completely or almost completely. They are
//!   judged by their usual loudness, and return once the other effect has fully ended, not between two steps.
//!   After one shot they return soon; the longer the firing lasts, the longer they wait for the next shot.
//! - One-time effects (a blow, a shot, a reload, a step, thunder) are judged by their momentary loudness, and
//!   never reduced to less than a third, so that they remain perceptible. Their onset passes through unchanged.
//! - Attenuation is immediate, recovery gradual. All rules use unattenuated levels, so nothing can oscillate.
//!
//! Two instances apply the same rules: one on the title's mixer thread for the title's own kinds (kinds.rs), a
//! frame at a time, and one on the mod's sound thread for the effects made here. They exchange detected levels.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};

use super::kinds::{KINDS, Kind};

/// The effect groups as listed in the menu, in their default order.
pub(crate) const GROUPS: usize = 9;
const FIGHTS: usize = 1;
const FEET: usize = 4;
const WEATHER: usize = 8;
/// What is turned down by itself: the groups, and the thunder, which has its place with the rain but happens once.
const LANES: usize = GROUPS + 1;
const THUNDER: usize = 9;
/// The two that are made here.
const OURS: [usize; 2] = [FEET, WEATHER];

/// Where a kind belongs; None: it stays out of this.
const fn lane(kind: Kind) -> Option<usize> {
    Some(match kind {
        Kind::Explosions | Kind::Crashes => 0,
        Kind::Fights | Kind::Steps | Kind::Falls | Kind::Jumps => FIGHTS,
        Kind::Shots => 2,
        Kind::Handling | Kind::Doors => 3,
        Kind::Phone | Kind::Menus => 5,
        Kind::Engines | Kind::Road => 6,
        Kind::Water | Kind::Parachute => 7,
        Kind::Weather => THUNDER,
        Kind::Other => return None,
    })
}

/// How a lane gives way, and how long after it what goes on for long waits.
struct Way {
    /// It goes on for long.
    lasts: bool,
    /// A group so many times as loud as this one begins to turn it down; and has it all the way down.
    from: [f32; 2],
    /// How much of it is left then.
    least: f32,
    /// Seconds.
    holds: f32,
}

const fn once(holds: f32) -> Way {
    Way { lasts: false, from: [0.35, 1.2], least: 0.34, holds }
}

const WAYS: [Way; LANES] = [
    once(0.25),
    once(0.25),
    once(0.12),
    once(0.15),
    // The player most likely continues walking.
    once(0.50),
    once(0.20),
    Way { lasts: true, from: [0.25, 1.0], least: 0.12, holds: 0.50 },
    Way { lasts: true, from: [0.25, 1.0], least: 0.12, holds: 0.30 },
    // Beside anything that is felt it only blurs: a soft step in a downpour is enough.
    Way { lasts: true, from: [0.15, 0.45], least: 0.0, holds: 0.30 },
    once(0.30),
];
/// Two that both last are told apart more easily. So an engine leaves room for the rain on the roof until it is under load.
const BOTH: [f32; 2] = [0.45, 1.5];
/// What has gone on for some seconds is waited for so long.
const LONGEST: f32 = 0.60;

/// Seconds all the way down, and all the way back for what lasts and what happens once.
const DOWN: f32 = 0.008;
const BACK: [f32; 2] = [0.45, 0.25];

/// Seconds in which what was loud is forgotten: a wave of 50 Hz is one thing.
const FADES: f32 = 0.050;
/// And in which it is known how loud something is as a rule, once it is louder or less loud.
const KNOWS: [f32; 2] = [0.25, 2.0];
/// How long a row of the same is, until the next one is waited for.
const ROWS: f32 = 1.5;
/// Quieter than this nothing covers anything, even at 5% (as the title mixes it: the actuators get ten times as much);
/// what happens once is over; and louder than this nothing gets out.
const FAINT: f32 = 0.0001;
const OVER: f32 = 0.0004;
const LOUDEST: f32 = 0.1;

/// Fraction of a kind's peak that remains perceptible after soft.rs, in the order of kinds.rs: the median of
/// each kind's sounds recorded in game, processed as "smooth". A hiss is loud, but barely felt. Raw: all of it.
const FELT: [f32; KINDS] = [0.26, 0.38, 0.46, 0.40, 0.52, 0.59, 0.43, 0.71, 0.44, 0.30, 0.75, 0.33, 0.61, 0.47, 0.38, 0.26, 0.61];

/// What is known of a lane.
#[derive(Clone, Copy)]
struct Heard {
    /// How loud it is now, and as a rule.
    now: f32,
    rule: f32,
    /// How loud it counts for what waits until it is over, for so long still; and how much of the last time it was so.
    held: f32,
    waits: f32,
    row: f32,
    /// How far down it is itself, 0 to 1.
    down: f32,
}

pub(super) struct Order {
    lanes: [Heard; LANES],
}

/// The place of each lane; the first is 0.
type Places = [u8; LANES];

impl Order {
    pub(super) const fn new() -> Self {
        Self { lanes: [Heard { now: 0.0, rule: 0.0, held: 0.0, waits: 0.0, row: 0.0, down: 0.0 }; LANES] }
    }

    /// The next `seconds`, in which each lane is `loud` at most: what each is to be multiplied by at their end.
    fn step(&mut self, loud: &[f32; LANES], seconds: f32, places: &Places, on: bool) -> [f32; LANES] {
        // How much is left of something that fades in so many seconds.
        let left = |fades: f32| (1.0 - seconds / fades).max(0.0);
        for ((lane, loud), way) in self.lanes.iter_mut().zip(loud).zip(&WAYS) {
            lane.now = if loud.is_finite() { loud.abs().min(LOUDEST) } else { 0.0 }.max(lane.now * left(FADES));
            lane.rule += (lane.now - lane.rule) * (seconds / KNOWS[usize::from(lane.now < lane.rule)]).min(1.0);
            if lane.now > FAINT && lane.now >= 0.5 * lane.held {
                // The next of the same, more or less.
                lane.waits = way.holds + (LONGEST - way.holds).max(0.0) * lane.row;
                lane.held = lane.now.max(lane.held * left(1.0));
            } else if lane.waits > 0.0 {
                lane.waits -= seconds;
            } else {
                lane.held = lane.now.max(lane.held * left(FADES));
            }
            lane.row += (if lane.waits > 0.0 { 1.0 } else { 0.0 } - lane.row) * (seconds / ROWS).min(1.0);
        }
        let mut gains = [1.0; LANES];
        for i in 0..LANES {
            let (is, once) = (self.lanes[i], usize::from(!WAYS[i].lasts));
            let to = (0..LANES).filter(|&j| on && places[j] < places[i]).map(|j| {
                let (before, own) = if once == 1 { (self.lanes[j].now, is.now) } else { (self.lanes[j].held, is.rule) };
                let [from, full] = if WAYS[i].lasts && WAYS[j].lasts { BOTH } else { WAYS[i].from };
                // As loudness is felt: by how many times it is more.
                if before > FAINT && before > from * own { ((before / own.max(1e-6) / from).ln() / (full / from).ln()).min(1.0) } else { 0.0 }
            });
            let to = to.fold(0.0, f32::max);
            // Where nothing of it is there it has its first moment before it.
            let to = if once == 1 && is.now < OVER { 0.0 } else { to };
            let down = &mut self.lanes[i].down;
            *down = if to > *down { to.min(*down + seconds / DOWN) } else { to.max(*down - seconds / BACK[once]) };
            // Without a kink at either end.
            gains[i] = 1.0 - (1.0 - WAYS[i].least) * *down * *down * (3.0 - 2.0 * *down);
        }
        gains
    }
}

/// The place of each lane; whether they give way at all; whether some of the title's own are still to come back since
/// that was so; and whether soft.rs has its way with them.
static PLACES: [AtomicU8; LANES] = [const { AtomicU8::new(0) }; LANES];
static ON: AtomicBool = AtomicBool::new(false);
static BACK_YET: AtomicBool = AtomicBool::new(false);
static SOFT: AtomicBool = AtomicBool::new(true);

// All of these are `f32` bits.
/// Of the title's lanes: what they are multiplied by in its frame under way, a frame before, and how loud they are in it
/// (squares, one voice after the other).
static NOW: [AtomicU32; LANES] = [const { AtomicU32::new(1.0f32.to_bits()) }; LANES];
static WAS: [AtomicU32; LANES] = [const { AtomicU32::new(1.0f32.to_bits()) }; LANES];
static SUMS: [AtomicU32; LANES] = [const { AtomicU32::new(0) }; LANES];
/// How loud the title's were at most since our thread last looked, and how loud ours are.
static TITLES: [AtomicU32; LANES] = [const { AtomicU32::new(0) }; LANES];
static MADE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// For the log: how often each was there, how often turned down then, and by how many tenths of a dB together.
static TOLD: [[AtomicU32; 3]; LANES] = [const { [const { AtomicU32::new(0) }; 3] }; LANES];

fn get(of: &AtomicU32) -> f32 {
    f32::from_bits(of.load(Relaxed))
}

fn put(to: &AtomicU32, x: f32) {
    to.store(x.to_bits(), Relaxed);
}

/// From the script: which group is in each place (None: none gives way), and how it is to feel (soft.rs).
pub(super) fn set(order: Option<[u8; GROUPS]>, feel: usize) {
    if let Some(order) = order {
        for (place, group) in (0..).zip(order) {
            if let Some(to) = PLACES.get(usize::from(group)) {
                to.store(place, Relaxed);
            }
        }
        // Rain does not give way to its own thunder.
        PLACES[THUNDER].store(PLACES[WEATHER].load(Relaxed), Relaxed);
    }
    SOFT.store(super::soft::softens(feel), Relaxed);
    ON.store(order.is_some(), Relaxed);
}

fn places() -> Places {
    std::array::from_fn(|i| PLACES[i].load(Relaxed))
}

/// Whether the title's voices have to be looked at.
pub(super) fn works() -> bool {
    ON.load(Relaxed) || BACK_YET.load(Relaxed)
}

/// A voice of the title's of this kind, as `loud` as it is to be without this: what it is to be multiplied by at the end
/// of its mixer's frame, and at the start. Only on the mixer's thread, while this [`works`].
pub(super) fn voice(kind: Kind, loud: f32) -> [f32; 2] {
    let Some(i) = lane(kind) else { return [1.0; 2] };
    let loud = if SOFT.load(Relaxed) { loud * FELT[kind as usize] } else { loud };
    put(&SUMS[i], get(&SUMS[i]) + loud * loud);
    [get(&NOW[i]), get(&WAS[i])]
}

/// The title's mixer has done a frame of 256: what its next one is multiplied by. On its thread.
pub(super) fn frame() {
    if !works() {
        return;
    }
    static ORDER: Mutex<Order> = Mutex::new(Order::new());
    // Nobody else has it; were it so, all stays as it is for a frame.
    let Ok(mut order) = ORDER.try_lock() else { return };
    let mut loud = std::array::from_fn(|i| f32::from_bits(SUMS[i].swap(0, Relaxed)).sqrt());
    for (title, loud) in TITLES.iter().zip(loud) {
        // Those above 0 order alike as bits.
        title.fetch_max(loud.to_bits(), Relaxed);
    }
    for (&i, made) in OURS.iter().zip(&MADE) {
        loud[i] = get(made);
    }
    let on = ON.load(Relaxed);
    let gains = order.step(&loud, super::FRAME as f32 / RATE, &places(), on);
    for i in 0..LANES {
        put(&WAS[i], get(&NOW[i]));
        put(&NOW[i], gains[i]);
        if !OURS.contains(&i) {
            tell(&order, i, gains[i]);
        }
    }
    let rests = !on && gains == [1.0; LANES] && WAS.iter().all(|w| get(w) == 1.0);
    if rests {
        *order = Order::new();
    }
    BACK_YET.store(!rests, Relaxed);
}

/// Another look at the lane `i`, for the log.
fn tell(order: &Order, i: usize, gain: f32) {
    let is = order.lanes[i];
    if is.now.max(if WAYS[i].lasts { is.rule } else { 0.0 }) > OVER {
        TOLD[i][0].fetch_add(1, Relaxed);
        if gain < 0.9 {
            TOLD[i][1].fetch_add(1, Relaxed);
            TOLD[i][2].fetch_add((-200.0 * gain.max(0.01).log10()) as u32, Relaxed);
        }
    }
}

/// For the log: what gave way since the last call, for how much of the time it was there, and by how much on average.
pub(super) fn told() -> String {
    let each = (0..LANES).filter_map(|i| {
        let [there, down, by] = [0, 1, 2].map(|n| TOLD[i][n].swap(0, Relaxed) as f32);
        let name = crate::settings::FELT.get(i).unwrap_or(&"thunder");
        (down > 0.0).then(|| format!("{name} {:.0}% of its time by {:.0} dB", 100.0 * down / there, by / down / 10.0))
    });
    let each: Vec<_> = each.collect();
    if each.is_empty() { "nothing gave way".into() } else { format!("gave way: {}", each.join(", ")) }
}

/// Frames a second.
const RATE: f32 = 48_000.0;
/// Our own is looked at in pieces of so many frames.
const PIECE: usize = 128;
/// The title's mixer stands still where nothing came for so many: a loud moment before that is over.
const STANDS: usize = 2400;
/// A step is told before it lands, by about a frame of the game: that much is looked ahead (frames).
pub(super) const AHEAD: i32 = 1440;

/// What is made here, on our own thread.
pub(super) struct Made {
    order: Order,
    /// What the steps and the rain were last multiplied by.
    gains: [f32; 2],
    titles: [f32; LANES],
    /// What the title's mixer had made as of the last block, and for how many frames it has been that.
    got: u64,
    same: usize,
}

impl Made {
    pub(super) fn new() -> Self {
        TITLES.iter().for_each(|t| t.store(0, Relaxed));
        Self { order: Order::new(), gains: [1.0; 2], titles: [0.0; LANES], got: 0, same: 0 }
    }

    /// Adds to `block` what `feet` and `weather` add to theirs, each turned down as far as it is to be. `got`: how much
    /// the title's mixer has ever made; it is heard here before it is played. `feet` tells how loud they are to be soon.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]], got: u64, mut feet: impl FnMut(&mut [[f32; 2]]) -> f32, mut weather: impl FnMut(&mut [[f32; 2]])) {
        let on = ON.load(Relaxed);
        if !on && self.gains == [1.0; 2] {
            // As if this were not here.
            self.order = Order::new();
            weather(block);
            feet(block);
            return;
        }
        if got != self.got {
            (self.got, self.same) = (got, 0);
            self.titles = std::array::from_fn(|i| f32::from_bits(TITLES[i].swap(0, Relaxed)));
        } else {
            self.same = self.same.saturating_add(block.len());
            if self.same > STANDS {
                self.titles = [0.0; LANES];
            }
        }
        let (places, mut made) = (places(), [0.0f32; 2]);
        for piece in block.chunks_mut(PIECE) {
            let mut own = [[[0.0f32; 2]; PIECE]; 2];
            let [steps, rain] = &mut own;
            let (steps, rain) = (&mut steps[..piece.len()], &mut rain[..piece.len()]);
            let soon = feet(steps);
            weather(rain);
            let mut loud = self.titles;
            (loud[FEET], loud[WEATHER]) = (top(steps).max(soon), top(rain));
            made = [made[0].max(loud[FEET]), made[1].max(loud[WEATHER])];
            let gains = self.order.step(&loud, piece.len() as f32 / RATE, &places, on);
            let (from, to) = (self.gains, OURS.map(|i| gains[i]));
            let grows = [0, 1].map(|n| (to[n] - from[n]) / piece.len() as f32);
            for (i, (to, (step, rain))) in (1i32..).zip(piece.iter_mut().zip(steps.iter().zip(rain.iter()))) {
                let by = [0, 1].map(|n| from[n] + grows[n] * i as f32);
                *to = [0, 1].map(|side| to[side] + step[side] * by[0] + rain[side] * by[1]);
            }
            self.gains = to;
            OURS.iter().for_each(|&i| tell(&self.order, i, gains[i]));
        }
        MADE.iter().zip(made).for_each(|(to, made)| put(to, made));
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        MADE.iter().for_each(|m| m.store(0, Relaxed));
    }
}

/// The loudest of it.
fn top(of: &[[f32; 2]]) -> f32 {
    of.as_flattened().iter().fold(0.0, |a, x| a.max(x.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::haptics::rain::{How, On, Rain};

    const FIRST: Places = [0, 1, 2, 3, 4, 5, 6, 7, 8, 8];
    const BLOWS: usize = FIGHTS;
    const SHOT: usize = 2;
    const RELOAD: usize = 3;
    const STEPS: usize = FEET;
    const ENGINE: usize = 6;
    const RAIN: usize = WEATHER;
    /// Levels at the configured strengths, as mixed by the title: jogging step, rain, engine idling and under load.
    const STEP: f32 = 0.005;
    const DROPS: f32 = 0.004;
    const IDLES: f32 = 0.0015;
    const PULLS: f32 = 0.010;

    /// What each is multiplied by, a title's frame after the other; `loud` by the seconds.
    fn run(order: &mut Order, places: &Places, seconds: f32, loud: impl Fn(f32) -> [f32; LANES]) -> Vec<[f32; LANES]> {
        const DT: f32 = 256.0 / RATE;
        (0..(seconds / DT) as usize).map(|n| order.step(&loud(n as f32 * DT), DT, places, true)).collect()
    }

    fn at(gains: &[[f32; LANES]], lane: usize, second: f32) -> f32 {
        gains[(second * RATE / 256.0) as usize][lane]
    }

    fn with(of: &[(usize, f32)]) -> [f32; LANES] {
        let mut loud = [0.0; LANES];
        of.iter().for_each(|&(i, l)| loud[i] = l);
        loud
    }

    /// Something of 80 ms, each so many seconds; never quite as loud nor quite as late as the last.
    fn each(every: f32, t: f32, loud: f32) -> f32 {
        let n = (t / every).floor();
        let late = 0.08 * every * (1.0 + (n * 2.7).sin());
        if (late..late + 0.08).contains(&(t - n * every)) { loud * (0.85 + 0.15 * (n * 1.9).sin()) } else { 0.0 }
    }

    /// How often it goes down by a quarter or more and comes back as far.
    fn swings(gains: &[[f32; LANES]], lane: usize) -> usize {
        let (mut top, mut low, mut n) = (0.0f32, 1.0f32, 0);
        for g in gains.iter().map(|g| g[lane]) {
            (top, low) = (top.max(g), low.min(g));
            if g > low + 0.25 {
                (n, top, low) = (n + 1, g, g);
            } else if g < top - 0.25 {
                (top, low) = (g, g);
            }
        }
        n
    }

    #[test]
    fn rain_is_out_while_he_walks_or_runs_and_comes_back_softly() {
        for (every, step) in [(0.26, 1.5), (0.35, 1.0), (0.58, 0.625)] {
            for rain in [0.4, 1.0, 1.4] {
                let mut order = Order::new();
                run(&mut order, &FIRST, 3.0, |_| with(&[(RAIN, DROPS * rain)]));
                let goes = run(&mut order, &FIRST, 20.0, |t| with(&[(RAIN, DROPS * rain), (STEPS, each(every, t, STEP * step))]));
                assert!(goes[(0.12 * RATE / 256.0) as usize..].iter().all(|g| g[RAIN] < 0.05), "{every} {rain}: it is felt with the steps");
                assert_eq!(swings(&goes, RAIN), 0, "{every} {rain}");
                assert!(goes.iter().all(|g| g[STEPS] == 1.0));
                // The last step is on until 20 s at most.
                let after = run(&mut order, &FIRST, 2.0, |_| with(&[(RAIN, DROPS * rain)]));
                assert!(at(&after, RAIN, 0.40) < 0.05 && at(&after, RAIN, 1.30) == 1.0, "{} {}", at(&after, RAIN, 0.4), at(&after, RAIN, 1.3));
                assert!(after.windows(2).all(|w| w[1][RAIN] >= w[0][RAIN] && w[1][RAIN] - w[0][RAIN] < 0.02), "softly, once");
            }
        }
    }

    #[test]
    fn down_within_a_moment() {
        let mut order = Order::new();
        run(&mut order, &FIRST, 3.0, |_| with(&[(RAIN, DROPS), (ENGINE, PULLS)]));
        let shot = run(&mut order, &FIRST, 0.1, |_| with(&[(RAIN, DROPS), (ENGINE, PULLS), (SHOT, 0.05)]));
        let down = |lane: usize, most: f32| shot.iter().position(|g| g[lane] < most).unwrap() as f32 * 256.0 / 48.0;
        assert!(down(ENGINE, 0.2) <= 11.0, "{} ms", down(ENGINE, 0.2));
    }

    #[test]
    fn one_shot_does_not_silence_the_engine_but_a_row_of_them_does_until_it_is_over() {
        let mut order = Order::new();
        let engine = |shot: f32| with(&[(ENGINE, PULLS), (SHOT, shot)]);
        run(&mut order, &FIRST, 3.0, |_| engine(0.0));
        let one = run(&mut order, &FIRST, 2.0, |t| engine(if t < 0.08 { 0.05 } else { 0.0 }));
        assert!(at(&one, ENGINE, 0.05) < 0.15 && at(&one, ENGINE, 0.60) > 0.5 && at(&one, ENGINE, 0.9) > 0.95, "{}", at(&one, ENGINE, 0.60));
        // Three a second: between the first few it begins to come back, then it waits.
        let row = run(&mut order, &FIRST, 10.0, |t| engine(each(0.33, t, 0.05)));
        assert_eq!(swings(&row[(3.0 * RATE / 256.0) as usize..], ENGINE), 0);
        let after = run(&mut order, &FIRST, 2.0, |_| engine(0.0));
        assert!(at(&after, ENGINE, 1.2) > 0.95);
    }

    #[test]
    fn an_idling_engine_leaves_room_for_the_rain_on_the_roof() {
        let mut order = Order::new();
        let drives = |engine: f32| with(&[(RAIN, DROPS), (ENGINE, engine)]);
        let idles = run(&mut order, &FIRST, 5.0, |_| drives(IDLES));
        assert_eq!(at(&idles, RAIN, 4.9), 1.0);
        let pulls = run(&mut order, &FIRST, 3.0, |_| drives(PULLS));
        assert!(at(&pulls, RAIN, 0.5) < 0.05 && pulls.iter().all(|g| g[ENGINE] == 1.0));
        let idles = run(&mut order, &FIRST, 5.0, |_| drives(IDLES));
        assert!(at(&idles, RAIN, 4.9) > 0.9);
    }

    /// Whatever goes on at once, and in whatever order: what happens once is never less than a third, and its first
    /// moment is whole. The first of all is never turned down.
    #[test]
    fn nothing_that_happens_is_lost() {
        let mut dice = 11u32;
        let mut roll = || {
            dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (dice >> 16) as f32 / 65_536.0
        };
        for turn in 0..40 {
            let mut places = FIRST;
            for i in 0..GROUPS {
                places.swap(i, (roll() * GROUPS as f32) as usize);
            }
            places[THUNDER] = places[WEATHER];
            let every: [f32; LANES] = std::array::from_fn(|_| 0.15 + 2.0 * roll());
            let hard: [f32; LANES] = std::array::from_fn(|_| 0.0008 * (roll() * 6.0).exp());
            let mut order = Order::new();
            let gains = run(&mut order, &places, 20.0, |t| std::array::from_fn(|i| if WAYS[i].lasts { hard[i] } else { each(every[i], t, hard[i]) }));
            for i in 0..LANES {
                let least = gains.iter().fold(1.0f32, |l, g| l.min(g[i]));
                assert!(least >= WAYS[i].least - 1e-4, "{turn}, {i}: {least}");
                assert!(places[i] != 0 || least == 1.0);
            }
        }
        // A blow every two seconds under a long roar.
        let mut order = Order::new();
        let roar = |t: f32| with(&[(0, 0.05), (BLOWS, if t % 2.0 < 0.1 && t > 1.0 { 0.02 } else { 0.0 })]);
        let gains = run(&mut order, &FIRST, 9.0, roar);
        for second in [2.0, 4.0, 6.0, 8.0] {
            assert!(at(&gains, BLOWS, second - 0.003) == 1.0 && at(&gains, BLOWS, second + 0.003) > 0.45, "its first moment");
            assert!((0.33..0.36).contains(&at(&gains, BLOWS, second + 0.05)));
        }
    }

    /// All goes by how loud they are beside each other: at 5% or 300% of all of it the same. Only one of them stronger or
    /// weaker: that one counts for more or less.
    #[test]
    fn it_goes_by_his_strengths() {
        // The rain's as its steps come and go, all of it so many times as strong, the steps once more.
        let rain = |all: f32, steps: f32, rain: f32| {
            let mut order = Order::new();
            let gains = run(&mut order, &FIRST, 8.0, |t| with(&[(RAIN, DROPS * all * rain), (STEPS, each(0.35, t, STEP * all * steps))]));
            gains.iter().skip(200).map(|g| g[RAIN]).sum::<f32>() / (gains.len() - 200) as f32
        };
        for all in [0.05, 1.0, 3.0] {
            assert!(rain(all, 1.0, 1.0) < 0.01, "{all}: {}", rain(all, 1.0, 1.0));
            assert!(rain(all, 3.0, 1.0) < 0.01 && rain(all, 1.0, 0.05) < 0.01);
            // Steps at a very low configured strength, or rain at 300% over a quiet step: the rain is not attenuated.
            assert!(rain(all, 0.05, 1.0) > 0.99 && rain(all, 0.3, 3.0) > 0.99, "{all}");
        }
    }

    #[test]
    fn another_order_is_another_one_that_gives_way() {
        let mut places = FIRST;
        places.swap(STEPS, RAIN);
        places[THUNDER] = places[RAIN];
        let mut order = Order::new();
        let gains = run(&mut order, &places, 8.0, |t| with(&[(RAIN, 2.0 * DROPS), (STEPS, each(0.35, t, STEP))]));
        assert!(gains.iter().all(|g| g[RAIN] == 1.0));
        // Never to nothing: a step happens.
        let least = gains.iter().fold(1.0f32, |l, g| l.min(g[STEPS]));
        assert!((0.33..0.45).contains(&least), "{least}");
        // And a reload before the shots.
        let mut places = FIRST;
        places.swap(SHOT, RELOAD);
        let both = |t: f32| with(&[(SHOT, each(0.3, t, 0.02)), (RELOAD, each(0.3, t, 0.03))]);
        let least = |places: &Places, lane: usize| run(&mut Order::new(), places, 5.0, both).iter().fold(1.0f32, |l, g| l.min(g[lane]));
        assert!(least(&places, SHOT) < 0.4 && least(&places, RELOAD) == 1.0);
        assert!(least(&FIRST, SHOT) == 1.0 && least(&FIRST, RELOAD) < 0.8);
    }

    /// Our own sounds as they get to the pad: rain, and a push of 57 Hz for each step.
    fn made(ours: &mut Made, seconds: f32, first: usize, every: f32, block: usize) -> Vec<[f32; 2]> {
        let (mut rain, mut n, mut got) = (Rain::new(3), first, 0);
        let mut all = vec![[0.0; 2]; (seconds * RATE) as usize];
        for to in all.chunks_mut(block) {
            got += 1;
            ours.add(
                to,
                got,
                |to| {
                    for x in to {
                        let t = (n as f32 / RATE) % every;
                        let push = if t < 0.0175 { STEP * (std::f32::consts::TAU * 57.0 * t).sin() } else { 0.0 };
                        *x = [x[0] + push, x[1] + 0.2 * push];
                        n += 1;
                    }
                    0.0
                },
                |to| rain.add(to, How { hard: 0.7, on: On::Him, strength: 0.25 }),
            );
        }
        all
    }

    fn steepest(of: &[[f32; 2]]) -> f32 {
        of.windows(2).fold(0.0, |s, w| s.max((w[1][0] - w[0][0]).abs()).max((w[1][1] - w[0][1]).abs()))
    }

    #[test]
    fn off_it_is_as_if_it_were_not_there_and_on_nothing_clicks() {
        let _one = super::super::tests::one();
        set(None, 1);
        let bits = |of: &[[f32; 2]]| of.as_flattened().iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        let mut plain = vec![[0.0; 2]; 4 * 48_000];
        let mut rain = Rain::new(3);
        plain.chunks_mut(480).for_each(|to| rain.add(to, How { hard: 0.7, on: On::Him, strength: 0.25 }));
        assert_eq!(bits(&made(&mut Made::new(), 4.0, 0, f32::NAN, 480)), bits(&plain));
        let both = made(&mut Made::new(), 4.0, 0, 0.35, 480);
        set(Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), 1);
        let mut ours = Made::new();
        // Rain alone: nothing before it, nothing changes but how the sums are rounded.
        let off = made(&mut ours, 4.0, 0, f32::NAN, 480).iter().zip(&plain).fold(0.0f32, |m, (a, b)| m.max((a[0] - b[0]).abs()));
        assert!(off < 1e-6, "{off}");
        for block in [480, 441, 1056, 7] {
            let on = made(&mut Made::new(), 4.0, 0, 0.35, block);
            // Never steeper than the two were together without it.
            assert!(steepest(&on) <= steepest(&both), "{block}: {} {}", steepest(&on), steepest(&both));
            // Between two steps nothing is left of the rain.
            let between = &on[(3.10 * RATE) as usize..(3.14 * RATE) as usize];
            assert!(top(between) < 1e-6 && top(&plain[96_000..]) > DROPS, "{block}: {}", top(between));
        }
        // Turned off while it is down: back softly, then as if it were not there.
        made(&mut ours, 2.0, 0, 0.35, 480);
        assert!(ours.gains[1] < 0.01);
        set(None, 1);
        let back = made(&mut ours, 1.0, 0, f32::NAN, 480);
        assert!(ours.gains == [1.0; 2] && steepest(&back) <= steepest(&plain));
        TOLD.as_flattened().iter().for_each(|t| t.store(0, Relaxed));
    }

    /// The title's own side: what a voice is told as its frame's start is what the last one was told as its end.
    #[test]
    fn the_titles_voices_go_on_from_where_they_were() {
        let _one = super::super::tests::one();
        set(Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), 1);
        TOLD.as_flattened().iter().for_each(|t| t.store(0, Relaxed));
        let (mut last, mut least, mut most) = ([1.0; KINDS], [1.0f32; KINDS], 0.0f32);
        // An engine, a shot each second, and one that belongs nowhere.
        for n in 0..1000 {
            let shot = if n % 188 < 8 { 0.05 } else { 0.0 };
            for (kind, loud) in [(Kind::Engines, 0.01), (Kind::Shots, shot), (Kind::Shots, shot), (Kind::Other, 1.0), (Kind::Weather, 0.002)] {
                let [now, was] = voice(kind, loud);
                assert_eq!(was, last[kind as usize], "{n} {kind:?}");
                most = most.max((now - was).abs());
                last[kind as usize] = now;
                least[kind as usize] = least[kind as usize].min(now);
            }
            // The second of the same frame is told the same.
            last[Kind::Shots as usize] = voice(Kind::Shots, 0.0)[0];
            frame();
        }
        assert_eq!((least[Kind::Shots as usize], least[Kind::Other as usize]), (1.0, 1.0));
        assert!((0.11..0.2).contains(&least[Kind::Engines as usize]) && least[Kind::Weather as usize] >= 0.34 - 1e-4, "{least:?}");
        let line = told();
        assert!(line.starts_with("gave way: engine and road ") && line.contains(", thunder ") && !line.contains("shots") && told() == "nothing gave way", "{line}");
        // Off: back softly, and then the voices are not looked at any more.
        set(None, 1);
        assert!(works());
        for _ in 0..200 {
            frame();
        }
        assert!(!works() && voice(Kind::Engines, 0.0) == [1.0; 2]);
        SUMS.iter().chain(&TITLES).for_each(|s| s.store(0, Relaxed));
    }

    /// Each kind has its place, and each group something in it.
    #[test]
    fn every_kind_has_its_place() {
        use Kind::*;
        let all = [Steps, Fights, Shots, Handling, Explosions, Engines, Road, Crashes, Doors, Water, Weather, Parachute, Phone, Other, Falls, Jumps, Menus];
        assert!(all.iter().enumerate().all(|(n, k)| *k as usize == n) && all.len() == KINDS);
        let lanes: Vec<_> = all.iter().filter_map(|k| lane(*k)).chain(OURS).collect();
        assert!((0..LANES).all(|i| lanes.contains(&i)) && lane(Other).is_none() && crate::settings::FELT.len() == GROUPS);
    }
}
