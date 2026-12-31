//! Trigger effects of helicopters and planes (see craft.rs). Each of them has its own option.
//!
//! Helicopter, R2 raises the collective and L2 lowers it:
//!
//! - Rotor start: one pulse on R2 per half turn of the rotor, at the title's own rotor speed. The resistance of R2
//!   increases with the lift and disappears for a moment when the skids leave the ground. In the air there are no
//!   pulses, only the resistance of the weight. It decreases in forward flight and increases with the load factor when
//!   the rotor arrests a descent.
//! - Transition to forward flight: both triggers vibrate once.
//! - Landing: L2 becomes firmer close to the ground (ground effect), then one impact per skid, the lower one first.
//! - Shot down: one impact, then R2 is free and L2 stiff. Without the tail rotor, the resistance alternates between
//!   both triggers as the nose turns.
//!
//! Plane, R2 is the throttle and L2 slows it down:
//!
//! - On the ground: one tick per joint of the runway, on R2 for the nose or tail wheel and on L2 for the main wheels,
//!   by the distance rolled and weaker as the wings take over the weight. In the air there are none. On touchdown one
//!   impact per wheel group; the landing gear has impacts as well.
//! - Stall: before it, both triggers vibrate in short bursts at decreasing intervals, like the stick shaker of an
//!   airliner. They end at once when the nose goes down.
//! - Load factor: R2 becomes firmer with each g and is free in weightlessness.
//! - Air resistance: L2, which closes the throttle and brakes, becomes firmer with the speed, and with the rate of descent.
//! - Engine lag: R2 meets a wall ahead of the current engine speed until the engine has caught up.

use crate::craft::{GAP, Legs, Look, Over, Set, Sinks, TICK, by_level, hard, note, thump, tick};
use crate::trigger::Trigger;

/// Positions of R2 (of 255) from which on it counts as touched, and as pulled for take-off.
const TOUCHED: u8 = 10;
const LIFTS: u8 = 40;

/// Rotor angle per pulse (rad): half a turn, for two blades. A maximum speed outside this range (rad/s) is not that of
/// a rotor but of another engine: its ratio to the maximum is valid nevertheless, and the usual speed of a rotor is
/// used.
const TO_A_BEAT: f32 = std::f32::consts::PI;
const A_ROTOR: std::ops::RangeInclusive<f32> = 12.0..=90.0;
const USUAL: f32 = 38.5;
/// Share of the full speed below which the rotor has no pulses. The speed counts as changing if it differed by the
/// second value within the third (s): at a constant speed, and without R2 pulled, there are no pulses.
const SLOWEST: f32 = 0.03;
const CHANGED: f32 = 0.015;
const NEWS: f64 = 0.6;

/// Time for which R2 is free on take-off (s), and the time on the ground before it that is required (s).
const GIVES_WAY: f64 = 0.15;
const STOOD: f64 = 0.6;
/// Speeds over the ground (m/s) from which on the weight decreases, and at which it has disappeared.
const HANGS: [f32; 2] = [6.0, 18.0];
/// Lift on take-off as a share of the maximum, used until it has been measured for the model.
const CARRIES: f32 = 0.5;

/// Duration of the impact of a skid (s), and time after touchdown for which both triggers are otherwise free (s). A
/// flight shorter than the last value (s) does not count as one, unless it ends at 1.5 m/s or more.
const TAP: f64 = 0.09;
const SETTLES: f64 = 0.5;
const A_HOP: f64 = 0.35;
/// Height of the centre on the ground (m), used until it has been measured for the model. It is measured below the
/// second value (m/s). More than the third value (m) above it, the helicopter is in the air even if the title reports
/// it as standing: a newly placed one is reported so until it has flown.
const STANDS_AT: f32 = 1.4;
const STILL: f32 = 0.15;
const IS_OFF: f32 = 0.15;
/// Speed (m/s) above which there is no ground effect.
const CUSHION_TO: f32 = 10.0;

/// Transition to forward flight: required time of hovering (s), slower than the first of the two speeds (m/s); the
/// transition occurs at the second one. Duration of the vibration (s), and time until the next one is possible (s).
const HOVERED: f64 = 1.2;
const INTO_FLIGHT: [f32; 2] = [6.0, 9.5];
const SHAKES: f64 = 0.85;
const NOT_AGAIN: f64 = 10.0;

/// Duration of the impact when the engine or the main rotor fails (s). Rates of turn (rad/s) from which on the loss of
/// the tail rotor has an effect, and at which the effect is strongest.
const IS_HIT: f64 = 0.16;
const SPINS: [f32; 2] = [0.8, 4.0];

/// Values measured for a model: height of the centre on the ground (m), and lift on take-off as a share of the maximum.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Model {
    id: u64,
    high: Option<f32>,
    carries: Option<f32>,
}

/// A touchdown: time, vertical speed (m/s), the trigger of the skid that touches first, and the delay of the other one
/// (s).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Down {
    at: f64,
    fell: f32,
    first: usize,
    apart: f64,
}

pub(crate) struct Heli {
    last: Option<Look>,
    /// Time since which it has been standing or flying.
    since: f64,
    sinks: Sinks,
    /// Completed share of the current half turn, time of its last update, and time of the last pulse.
    turned: f32,
    ticked: f64,
    beat: f64,
    /// Rotor speed as a share of the maximum at its last change, and the time of that change. After it, the last
    /// take-off and the last touchdown.
    came_up: (f32, f64),
    lifted: f64,
    down: Option<Down>,
    /// Time since which it has been hovering, whether that is long enough, and time of the last transition to forward
    /// flight.
    hovers: Option<f64>,
    ready: bool,
    shook: f64,
    /// Time since which it has been shot down in the air; rate of turn of the nose (rad/s, positive to the right).
    lost: Option<f64>,
    spins: f32,
    load: Load,
    /// Whether R2 is pulled for take-off, and the current resistance of the weight (halves of a step).
    pulls: bool,
    weight: u8,
    models: Vec<Model>,
}

const LONG_AGO: f64 = -100.0;

impl Heli {
    pub(crate) const NEW: Self = Self {
        last: None, since: 0.0, sinks: Sinks::NEW, turned: 0.0, ticked: 0.0, beat: LONG_AGO, came_up: (0.0, LONG_AGO), lifted: LONG_AGO, down: None, hovers: None, ready: false,
        shook: LONG_AGO, lost: None, spins: 0.0, load: Load::NEW, pulls: false, weight: 0, models: Vec::new(),
    };

    fn model(&mut self, id: u64) -> &mut Model {
        let at = self.models.iter().position(|m| m.id == id).unwrap_or_else(|| {
            self.models.push(Model { id, high: None, carries: None });
            self.models.len() - 1
        });
        &mut self.models[at]
    }

    fn known(&self) -> Option<&Model> {
        let id = self.last?.model;
        self.models.iter().find(|m| m.id == id)
    }

    /// Rotor speed as a share of its maximum.
    fn share(look: &Look) -> Option<f32> {
        look.turns.map(|[now, most]| (now / most).min(1.0))
    }

    /// Lift as a share of the maximum: the square of the rotor speed times the position of R2.
    fn carries(look: &Look, r2: u8) -> f32 {
        Self::share(look).map_or(0.0, |s| s * s * f32::from(r2) / 255.0)
    }

    /// Whether the height is needed in this frame: on the ground until the model is known and while R2 is pulled, in
    /// the air at low speed.
    pub(crate) fn wants_height(&self, look: &Look, set: Set) -> bool {
        if set.skids | set.rotor == 0 {
            return false;
        }
        if look.stands {
            return self.pulls || self.models.iter().find(|m| m.id == look.model).is_none_or(|m| m.high.is_none());
        }
        // Above 40 m three times per second only.
        look.flat() < CUSHION_TO + 2.0 && self.last.is_none_or(|l| l.high.is_none_or(|h| h < 40.0) || (look.at * 3.0) as u64 != (l.at * 3.0) as u64)
    }

    /// Processes the values of one frame.
    pub(crate) fn see(&mut self, mut look: Look) {
        if look.stands && let Some(high) = look.high.filter(|h| (0.2..8.0).contains(h)) {
            let still = look.flat().hypot(look.speed[2]) < STILL;
            let stood = look.told || self.last.is_none_or(|l| l.stands || l.model != look.model);
            let known = &mut self.model(look.model).high;
            if still && stood || known.is_none() {
                *known = Some(high);
            }
            look.stands = look.told || known.is_some_and(|known| high < known + IS_OFF);
        }
        let was = self.last.replace(look).filter(|w| w.model == look.model && (0.0..GAP).contains(&(look.at - w.at)));
        let Some(was) = was else {
            let models = std::mem::take(&mut self.models);
            // The current rotor speed does not count as a change.
            let came_up = (Self::share(&look).unwrap_or(0.0), LONG_AGO);
            *self = Self { last: Some(look), since: look.at, came_up, models, ..Self::NEW };
            return;
        };
        if let Some(share) = Self::share(&look)
            && (share - self.came_up.0).abs() > CHANGED
        {
            self.came_up = (share, look.at);
        }
        let fell = self.sinks.see(look.speed[2], look.at);
        match (was.stands, look.stands) {
            (true, false) => self.leaves(look),
            (false, true) => self.lands(was, look, fell),
            _ => {}
        }
        self.goes_over(look);
        self.fails(was, look);
        self.load.see(was, look, !look.stands && look.at - self.since > FLOWN);
    }

    /// Detects the loss of the engine or the main rotor in the air, and updates the rate of turn. Damage that was
    /// present before is ignored.
    fn fails(&mut self, was: Look, look: Look) {
        let gone = |look: &Look| look.runs == Some(false) || look.broken[0];
        if look.stands || !gone(&look) {
            self.lost = None;
        } else if self.lost.is_none() && !was.stands && !gone(&was) {
            self.lost = Some(look.at);
            note(|| format!("a helicopter is lost {:.0?} m high: its engine runs {:.0?}, its rotors are broken {:?}, {:.2?} of its speed", look.high, look.runs, look.broken, Self::share(&look)));
        }
        let turned = (was.ahead[1].atan2(was.ahead[0]) - look.ahead[1].atan2(look.ahead[0]) + 3.0 * std::f32::consts::PI).rem_euclid(2.0 * std::f32::consts::PI) - std::f32::consts::PI;
        let passed = (look.at - was.at).max(0.004) as f32;
        self.spins += (turned / passed - self.spins) * (passed / 0.15).min(1.0);
    }

    fn leaves(&mut self, look: Look) {
        let stood = look.at - self.since;
        self.since = look.at;
        if stood >= STOOD && self.pulls {
            (self.lifted, self.weight) = (look.at, 0);
        }
        self.sinks = Sinks::NEW;
    }

    fn lands(&mut self, was: Look, look: Look, fell: f32) {
        let flew = look.at - self.since;
        self.since = look.at;
        if flew < A_HOP && fell < 1.5 {
            return;
        }
        // Negative if the right side was lower: its skid touches first.
        let leans = was.right[2];
        self.down = Some(Down { at: look.at, fell, first: usize::from(leans < -0.01), apart: 0.06 + f64::from(0.5 * leans.abs().min(0.2)) });
        note(|| format!("a helicopter is down after {flew:.1} s, at {fell:.1} m/s, leaning {leans:.2}, its middle {:.2?} m high", look.high));
    }

    /// Detects the transition from hovering to forward flight.
    fn goes_over(&mut self, look: Look) {
        let fast = look.flat();
        if look.stands {
            (self.hovers, self.ready) = (None, false);
        } else if fast < INTO_FLIGHT[0] {
            let since = *self.hovers.get_or_insert(look.at);
            self.ready |= look.at - since >= HOVERED;
        } else {
            self.hovers = None;
            if fast >= INTO_FLIGHT[1] && std::mem::take(&mut self.ready) && look.at - self.shook > NOT_AGAIN {
                self.shook = look.at;
                note(|| format!("a helicopter goes over into flight at {fast:.1} m/s, {:.1?} m high", look.high));
            }
        }
    }

    /// Returns the effects of L2 and R2 at the time `at`.
    pub(crate) fn feel(&mut self, at: f64, pulls: [u8; 2], set: Set) -> [Option<Over>; 2] {
        let passed = (at - self.ticked).clamp(0.0, 0.1) as f32;
        self.ticked = self.ticked.max(at);
        let Some(look) = self.last.filter(|l| at - l.at < GAP) else { return [None; 2] };
        self.pulls = pulls[1] >= LIFTS;
        if set.rotor > 0 && at - self.lifted < 0.05 && self.known().is_none_or(|m| m.carries.is_none()) {
            self.learns(look, pulls[1]);
        }
        let round = self.comes_round(look, passed);
        let mut has = [self.cushion(look, set.skids).map(Over::Heavier), self.lever(look, at, round, pulls[1], set.rotor)];
        // The load factor when the rotor arrests a descent, on R2 in addition to the weight.
        if set.load > 0 && pulls[1] >= TOUCHED && !look.stands && at - self.since > FLOWN {
            has[1] = match (self.load.over(set.load), has[1]) {
                (Some(Over::Heavier(more)), Some(Over::Heavier(weight))) => Some(Over::Heavier(weight + more)),
                (None, over) => over,
                (over, _) => over,
            };
        }
        if set.shudder > 0 && (0.0..SHAKES).contains(&(at - self.shook)) {
            has = [Some(self.shudder(look, at, set.shudder)); 2];
        }
        if set.lost > 0 {
            has = self.falls(look, at, round, set.lost, has);
        }
        if set.skids > 0 && let Some(down) = self.down.filter(|d| at - d.at < SETTLES) {
            has = [0, 1].map(|i| {
                let since = at - down.at - if i == down.first { 0.0 } else { down.apart };
                Some(if (0.0..TAP).contains(&since) { thump(hard(down.fell, set.skids)) } else { Over::Free })
            });
        }
        has
    }

    /// Advances the rotor by `passed` seconds. Returns the number of pulses per second, and whether one is due now.
    fn comes_round(&mut self, look: Look, passed: f32) -> (f32, bool) {
        let rate = look.turns.map_or(0.0, |[now, most]| (now / most).min(1.0) * if A_ROTOR.contains(&most) { most } else { USUAL } / TO_A_BEAT);
        self.turned += rate * passed;
        let turned = self.turned >= 1.0;
        self.turned %= 1.0;
        (rate, turned)
    }

    /// Whether the last pulse is still active. Its duration is limited so that consecutive pulses do not merge.
    fn beats(&self, at: f64, rate: f32) -> bool {
        at - self.beat < f64::from((0.42 / rate.max(0.1)).clamp(0.028, 0.055))
    }

    /// Stores the lift on take-off for the model.
    fn learns(&mut self, look: Look, r2: u8) {
        let carries = Self::carries(&look, r2);
        if (0.1..=1.0).contains(&carries) {
            self.model(look.model).carries = Some(carries);
            note(|| format!("a helicopter leaves the ground, its rotor at {:.2?} of its speed, R2 {r2}: it carries {carries:.2}; {:.0?} kg", Self::share(&look), look.mass));
        }
    }

    /// R2: the pulses of the rotor and the resistance of the weight.
    fn lever(&mut self, look: Look, at: f64, (rate, turned): (f32, bool), r2: u8, level: u8) -> Option<Over> {
        let share = Self::share(&look)?;
        if level == 0 {
            return None;
        }
        if r2 < TOUCHED {
            self.weight = 0;
            return Some(Over::Heavier(0));
        }
        if at - self.lifted < GIVES_WAY {
            return Some(Over::Free);
        }
        // Maximum resistance in halves of a step, by the mass and the selected strength.
        let all = look.mass.map_or(4.0, |kg| 3.0 + (kg / 1000.0).clamp(0.5, 8.0) * 0.6) * by_level(level, [0.6, 1.0, 1.6]);
        let want = if look.stands {
            all * (Self::carries(&look, r2) / self.known().and_then(|m| m.carries).unwrap_or(CARRIES)).min(1.0).powf(1.2)
        } else {
            0.6 * all * (1.0 - ((look.flat() - HANGS[0]) / (HANGS[1] - HANGS[0])).clamp(0.0, 1.0))
        };
        // The resistance changes only if the new value is clearly different, otherwise it would oscillate between two
        // steps. On the ground it changes by whole steps: with halves, the power of the motors would change with each
        // pulse.
        let step = if look.stands { 2.0 } else { 1.0 };
        if (want - f32::from(self.weight)).abs() > 0.7 * step {
            self.weight = ((want / step).round() * step) as u8;
        }
        // One pulse per half turn, on the ground: while the rotor speed changes, and while R2 is pulled.
        let news = at - self.came_up.1 < NEWS || r2 >= LIFTS;
        if turned && look.stands && share >= SLOWEST && news {
            self.beat = at;
        }
        let knock = if self.beats(at, rate) { by_level(level, if share < 0.4 { [4.0, 4.0, 8.0] } else if share < 0.75 { [4.0, 6.0, 10.0] } else { [4.0, 8.0, 12.0] }) as u8 } else { 0 };
        Some(if knock > 0 { Over::Beat(self.weight, knock) } else { Over::Heavier(self.weight) })
    }

    /// Ground effect on L2: the closer the ground, the firmer. Returns halves of a step.
    fn cushion(&self, look: Look, level: u8) -> Option<u8> {
        let (high, fast) = (look.high?, look.flat());
        if level == 0 || look.stands || fast >= CUSHION_TO {
            return None;
        }
        // Approximate diameter of the rotor (m), by the mass.
        let wide = 7.0 + look.mass.map_or(1.0, |kg| (kg / 1000.0).clamp(0.5, 8.0) * 0.8);
        let over = (high - self.known().and_then(|m| m.high).unwrap_or(STANDS_AT)) / wide;
        let near = (1.0 - over).clamp(0.0, 1.0) * (1.0 - (fast / CUSHION_TO).powi(3));
        let more = (by_level(level, [4.0, 6.0, 10.0]) * near.powf(1.3)).round() as u8;
        (more > 0).then_some(more)
    }

    /// Effects after a helicopter has been shot down. The pulses of the rotor are on L2 and slow down as it runs out.
    fn falls(&mut self, look: Look, at: f64, (rate, turned): (f32, bool), level: u8, has: [Option<Over>; 2]) -> [Option<Over>; 2] {
        if let Some(since) = self.lost {
            if turned && Self::share(&look).is_some_and(|share| share >= SLOWEST) {
                self.beat = at;
            }
            let firm = by_level(level, [4.0, 6.0, 10.0]) as u8 + if self.beats(at, rate) { by_level(level, [4.0, 6.0, 6.0]) as u8 } else { 0 };
            return if at - since < IS_HIT { [Some(thump(8)); 2] } else { [Some(Over::Stiff(1, firm)), Some(Over::Free)] };
        }
        let fast = (self.spins.abs() / SPINS[1]).min(1.0);
        if look.stands || !look.broken[1] || self.spins.abs() < SPINS[0] {
            return has;
        }
        // Current direction of the nose: during one half of a turn the resistance is on one trigger, during the other
        // half on the other one.
        let nose = look.ahead[0].atan2(look.ahead[1]) + self.spins * (at - look.at) as f32;
        let most = by_level(level, [5.0, 8.0, 13.0]) * (0.5 + 0.5 * fast);
        [-nose.sin(), nose.sin()].map(|side| Some(Over::Heavier((most * side.max(0.0)).round() as u8)))
    }

    /// Vibration of both triggers at the frequency of the blades, with rising and falling amplitude.
    fn shudder(&self, look: Look, at: f64, level: u8) -> Over {
        let part = ((at - self.shook) / SHAKES) as f32;
        let most = by_level(level, [3.0, 4.0, 7.0]);
        let shakes = (most * (part * std::f32::consts::PI).sin().max(0.0).sqrt()).round().max(2.0) as u8;
        let blades = look.turns.filter(|t| A_ROTOR.contains(&t[1])).map_or(12.0, |t| t[0] / TO_A_BEAT);
        Over::Instead(Trigger::MultiVibration { frequency: blades.clamp(8.0, 16.0) as u8, amplitudes: [shakes; 10] })
    }
}

/// Time in the air (s) before a stall is considered, as for the title's own warning.
const FLOWN: f64 = 1.0;
/// Stall value from which on the warning begins, where the title provides none for the plane, and the distance below it
/// at which the warning ends.
const WARNS: f32 = 0.75;
const OVER: f32 = 0.06;
/// The first bursts and the last ones: interval between two starts, and duration of the vibration (s).
const BURSTS: [[f64; 2]; 2] = [[0.50, 0.16], [0.26, 0.24]];
/// Frequency of the vibration (Hz) before the stall and during it.
const RATTLES: [u8; 2] = [18, 24];

/// Distance between the joints of a runway (m). On grass there is one bump at a random position in each section of this
/// length (m), the second value above this speed (m/s).
const SLAB: f64 = 6.0;
const BUMPS: [f64; 2] = [1.7, 5.0];
const GOES_FAST: f32 = 12.0;
/// Speed (m/s) below which the plane does not count as rolling.
const ROLLS: f32 = 1.2;
/// Time off the ground (s) after which a wheel causes an impact on touchdown; after a shorter one it has only bounced.
/// Durations of a weak and a strong impact (s).
const WAS_OFF: f64 = 0.35;
const KNOCKS: [f64; 2] = [0.11, 0.16];
/// Take-off: lowest speed (m/s), time for which both triggers are free (s), and time until the next one is possible
/// (s).
const TAKES_OFF: f32 = 15.0;
const NOTHING: f64 = 0.32;
const NOT_AT_ONCE: f64 = 3.0;
/// The landing gear locks: duration of the impact on L2 (s), and delay of the one on R2 (s). When it starts to move,
/// both have a weak one.
const CLUNK: f64 = 0.08;
const THE_OTHER: f64 = 0.13;
/// Time constant of the load factor (s); the load factor from which on it is noticeable, and the one below which both
/// triggers are free.
const CARRIED: f32 = 0.15;
const HEAVY: f32 = 1.45;
const FLOATS: f32 = 0.3;
/// Distance of the wall ahead of the engine speed, both as a share of the maximum. R2 pressed against the wall requests
/// more than the engine provides, otherwise the engine would never catch up. From the second value on it counts as
/// caught up.
const AHEAD: f32 = 0.2;
const IS_THERE: f32 = 0.8;
/// If the engine speed has changed by less than the second value during this time (s) with R2 fully pressed, it is the
/// maximum of this plane. R2 counts as fully pressed from the last value on.
const NO_MORE: (f64, f32) = (1.2, 0.02);
const ALL_THE_WAY: f32 = 0.85;

/// Load factor of the wings or the rotor (g), the resistance derived from it (halves of a step), and its maximum in the
/// current turn.
#[derive(Clone, Copy)]
struct Load {
    now: f32,
    weight: u8,
    most: f32,
}

impl Load {
    const NEW: Self = Self { now: 1.0, weight: 0, most: 0.0 };

    /// Processes one frame: acceleration and gravity along the axis through the roof. `flies`: long enough in the air.
    fn see(&mut self, was: Look, look: Look, flies: bool) {
        const G: f32 = 9.81;
        let (up, passed) = (look.up(), (look.at - was.at).max(0.004) as f32);
        let gains = [0, 1, 2].map(|i| (look.speed[i] - was.speed[i]) / passed + if i == 2 { G } else { 0.0 });
        let is = (gains[0] * up[0] + gains[1] * up[1] + gains[2] * up[2]) / G;
        // Higher values are not caused by the wings.
        if is.abs() < 20.0 {
            self.now += (is - self.now) * (passed / CARRIED).min(1.0);
        }
        self.most = self.most.max(self.now);
        if self.now < 1.2 && flies {
            if self.most > 2.0 {
                note(|| format!("it pulled {:.1} g at most, {:.0} m/s now", self.most, look.flat()));
            }
            self.most = 0.0;
        }
    }

    /// Effect of the load factor on a trigger.
    fn over(&mut self, level: u8) -> Option<Over> {
        if self.now < FLOATS {
            self.weight = 0;
            return Some(Over::Free);
        }
        let want = if self.now < HEAVY { 0.0 } else { (by_level(level, [2.0, 3.0, 4.5]) * (self.now - 1.0)).min(by_level(level, [7.0, 11.0, 16.0])) };
        // Changes only if the new value is clearly different, otherwise it would oscillate between two steps.
        if (want - f32::from(self.weight)).abs() > 0.7 || want == 0.0 {
            self.weight = want.round() as u8;
        }
        (self.weight > 0).then_some(Over::Heavier(self.weight))
    }
}

/// Air resistance on L2: the speed at which it begins and the one from which on it no longer increases (m/s), the same for the
/// rate of descent, and the maximum of each part (halves of a step). A plane reaches 60 to 70 m/s in level flight and more
/// than 100 m/s in a dive.
const FAST: ([f32; 2], f32) = ([52.0, 105.0], 9.0);
const FALLS: ([f32; 2], f32) = ([5.0, 45.0], 4.0);

/// The resistance derived from it (halves of a step).
#[derive(Clone, Copy)]
struct Air(u8);

impl Air {
    fn over(&mut self, look: &Look, level: u8) -> Option<Over> {
        let [x, y, z] = look.speed;
        let part = |is: f32, ([from, to], most): ([f32; 2], f32)| most * ((is - from) / (to - from)).clamp(0.0, 1.0);
        let want = by_level(level, [0.65, 1.0, 1.4]) * (part(x.hypot(y).hypot(z), FAST) + part(-z, FALLS));
        // As for the load factor: only a clear difference counts.
        if (want - f32::from(self.0)).abs() > 0.7 || want == 0.0 {
            self.0 = want.round() as u8;
        }
        (self.0 > 0).then_some(Over::Heavier(self.0))
    }
}

/// A wheel group: the main wheels, or the nose or tail wheel.
#[derive(Clone, Copy)]
struct Leg {
    /// Time of its last contact with the ground.
    stood: f64,
    sinks: Sinks,
    /// Time and vertical speed (m/s) of its last touchdown.
    came: (f64, f32),
    /// Number of the last joint (None: not determined yet); time and relative strength of its tick.
    joint: Option<i64>,
    over: (f64, f32),
    /// Compression of its spring at low speed.
    rests: f32,
}

impl Leg {
    const NEW: Self = Self { stood: LONG_AGO, sinks: Sinks::NEW, came: (LONG_AGO, 0.0), joint: None, over: (LONG_AGO, 0.0), rests: 0.0 };
}

/// Pseudo-random number from 0 to 1, always the same for the same argument.
fn anywhere(k: i64) -> f64 {
    let mut x = (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x ^ x >> 27) as u32 as f64 / f64::from(u32::MAX)
}

pub(crate) struct Plane {
    last: Option<Look>,
    /// Time since which it has been flying.
    since: Option<f64>,
    /// Start of the current burst.
    burst: Option<f64>,
    /// Distance rolled (m); the main wheels and the other wheel; time of the last take-off.
    rolled: f64,
    legs: [Leg; 2],
    left: f64,
    /// Times at which the landing gear last locked, and last started to move.
    locked: f64,
    set_off: f64,
    load: Load,
    air: Air,
    /// Time since which R2 has been fully pressed without a change of the engine speed, and that speed. By model: the
    /// highest engine speed reached, as a share of the nominal maximum.
    asks: Option<(f64, f32)>,
    tops: Vec<(u64, f32)>,
    /// For the log file: time at which R2 was last released, and the engine speed after R2 was pressed at once.
    let_go: f64,
    came: Option<(f64, Vec<f32>)>,
}

impl Plane {
    pub(crate) const NEW: Self = Self {
        last: None, since: None, burst: None, rolled: 0.0, legs: [Leg::NEW; 2], left: LONG_AGO, locked: LONG_AGO, set_off: LONG_AGO, load: Load::NEW, air: Air(0), asks: None, tops: Vec::new(),
        let_go: LONG_AGO, came: None,
    };

    /// Processes the values of one frame.
    pub(crate) fn see(&mut self, look: Look) {
        let was = self.last.replace(look).filter(|w| w.model == look.model && (0.0..GAP).contains(&(look.at - w.at)));
        let Some(was) = was else {
            let tops = std::mem::take(&mut self.tops);
            *self = Self { last: Some(look), tops, since: (!look.stands).then_some(look.at), ..Self::NEW };
            for (leg, down) in self.legs.iter_mut().zip(look.legs.map_or([false; 2], |l| l.down)) {
                leg.stood = if down || look.stands { look.at } else { LONG_AGO };
            }
            return;
        };
        if look.stands {
            self.since = None;
        } else {
            self.since.get_or_insert(look.at);
        }
        let passed = (look.at - was.at).max(0.004) as f32;
        self.load.see(was, look, self.since.is_some_and(|since| look.at - since > FLOWN));
        self.rolls(was, look, passed);
        match (was.folds, look.folds) {
            (Some(1 | 2), Some(0 | 3)) => self.locked = look.at,
            (Some(0 | 3), Some(1 | 2)) => self.set_off = look.at,
            _ => {}
        }
        if was.folds != look.folds {
            note(|| format!("a plane's wheels are {:?} now, were {:?}", look.folds, was.folds));
        }
    }

    /// Evaluates the contact of its wheels with the ground.
    fn rolls(&mut self, was: Look, look: Look, passed: f32) {
        let Some(legs) = look.legs else { return };
        let along = look.along();
        self.rolled += f64::from(0.5 * (along + was.along()) * passed);
        let stood = was.legs.is_some_and(|l| l.down != [false; 2]);
        for (i, leg) in self.legs.iter_mut().enumerate() {
            // Vertical speed at the wheel: when the nose goes down, its wheel descends faster than the plane.
            let up = look.speed[2] + (look.ahead[2] - was.ahead[2]) / passed * legs.place[i];
            let fell = leg.sinks.see(up, look.at);
            if !legs.down[i] {
                continue;
            }
            if look.at - leg.stood > WAS_OFF {
                leg.came = (look.at, fell);
                note(|| format!("a plane's {} came down at {fell:.1} m/s, {along:.0} m/s fast, its nose at {:.0}, pressed in {:.2}", ["main wheels", "other wheel"][i], look.nose(), legs.load[i]));
            }
            leg.stood = look.at;
            if along.abs() < 8.0 {
                leg.rests += (legs.load[i] - leg.rests) * if leg.rests == 0.0 { 1.0 } else { 0.1 };
            }
        }
        if stood && legs.down == [false; 2] && along >= TAKES_OFF && look.at - self.left > NOT_AT_ONCE {
            self.left = look.at;
            note(|| format!("a plane leaves the ground at {along:.0} m/s after {:.0} m", self.rolled));
        }
    }

    /// Proximity to a stall: 0 at the title's warning, 1 at the stall. None: below the warning.
    fn stalls(&self, look: Look) -> Option<f32> {
        let from = look.warns.unwrap_or(WARNS).min(0.95);
        let near = look.stall.filter(|&s| s >= if self.burst.is_some() { from - OVER } else { from })?;
        Some(((near - from) / (1.0 - from).max(0.1)).clamp(0.0, 1.0))
    }

    /// Returns the effects of L2 and R2 at the time `at`.
    pub(crate) fn feel(&mut self, at: f64, pulls: [u8; 2], set: Set) -> [Option<Over>; 2] {
        let Some(look) = self.last.filter(|l| at - l.at < GAP) else {
            self.burst = None;
            return [None; 2];
        };
        let flown = self.since.is_some_and(|since| at - since >= FLOWN);
        let shakes = self.stick(look, at, if flown { set.stall } else { 0 });
        if shakes[0].is_some() {
            return shakes;
        }
        let wall = self.spool(look, at, pulls[1], set.spool);
        let mut has = [None, wall.map(|(from, firm)| Over::Stiff(from, firm))];
        if set.load > 0 && flown && let Some(over) = self.load.over(set.load) {
            // The wall of the engine lag remains and becomes firmer.
            has[1] = Some(match (over, wall) {
                (Over::Heavier(more), Some((from, firm))) => Over::Stiff(from, firm + more),
                _ => over,
            });
        }
        if set.load > 0 && flown {
            has[0] = self.air.over(&look, set.load);
        }
        if set.wheels > 0 {
            has = self.ground(look, at, pulls, set.wheels, wall, has);
        }
        has
    }

    /// Engine lag: the zone in which R2 meets the wall, and its strength. None: the engine has caught up.
    fn spool(&mut self, look: Look, at: f64, r2: u8, level: u8) -> Option<(u8, u8)> {
        let ([now, most], idles) = (look.turns?, look.idles.unwrap_or(0.0));
        if idles >= most {
            return None;
        }
        let (is, wants) = (((now - idles) / (most - idles)).clamp(0.0, 1.0), f32::from(r2) / 255.0);
        self.comes_after(at, r2, is);
        // The maximum is determined while R2 is fully pressed.
        let known = self.tops.iter().position(|t| t.0 == look.model);
        if wants < ALL_THE_WAY {
            self.asks = None;
        } else {
            let (since, was) = *self.asks.get_or_insert((at, is));
            if (is - was).abs() >= NO_MORE.1 {
                self.asks = Some((at, is));
            } else if at - since > NO_MORE.0 && known.is_none() {
                self.tops.push((look.model, is));
                note(|| format!("a plane's engine gives {now:.0} of {most:.0} radians a second at most, {idles:.0} at least"));
            }
        }
        let top = known.map_or(1.0, |i| {
            self.tops[i].1 = self.tops[i].1.max(is);
            self.tops[i].1
        });
        let is = is / top.max(0.01);
        if level == 0 || is >= IS_THERE {
            return None;
        }
        let from = ((is + AHEAD) * 10.0).ceil() as u8;
        (from <= 9).then(|| (from, by_level(level, [6.0, 8.0, 12.0]) as u8))
    }

    /// For the log file: writes the engine speed every 0.25 s after R2 was pressed at once.
    fn comes_after(&mut self, at: f64, r2: u8, is: f32) {
        if r2 < 50 {
            self.let_go = at;
        } else if r2 >= 200 && self.came.is_none() && at - self.let_go < 0.4 {
            self.came = Some((at, Vec::new()));
        }
        if let Some((since, came)) = &mut self.came {
            if at - *since >= 0.25 * came.len() as f64 {
                came.push(is);
            }
            if came.len() == 16 {
                note(|| format!("R2 pressed at once in a plane; every quarter of a second its engine was at {came:.2?}"));
                self.came = None;
            }
        }
    }

    /// Adds the effects of the wheels.
    fn ground(&mut self, look: Look, at: f64, pulls: [u8; 2], level: u8, wall: Option<(u8, u8)>, mut has: [Option<Over>; 2]) -> [Option<Over>; 2] {
        if at - self.left < NOTHING {
            return [Some(Over::Free); 2];
        }
        if let Some(legs) = look.legs {
            for i in 0..2 {
                self.joint(look, legs, at, i);
                let leg = self.legs[i];
                let (came, fell) = leg.came;
                let knock = hard(fell, level);
                if at - came < KNOCKS[usize::from(knock >= 6)] {
                    has[i] = Some(thump(knock));
                } else if legs.down[i] && at - leg.over.0 < TICK.min(0.42 * SLAB / f64::from(look.along().abs().max(1.0))) {
                    let more = (by_level(level, [4.0, 6.0, 10.0]) * leg.over.1).round().max(2.0) as u8;
                    has[i] = Some(match (i, wall) {
                        (1, Some((from, firm))) if pulls[1] >= TOUCHED => Over::Stiff(from, firm + more),
                        _ => tick(more, pulls[i]),
                    });
                }
            }
        }
        let since = [at - self.locked, at - self.locked - THE_OTHER];
        if since[0] < THE_OTHER + CLUNK {
            for i in 0..2 {
                if (0.0..CLUNK).contains(&since[i]) {
                    has[i] = Some(thump(by_level(level, [4.0, 5.0, 7.0]) as u8));
                }
            }
        } else if at - self.set_off < 0.75 * CLUNK {
            has = [Some(thump(by_level(level, [3.0, 3.0, 4.0]) as u8)); 2];
        }
        has
    }

    /// Determines whether a wheel group is above the next joint of the runway, or the next bump on grass.
    fn joint(&mut self, look: Look, legs: Legs, at: f64, i: usize) {
        let along = look.along();
        let place = self.rolled + f64::from(along) * (at - look.at).clamp(0.0, 0.1) + f64::from(legs.place[i]);
        let long = if legs.hard { SLAB } else { BUMPS[usize::from(along.abs() > GOES_FAST)] };
        let slab = (place / long).floor();
        // On grass the bump is at a random position in its section.
        let bump = if legs.hard { 0.0 } else { 0.15 + 0.7 * anywhere(slab as i64) };
        let joint = slab as i64 + i64::from(place / long - slab >= bump);
        let leg = &mut self.legs[i];
        let went = leg.joint.map_or(0, |last| (joint - last).abs());
        let rolls = along.abs() >= ROLLS;
        let next = went == 1 && rolls && at - leg.over.0 > 0.4 * long.min(SLAB * 0.3) / f64::from(along.abs());
        if next {
            // The wings take over part of the weight.
            let load = if leg.rests > 0.01 { (legs.load[i] / leg.rests).clamp(0.4, 1.0) } else { 1.0 };
            leg.over = (at, load * if legs.hard { 1.0 } else { 0.5 + 0.7 * anywhere(joint ^ 0x55) as f32 });
        }
        // The position is extrapolated between two frames and may move back and forth across a joint: this does not
        // count twice.
        if next || went != 1 || !rolls {
            leg.joint = Some(joint);
        }
    }

    /// Stall warning, on both triggers or on none.
    fn stick(&mut self, look: Look, at: f64, level: u8) -> [Option<Over>; 2] {
        if level == 0 {
            self.burst = None;
            return [None; 2];
        }
        let Some(near) = self.stalls(look) else {
            if self.burst.take().is_some() {
                note(|| format!("the stick is still again: {:.2?} of a stall, {:.0} m/s, its nose at {:.0}", look.stall, look.flat(), look.nose()));
            }
            return [None; 2];
        };
        if self.burst.is_none() {
            note(|| format!("the stick shakes: {:.2?} of a stall, the title warns from {:.2?} on, {:.0} m/s, its nose at {:.0}", look.stall, look.warns, look.flat(), look.nose()));
        }
        // Consecutive bursts, the first one immediately.
        let [long, rattles] = [0, 1].map(|i| BURSTS[0][i] + (BURSTS[1][i] - BURSTS[0][i]) * f64::from(near));
        let since = *self.burst.get_or_insert(at);
        if at - since >= long {
            self.burst = Some(at);
        }
        let stalled = near >= 1.0;
        if !stalled && at - self.burst.unwrap_or(at) >= rattles {
            return [None; 2];
        }
        let shakes = by_level(level, [3.0, 5.0, 7.0]) as u8 + u8::from(stalled);
        [Some(Over::Instead(Trigger::MultiVibration { frequency: RATTLES[usize::from(stalled)], amplitudes: [shakes; 10] })); 2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feel::FREE;
    use crate::trigger::{encode, strengths};

    const ALL: Set = Set { spool: 0, load: 0, ..Set::ALL };
    const LOAD: Set = Set { load: 2, ..Set::NONE };
    const MAVERICK: Look = Look { model: 7, stands: true, turns: Some([0.0, 38.5]), mass: Some(1800.0), ..Look::NOTHING };
    /// The configured resistance of both triggers: light, from the second zone on.
    const LIGHT: Trigger = Trigger::Feedback { position: 1, strength: 1 };

    /// Effects of L2 and R2 over time, every 5 ms: resistance at the end of the pull (steps), and whether the trigger
    /// vibrates.
    type Told = Vec<(f64, [f32; 2], [bool; 2])>;

    /// Resistance of a trigger at the end of the pull with this effect (steps), and whether it vibrates.
    fn felt(over: Option<Over>) -> (f32, bool) {
        let lever = encode(LIGHT);
        let bytes = over.map_or(lever, |over| over.on(lever));
        let half = bytes[0] == encode(Trigger::Halves([1; 10]))[0];
        (f32::from(strengths(&bytes)[9]) * if half { 0.5 } else { 1.0 }, bytes[0] == 0x26)
    }

    fn new() -> Heli {
        Heli::NEW
    }

    fn plain() -> Plane {
        Plane::NEW
    }

    /// Simulates a flight at this frame rate, with slightly irregular intervals. `goes` provides the values of each
    /// frame and the positions of L2 and R2.
    fn flight(heli: &mut Heli, fps: f64, seconds: f64, set: Set, goes: impl Fn(f64) -> (Look, [u8; 2])) -> Told {
        let (mut told, mut next, mut t) = (vec![], 0.0, 0.0);
        let mut pulls = [0; 2];
        while t < seconds {
            if t >= next {
                let (look, now) = goes(t);
                (pulls, next) = (now, next + (1.0 + 0.3 * (t * 41.0).sin()) / fps);
                heli.see(Look { at: 100.0 + t, ..look });
            }
            let has = heli.feel(100.0 + t, pulls, set).map(felt);
            told.push((t, has.map(|h| h.0), has.map(|h| h.1)));
            t += 0.005;
        }
        told
    }

    const FPS: [f64; 4] = [22.0, 40.0, 60.0, 120.0];

    /// Times at which R2 increases by two steps or more at once, except from zero: the pulses.
    fn beats(told: &Told) -> Vec<f64> {
        told.windows(2).filter(|w| w[0].1[1] > 0.0 && w[1].1[1] >= w[0].1[1] + 1.9 && !w[1].2[1]).map(|w| w[1].0).collect()
    }

    /// The rotor starts and would reach its full speed after 9.4 s, with R2 fully pressed; take-off at 8 s.
    fn takes_off(t: f64) -> (Look, [u8; 2]) {
        let share = (t / 9.4).min(1.0) as f32;
        let up = t >= 8.0;
        let speed = [0.0, if t > 12.0 { ((t - 12.0) * 4.0).min(30.0) as f32 } else { 0.0 }, if up { 1.5 } else { 0.0 }];
        (Look { turns: Some([38.5 * share, 38.5]), stands: !up, speed, high: Some(if up { 1.4 + 1.5 * (t as f32 - 8.0) } else { 1.4 }), ..MAVERICK }, [0, 255])
    }

    #[test]
    fn the_rotor_comes_up_beat_by_beat_and_the_ground_lets_go() {
        for fps in FPS {
            let mut heli = Heli::NEW;
            let told = flight(&mut heli, fps, 20.0, Set { shudder: 0, ..ALL }, takes_off);
            let all = beats(&told);
            // Two per turn: 6.1 turns per second at full speed, and 0.5 * acceleration * t^2 of them until take-off.
            let turns = 38.5 / (2.0 * std::f64::consts::PI) * 8.0 * 8.0 / (2.0 * 9.4);
            assert!((all.len() as f64 - 2.0 * turns).abs() <= 3.0, "{fps}: {} beats, {turns} turns", all.len());
            // Slow at first, with decreasing intervals; only a few in the first two seconds.
            let gaps: Vec<f64> = all.windows(2).map(|w| w[1] - w[0]).collect();
            assert!(gaps[0] > 0.5 && *gaps.last().unwrap() < 0.12 && gaps.iter().zip(&gaps[3..]).all(|(a, b)| *b < a + 0.004), "{fps}: {gaps:?}");
            assert!((1..=4).contains(&all.iter().filter(|b| **b < 2.0).count()), "{fps}: {all:?}");
            // After take-off no further pulse, and R2 is free from that frame on.
            assert!(*all.last().unwrap() < 8.06, "{fps}: {:?}", all.last());
            let first = told.iter().find(|(t, r, _)| *t > 7.9 && r[1] == 0.0).expect("it gives way").0;
            assert!((8.0..8.06).contains(&first), "{fps}: {first}");
            // Increasing resistance before take-off, measured without the pulses; then that of the weight, and none in
            // forward flight.
            let at = |t: f64| told.iter().filter(|r| (r.0 - t).abs() < 0.12).map(|r| r.1[1]).fold(f32::MAX, f32::min);
            let carried = [1.0, 3.0, 5.0, 6.5, 7.8].map(at);
            assert!(carried.windows(2).all(|w| w[1] >= w[0]) && carried[0] == 1.0 && carried[4] >= 2.9, "{fps}: {carried:?}");
            assert!((2.0..carried[4]).contains(&at(10.0)) && at(18.5) == 1.0, "{fps}: {} {}", at(10.0), at(18.5));
        }
    }

    /// No pulses while R2 is not pulled or the rotor speed is constant. When the rotor runs out, the intervals
    /// increase.
    #[test]
    fn a_constant_rotor_speed_has_no_pulses() {
        let runs = |share: f64, r2: u8| (Look { turns: Some([38.5 * share as f32, 38.5]), ..MAVERICK }, [0, r2]);
        for fps in FPS {
            assert!(beats(&flight(&mut new(), fps, 6.0, ALL, |_| runs(1.0, 20))).is_empty(), "the finger rests on it");
            assert!(beats(&flight(&mut new(), fps, 6.0, ALL, |t| runs((t / 6.0).min(1.0), 0))).is_empty(), "the finger is off it");
            assert_eq!(beats(&flight(&mut new(), fps, 6.0, Set { rotor: 0, ..ALL }, |t| runs((t / 6.0).min(1.0), 255))), [0.0; 0]);
            let out = beats(&flight(&mut new(), fps, 9.0, ALL, |t| runs(1.0 - t / 9.0, 20)));
            let gaps: Vec<f64> = out.windows(2).map(|w| w[1] - w[0]).collect();
            assert!(gaps.len() > 20 && gaps.iter().zip(&gaps[3..]).all(|(a, b)| *b > a - 0.004), "{fps}: {gaps:?}");
        }
    }

    /// Descent from 20 m at `sinks` (m/s) with L2 pressed; `leans`: vertical component of the right side, negative if
    /// it is lower.
    fn lands(leans: f32, sinks: f32) -> impl Fn(f64) -> (Look, [u8; 2]) {
        move |t| {
            let high = 1.4 + (20.0 - sinks * t as f32).max(0.0);
            let down = high <= 1.4;
            // Level once both skids are on the ground.
            let leans = if down { 0.0 } else { leans };
            let sideways = (1.0 - leans * leans).sqrt();
            let look = Look { turns: Some([38.5, 38.5]), stands: down, high: Some(high), speed: [0.0, 0.0, if down { 0.0 } else { -sinks }], right: [sideways, 0.0, leans], ..MAVERICK };
            (look, [200, 0])
        }
    }

    #[test]
    fn the_ground_is_a_cushion_and_then_a_tap_for_each_skid() {
        for fps in FPS {
            for (leans, first) in [(-0.1, 1), (0.1, 0), (0.0, 0)] {
                let mut heli = Heli::NEW;
                heli.models.push(Model { id: 7, high: Some(1.4), carries: None });
                let told = flight(&mut heli, fps, 14.0, ALL, lands(leans, 1.9));
                let down = 20.0 / 1.9;
                let l2 = |t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[0];
                // No effect at 15 m, then increasing resistance.
                let near = [2.5, 7.0, 8.5, 9.5, 10.3].map(l2);
                assert!(near[0] == 1.0 && near.windows(2).all(|w| w[1] >= w[0]) && near[4] >= 3.0, "{fps}: {near:?}");
                let taps = [0, 1].map(|i| told.iter().filter(|r| r.2[i]).map(|r| r.0).collect::<Vec<_>>());
                assert!(taps.iter().all(|t| (0.08..0.1).contains(&(t.last().unwrap() - t[0]))), "{fps}: {taps:?}");
                assert!((down..down + 0.07).contains(&taps[first][0]) && (0.055..0.13).contains(&(taps[1 - first][0] - taps[first][0])), "{fps} {leans}: {taps:?}");
                // After that both triggers are free for a moment, then the configured resistance is back.
                assert_eq!((told.iter().find(|r| r.0 > down + 0.35).unwrap().1, told.last().unwrap().1), ([0.0; 2], [1.0; 2]));
            }
        }
        // The faster the descent, the stronger the impacts.
        let how = |sinks: f32| flight(&mut new(), 40.0, 60.0, ALL, lands(0.0, sinks)).iter().filter(|r| r.2[0]).map(|r| r.1[0]).fold(0.0, f32::max);
        assert_eq!([0.5, 1.9, 4.5, 8.0].map(how), [3.0, 5.0, 7.0, 8.0]);
    }

    /// The title reports a newly placed helicopter as standing at any height until it has flown fast: its height is
    /// more reliable. Hovering low after that is not a touchdown.
    #[test]
    fn a_helicopter_in_the_air_is_detected_by_its_height() {
        for fps in FPS {
            let rises = |t: f64| {
                // From 2 s on it climbs at 0.5 m/s, and hovers 2 m higher.
                let up = (0.5 * (t - 2.0)).clamp(0.0, 2.0) as f32;
                (Look { turns: Some([38.5, 38.5]), stands: true, told: false, high: Some(1.1 + up), speed: [0.0, 0.0, if up > 0.0 && up < 2.0 { 0.5 } else { 0.0 }], ..MAVERICK }, [0, 255])
            };
            let told = flight(&mut new(), fps, 12.0, ALL, rises);
            let gave = told.iter().find(|r| r.1[1] == 0.0).expect("it gives way").0;
            assert!((2.25..2.4).contains(&gave) && told.iter().all(|r| r.2 == [false; 2]), "{fps}: {gave}");
        }
    }

    /// The title's report alternates while the helicopter stands; a short hop is not a touchdown.
    #[test]
    fn an_alternating_report_is_no_touchdown() {
        let told = flight(&mut new(), 40.0, 5.0, ALL, |t| (Look { turns: Some([38.5, 38.5]), stands: (t * 8.0) as u32 % 2 == 0, high: Some(1.4), ..MAVERICK }, [0, 120]));
        assert!(told.iter().all(|r| r.2 == [false; 2] && r.1[1] > 0.0), "no tap, and it never gives way");
    }

    #[test]
    fn it_shakes_once_as_it_goes_over_into_flight() {
        let goes = |t: f64| {
            // Hovers for 3 s, accelerates to 25 m/s, is slow for only 0.5 s, then fast again.
            let fast = if t < 3.0 { 1.0 } else if t < 9.0 { (4.0 * (t - 3.0)).min(25.0) } else if t < 9.5 { 3.0 } else { 20.0 };
            (Look { turns: Some([38.5, 38.5]), stands: false, high: Some(60.0), speed: [0.0, fast as f32, 0.0], ..MAVERICK }, [0, 255])
        };
        for fps in FPS {
            let told = flight(&mut new(), fps, 14.0, ALL, goes);
            let shakes: Vec<f64> = told.iter().filter(|r| r.2 == [true; 2]).map(|r| r.0).collect();
            // At 9.5 m/s (34 km/h).
            assert!((5.37..5.45).contains(&shakes[0]) && (0.8..0.9).contains(&(shakes.last().unwrap() - shakes[0])), "{fps}: {} {}", shakes[0], shakes.last().unwrap());
            assert!(flight(&mut new(), fps, 14.0, Set { shudder: 0, ..ALL }, goes).iter().all(|r| r.2 == [false; 2]));
        }
    }

    /// Simulates a plane: `goes` provides the stall value and whether it is on the ground. Returns the bursts with
    /// start, end and amplitude.
    fn stick(fps: f64, seconds: f64, warns: Option<f32>, goes: impl Fn(f64) -> (f32, bool)) -> Vec<(f64, f64, u8)> {
        let (mut plane, mut all, mut next, mut t) = (Plane::NEW, Vec::<(f64, f64, u8)>::new(), 0.0, 0.0);
        let mut was = false;
        while t < seconds {
            if t >= next {
                let (stall, stands) = goes(t);
                plane.see(Look { at: 50.0 + t, stands, stall: Some(stall), warns, speed: [0.0, 40.0, 0.0], ..MAVERICK });
                next += (1.0 + 0.3 * (t * 37.0).sin()) / fps;
            }
            let has = plane.feel(50.0 + t, [0, 255], ALL);
            assert_eq!(has[0], has[1], "both of them");
            if let Some(Over::Instead(Trigger::MultiVibration { amplitudes, .. })) = has[0] {
                if !was {
                    all.push((t, t, 0));
                }
                let last = all.last_mut().unwrap();
                (last.1, last.2) = (t, last.2.max(amplitudes[0]));
            }
            was = has[0].is_some();
            t += 0.005;
        }
        all
    }

    #[test]
    fn the_stick_shakes_before_a_stall_and_is_still_as_the_nose_goes_down() {
        for fps in FPS {
            // The nose rises until the stall at 12 s and goes down at 14 s.
            let goes = |t: f64| (if t < 14.0 { (t / 12.0).min(1.05) } else { 0.3 } as f32, false);
            let bursts = stick(fps, 20.0, Some(0.7), goes);
            assert!((8.4..8.5).contains(&bursts[0].0), "{fps}: where the title would warn: {bursts:?}");
            let gaps: Vec<f64> = bursts.windows(2).map(|w| w[1].0 - w[0].1).collect();
            assert!(gaps.len() >= 5 && gaps[0] > 0.3 && *gaps.last().unwrap() < 0.1 && gaps.windows(2).all(|w| w[1] <= w[0] + 0.03), "{fps}: closer and closer: {gaps:?}");
            let last = bursts.last().unwrap();
            assert!((13.98..14.06).contains(&last.1) && last.1 - last.0 > 1.8 && last.2 == 6, "{fps}: all along in the stall, and gone at once: {last:?}");
            // Without a warning value of the title: from 0.75 on.
            assert!((9.0..9.1).contains(&stick(fps, 20.0, None, goes)[0].0));
        }
    }

    #[test]
    fn it_does_not_shake_on_the_ground_or_just_off_it() {
        for fps in FPS {
            assert!(stick(fps, 5.0, None, |_| (0.95, true)).is_empty(), "on the ground");
            let first = stick(fps, 5.0, None, |t| (0.95, t < 2.0))[0].0;
            assert!((2.98..3.1).contains(&first), "{fps}: {first}");
            assert!(stick(fps, 5.0, Some(0.9), |t| (0.85 + 0.03 * (t * 9.0).sin() as f32, false)).is_empty(), "near it only");
        }
    }

    /// Without new values of the title there is no effect, and a released trigger has no resistance.
    #[test]
    fn effects_end_without_new_values_of_the_title() {
        let mut heli = Heli::NEW;
        heli.see(Look { at: 100.0, turns: Some([30.0, 38.5]), ..MAVERICK });
        assert!(heli.feel(100.1, [0, 255], ALL)[1].is_some() && heli.feel(101.0, [0, 255], ALL) == [None; 2]);
        // No readable engine: neither pulses nor weight.
        heli.see(Look { at: 101.1, turns: None, ..MAVERICK });
        assert_eq!(heli.feel(101.15, [0, 255], ALL), [None; 2]);
        assert_eq!(Over::Free.on(encode(LIGHT)), FREE);
    }

    /// Simulates a plane at this frame rate, with slightly irregular intervals. `goes` provides the values of each
    /// frame and the positions of L2 and R2. Returns the effects of both triggers every 5 ms.
    fn flies(plane: &mut Plane, fps: f64, seconds: f64, set: Set, goes: impl Fn(f64) -> (Look, [u8; 2])) -> Vec<(f64, [Option<Over>; 2])> {
        let (mut told, mut next, mut t, mut pulls) = (vec![], 0.0, 0.0, [0; 2]);
        while t < seconds {
            if t >= next {
                let (look, now) = goes(t);
                (pulls, next) = (now, next + (1.0 + 0.3 * (t * 41.0).sin()) / fps);
                plane.see(Look { at: 100.0 + t, ..look });
            }
            told.push((t, plane.feel(100.0 + t, pulls, set)));
            t += 0.005;
        }
        told
    }

    /// Times at which an effect that satisfies `is` begins on a trigger.
    fn begins(told: &[(f64, [Option<Over>; 2])], i: usize, is: impl Fn(Over) -> bool) -> Vec<f64> {
        let has = |o: Option<Over>| o.is_some_and(&is);
        told.windows(2).filter(|w| has(w[1].1[i]) && !has(w[0].1[i])).map(|w| w[1].0).collect()
    }

    const PLANE: Look = Look { model: 5, stands: true, turns: Some([100.0, 100.0]), ..Look::NOTHING };
    /// The nose wheel is 4 m ahead of the centre, the main wheels 1 m behind it.
    const LEGS: Legs = Legs { down: [true; 2], hard: true, place: [-1.0, 4.0], load: [0.5; 2] };
    const WHEELS: Set = Set { wheels: 2, ..Set::NONE };

    /// Take-off: acceleration of 3 m/s^2, nose wheel up at 35 m/s, main wheels at 42 m/s.
    fn takes_off_fast(t: f64) -> (Look, [u8; 2]) {
        let fast = 3.0 * t as f32;
        let down = [fast < 42.0, fast < 35.0];
        (Look { speed: [0.0, fast, if down[0] { 0.0 } else { 2.0 }], stands: down[0], legs: Some(Legs { down, ..LEGS }), ..PLANE }, [0, 255])
    }

    #[test]
    fn a_runway_is_felt_joint_by_joint_until_the_ground_is_gone() {
        for fps in FPS {
            let told = flies(&mut plain(), fps, 18.0, WHEELS, takes_off_fast);
            // A tick is a single pulse of the motor on a trigger that is not pressed (L2), and a short increase of the
            // resistance on a pressed one (R2).
            let l2 = begins(&told, 0, |o| matches!(o, Over::Instead(Trigger::MultiVibration { frequency: 25, .. })));
            let r2 = begins(&told, 1, |o| matches!(o, Over::Beat(0, _)));
            // One for every 6 m that each wheel group has rolled, and none while it is in the air.
            let at = |metres: f64| (metres / 1.5).sqrt();
            let joints = |place: f64, until: f64| (0..200).map(|k| 6.0 * k as f64 - place).filter(|m| *m > 0.0 && 3.0 * at(*m) > 1.4 && *m < 1.5 * until * until).map(at).collect::<Vec<_>>();
            for (had, wanted) in [(&l2, joints(-1.0, 14.0)), (&r2, joints(4.0, 35.0 / 3.0))] {
                assert!((had.len() as i32 - wanted.len() as i32).abs() <= 1, "{fps}: {} {}", had.len(), wanted.len());
                let off = had.iter().map(|h| wanted.iter().map(|w| (h - w).abs()).fold(9.0, f64::min)).fold(0.0, f64::max);
                assert!(off < 0.03, "{fps}: each where it is true: {off}");
            }
            assert!(*r2.last().unwrap() < 35.0 / 3.0 + 0.05 && (13.8..14.05).contains(l2.last().unwrap()), "{fps}");
            // Take-off: both triggers are free for a moment, and there are no further ticks.
            let gone = begins(&told, 1, |o| o == Over::Free);
            assert!(gone.len() == 1 && (14.0..14.06).contains(&gone[0]) && begins(&told, 0, |o| o == Over::Free) == gone, "{fps}: {gone:?}");
            assert!(told.iter().filter(|r| r.0 > gone[0] + 0.33).all(|r| r.1 == [None; 2]), "{fps}");
        }
        // Without the option there is no effect. While taxiing, the ticks are separate.
        assert!(flies(&mut plain(), 40.0, 18.0, Set { wheels: 0, ..Set::ALL }, |t| (Look { turns: None, ..takes_off_fast(t).0 }, [0, 255])).iter().all(|r| r.1 == [None; 2]));
        let taxi = begins(&flies(&mut plain(), 40.0, 10.0, WHEELS, |_| (Look { speed: [0.0, 5.0, 0.0], legs: Some(LEGS), ..PLANE }, [0, 60])), 1, |_| true);
        assert!(taxi.len() == 8 && taxi.windows(2).all(|w| (1.19..1.21).contains(&(w[1] - w[0]))), "{taxi:?}");
        // On grass, neither the positions of the bumps nor their strengths are regular.
        let grass = flies(&mut plain(), 60.0, 20.0, WHEELS, |_| (Look { speed: [0.0, 5.0, 0.0], legs: Some(Legs { hard: false, ..LEGS }), ..PLANE }, [0, 60]));
        let bumps = begins(&grass, 1, |_| true);
        let gaps: Vec<f64> = bumps.windows(2).map(|w| w[1] - w[0]).collect();
        let (least, most) = (gaps.iter().copied().fold(9.0, f64::min), gaps.iter().copied().fold(0.0, f64::max));
        assert!((50..=62).contains(&bumps.len()) && least < 0.25 && most > 0.45, "{} {least} {most}", bumps.len());
    }

    /// Touchdown at 1.5 m/s and 45 m/s; the nose wheel follows 1.2 s later and descends faster than the plane.
    #[test]
    fn it_comes_down_on_its_main_wheels_first() {
        let lands = |t: f64| {
            let (main, nose) = (t >= 3.0, t >= 4.2);
            let up = if nose { 0.0 } else if t > 4.0 { 5.0 * (4.2 - t) / 0.2 } else { 5.0 } as f32;
            let look = Look { speed: [0.0, 45.0, if main { 0.0 } else { -1.5 }], ahead: [0.0, up.to_radians().cos(), up.to_radians().sin()], stands: main, legs: Some(Legs { down: [main, nose], ..LEGS }), ..PLANE };
            (look, [200, 0])
        };
        for fps in FPS {
            let told = flies(&mut plain(), fps, 6.0, WHEELS, lands);
            let knock = |o: Over| matches!(o, Over::Instead(Trigger::MultiVibration { frequency: 10, .. }));
            let knocks = [0, 1].map(|i| begins(&told, i, knock));
            assert!(knocks[0].len() == 1 && (3.0..3.06).contains(&knocks[0][0]) && knocks[1].len() == 1 && (4.2..4.26).contains(&knocks[1][0]), "{fps}: {knocks:?}");
            // 1.5 m/s corresponds to 5 of 8; the nose goes down at 25 degrees per second, which is 1.7 m/s at its
            // wheel.
            let how = |i: usize| told.iter().find_map(|r| r.1[i].filter(|&o| knock(o))).unwrap();
            assert_eq!([how(0), how(1)], [thump(5), thump(5)], "{fps}");
            // No ticks before touchdown, and after it only those of the wheels on the ground.
            assert!(begins(&told, 0, |o| matches!(o, Over::Beat(..))).iter().all(|&t| t > 3.0) && begins(&told, 1, |_| true).iter().all(|&t| t > 4.2), "{fps}");
        }
        // A wheel that only bounces does not cause an impact each time.
        let bounces = |t: f64| (Look { speed: [0.0, 45.0, 0.0], legs: Some(Legs { down: [(t * 6.0).fract() > 0.3; 2], ..LEGS }), ..PLANE }, [0, 255]);
        assert!(flies(&mut plain(), 40.0, 5.0, WHEELS, bounces).iter().all(|r| !matches!(r.1[1], Some(Over::Instead(_)))));
    }

    #[test]
    fn its_folded_wheels_lock_one_after_the_other() {
        // The landing gear starts to retract at 1 s and is up at 4 s; it starts to extend at 6 s and is down at 9 s.
        let folds = |t: f64| (Look { stands: false, speed: [0.0, 60.0, 0.0], folds: Some([0, 1, 3, 2, 0][[1.0, 4.0, 6.0, 9.0].iter().filter(|&&s| t >= s).count()]), ..PLANE }, [0, 255]);
        for fps in FPS {
            let told = flies(&mut plain(), fps, 11.0, WHEELS, folds);
            let [l2, r2] = [0, 1].map(|i| begins(&told, i, |_| true));
            assert!(l2.len() == 4 && r2.len() == 4, "{fps}: {l2:?} {r2:?}");
            for (i, at) in [1.0, 4.0, 6.0, 9.0].into_iter().enumerate() {
                let apart = if i % 2 == 0 { 0.0 } else { 0.13 };
                assert!((at..at + 0.06).contains(&l2[i]) && (r2[i] - l2[i] - apart).abs() < 0.011, "{fps}: {l2:?} {r2:?}");
            }
        }
    }

    /// Level flight for 2 s, a pull-up at 4 g, weightlessness at the top, then level flight again.
    #[test]
    fn the_load_of_the_wings_is_on_r2() {
        let g = |t: f64| if t < 2.0 { 1.0 } else if t < 4.0 { 4.0 } else if t < 6.0 { 0.0 } else { 1.0 };
        // Vertical speed: the integral of the load factor minus 1 g, with the roof pointing up all the time.
        let up = |t: f64| 9.81 * ((t.min(2.0) * 0.0) + 3.0 * (t.clamp(2.0, 4.0) - 2.0) - (t.clamp(4.0, 6.0) - 4.0));
        for fps in FPS {
            let told = flies(&mut plain(), fps, 9.0, LOAD, |t| (Look { stands: false, speed: [0.0, 40.0, up(t) as f32 / 10.0], ..PLANE }, [0, 255]));
            let told_g = flies(&mut plain(), fps, 9.0, LOAD, |t| (Look { stands: false, speed: [0.0, 40.0, up(t) as f32], ..PLANE }, [0, 255]));
            let is = |t: f64| told_g.iter().find(|r| r.0 >= t).unwrap().1[1];
            assert!(is(1.9).is_none() && is(8.5).is_none(), "{fps}: {:?} {:?} {}", is(1.9), is(8.5), g(1.0));
            let heavy = |t: f64| match is(t) { Some(Over::Heavier(a)) => a, o => panic!("{fps} {t}: {o:?}") };
            // 4 g: 4 to 5 steps, reached gradually.
            assert!((8..=10).contains(&heavy(3.5)) && heavy(2.15) < heavy(3.5) && is(5.5) == Some(Over::Free), "{fps}: {} {}", heavy(2.15), heavy(3.5));
            assert!(told.iter().all(|r| r.1[0].is_none()), "{fps}: slow, and hardly any descent");
        }
        // Shaking on the ground is not a load factor.
        let shaken = flies(&mut plain(), 40.0, 5.0, LOAD, |t| (Look { speed: [0.0, 30.0, 1.5 * (t * 20.0).sin() as f32], ..PLANE }, [0, 255]));
        assert!(shaken.iter().all(|r| r.1 == [None; 2]));
    }

    /// Level flight, a dive that becomes faster, and a climb that becomes slower.
    #[test]
    fn a_dive_is_stiff_on_l2_and_a_climb_is_not() {
        for fps in FPS {
            let speed = |t: f64| match t as f32 { t if t < 3.0 => [0.0, 64.0, 0.0], t if t < 8.0 => { let v = 64.0 + 8.0 * (t - 3.0); [0.0, 0.8 * v, -0.6 * v] } t => { let v = 104.0 - 14.0 * (t - 8.0); [0.0, 0.8 * v, 0.6 * v] } };
            let told = flies(&mut plain(), fps, 13.0, LOAD, |t| (Look { stands: false, speed: speed(t), ..PLANE }, [60, 0]));
            let l2 = |t: f64| match told.iter().find(|r| r.0 >= t).unwrap().1[0] { Some(Over::Heavier(n)) => n, None => 0, o => panic!("{fps} {t}: {o:?}") };
            assert!((1..=3).contains(&l2(2.9)) && (5..=9).contains(&l2(4.5)) && (11..=13).contains(&l2(7.9)) && l2(12.5) == 0, "{fps}: {} {} {} {}", l2(2.9), l2(4.5), l2(7.9), l2(12.5));
            // It increases step by step, without going back and forth.
            let course: Vec<u8> = (31..79).map(|t| l2(f64::from(t) / 10.0)).collect();
            assert!(course.windows(2).all(|w| w[1] >= w[0] && w[1] <= w[0] + 5), "{fps}: {course:?}");
        }
    }

    /// Descent at 14 m/s; from 2 s on the rotor arrests it with 2.5 g.
    #[test]
    fn arresting_a_descent_is_heavy_on_r2() {
        for fps in FPS {
            let sinks = |t: f64| (Look { stands: false, turns: Some([38.5, 38.5]), speed: [0.0, 25.0, (-14.0 + 1.5 * 9.81 * (t - 2.0).clamp(0.0, 0.95)) as f32], ..MAVERICK }, [0, 255]);
            let told = flight(&mut new(), fps, 6.0, LOAD, sinks);
            let r2 = |t: f64| told.iter().find(|r| r.0 >= t).unwrap().1[1];
            assert_eq!((r2(1.8), r2(4.5)), (1.0, 1.0), "{fps}");
            assert!(r2(2.8) >= 2.5 && told.iter().all(|r| r.1[0] == 1.0), "{fps}: {}", r2(2.8));
            // In addition to the resistance of the weight, which requires a lower speed.
            let hangs = Set { rotor: 2, ..LOAD };
            let slow = flight(&mut new(), fps, 6.0, hangs, |t| { let (look, pulls) = sinks(t); (Look { speed: [0.0, 5.0, look.speed[2]], ..look }, pulls) });
            let at = |t: f64| slow.iter().find(|r| r.0 >= t).unwrap().1[1];
            assert!(at(1.8) >= 2.0 && at(2.8) >= at(1.8) + 1.5, "{fps}: {} {}", at(1.8), at(2.8));
        }
    }

    /// R2 is fully pressed at 1 s. `needs`: time until the engine has reached its full speed (s).
    fn revs(needs: f64) -> impl Fn(f64) -> (Look, [u8; 2]) {
        move |t| {
            let is = 40.0 + 60.0 * ((t - 1.0) / needs).clamp(0.0, 1.0) as f32;
            (Look { turns: Some([is, 100.0]), idles: Some(40.0), ..PLANE }, [0, if t < 1.0 { 0 } else { 255 }])
        }
    }

    #[test]
    fn an_engine_that_needs_time_holds_r2_back() {
        let only = Set { spool: 2, ..Set::NONE };
        for fps in FPS {
            let told = flies(&mut plain(), fps, 8.0, only, revs(4.0));
            assert!(told.iter().all(|r| r.1[0].is_none()), "L2 has nothing of it");
            // The wall is two zones ahead of the engine speed and disappears once the engine has almost caught up.
            let from = |t: f64| match told.iter().find(|r| r.0 >= t).unwrap().1[1] { Some(Over::Stiff(from, 8)) => from, None => 10, o => panic!("{o:?}") };
            assert_eq!([0.5, 1.2, 2.1, 3.1, 4.1, 4.5, 6.0].map(from), [2, 3, 5, 8, 10, 10, 10], "{fps}");
            // Zone by zone, and never back.
            assert!((10..80).map(|i| from(f64::from(i) * 0.1)).collect::<Vec<_>>().windows(2).all(|w| w[1] >= w[0]), "{fps}");
            let fast = flies(&mut plain(), fps, 3.0, only, revs(0.4));
            assert!(fast.iter().filter(|r| r.0 > 1.4).all(|r| r.1[1].is_none()), "{fps}: a propeller is there at once");
        }
        // An engine that never exceeds 55 of 100: the wall applies until this is known to be its maximum, and not again
        // after that.
        let mut plane = Plane::NEW;
        let dull = flies(&mut plane, 40.0, 6.0, only, |t| (Look { turns: Some([55.0, 100.0]), idles: Some(40.0), ..PLANE }, [0, if t < 1.0 { 0 } else { 255 }]));
        assert!(dull.iter().filter(|r| r.0 > 2.3).all(|r| r.1[1].is_none()));
        let again = |t: f64| (Look { turns: Some([40.0 + 15.0 * ((t - 1.0) / 2.0).clamp(0.0, 1.0) as f32, 100.0]), idles: Some(40.0), ..PLANE }, [0, if t < 1.0 { 0 } else { 255 }]);
        plane.see(Look { at: 90.0, ..PLANE });
        let known = flies(&mut plane, 40.0, 5.0, only, again);
        // From idle to this maximum in 2 s: the wall now refers to it.
        let from = |t: f64| match known.iter().find(|r| r.0 >= t).unwrap().1[1] { Some(Over::Stiff(from, _)) => from, _ => 10 };
        assert_eq!([0.5, 2.05, 3.1, 4.5].map(from), [2, 8, 10, 10], "it is known of this model");
    }

    #[test]
    fn a_helicopter_that_is_shot_down() {
        let only = Set { lost: 2, ..Set::NONE };
        let flying = Look { stands: false, runs: Some(true), turns: Some([38.5, 38.5]), high: Some(50.0), ..MAVERICK };
        for fps in FPS {
            // The engine fails at 2 s at a height of 50 m; touchdown at 5 s.
            let falls = |t: f64| (Look { runs: Some(t < 2.0), stands: t >= 5.0, turns: Some([38.5 * (1.0 - 0.3 * (t - 2.0).clamp(0.0, 3.0) as f32), 38.5]), ..flying }, [0, 255]);
            let mut heli = new();
            let mut all = vec![];
            let (mut next, mut t) = (0.0, 0.0);
            while t < 7.0 {
                if t >= next {
                    heli.see(Look { at: 100.0 + t, ..falls(t).0 });
                    next += 1.0 / fps;
                }
                all.push((t, heli.feel(100.0 + t, [0, 255], only)));
                t += 0.005;
            }
            let is = |t: f64| all.iter().find(|r| r.0 >= t).unwrap().1;
            assert_eq!([1.9, 2.1, 5.2].map(is), [[None; 2], [Some(thump(8)); 2], [None; 2]], "{fps}");
            // During the descent R2 is free and L2 stiff, with the pulses of the rotor that runs out: about 12 per
            // second at first, then slower.
            let fell: Vec<_> = all.iter().filter(|r| r.0 > 2.3 && r.0 < 4.9).collect();
            assert!(fell.iter().all(|r| r.1[1] == Some(Over::Free) && matches!(r.1[0], Some(Over::Stiff(1, 6 | 12)))), "{fps}");
            let ran: Vec<f64> = fell.windows(2).filter(|w| w[0].1[0] == Some(Over::Stiff(1, 6)) && w[1].1[0] == Some(Over::Stiff(1, 12))).map(|w| w[1].0).collect();
            let gaps: Vec<f64> = ran.windows(2).map(|w| w[1] - w[0]).collect();
            assert!((13..=18).contains(&ran.len()) && gaps[0] < 0.11 && *gaps.last().unwrap() > 0.25 && gaps.windows(2).all(|w| w[1] > w[0] - 0.006), "{fps}: {gaps:.2?}");
            // Without the tail rotor it turns once in 2 s: the resistance is on each trigger once per turn.
            let mut heli = new();
            let (mut next, mut t, mut sides) = (0.0, 0.0, [vec![], vec![]]);
            while t < 9.0 {
                if t >= next {
                    let nose = (std::f64::consts::PI * t) as f32;
                    heli.see(Look { at: 100.0 + t, broken: [false, true], ahead: [nose.sin(), nose.cos(), 0.0], right: [nose.cos(), -nose.sin(), 0.0], ..flying });
                    next += 1.0 / fps;
                }
                let has = heli.feel(100.0 + t, [0, 255], only);
                for (side, over) in sides.iter_mut().zip(has) {
                    side.push(if let Some(Over::Heavier(h)) = over { h } else { 0 });
                }
                t += 0.005;
            }
            let after = |side: &Vec<u8>| side[200..].to_vec();
            let [l2, r2] = [after(&sides[0]), after(&sides[1])];
            let waves = |side: &[u8]| side.windows(2).filter(|w| w[0] < 3 && w[1] >= 3).count();
            assert!((3..=5).contains(&waves(&l2)) && (3..=5).contains(&waves(&r2)) && l2.iter().max() == r2.iter().max() && *l2.iter().max().unwrap() >= 6, "{fps}: {} {}", waves(&l2), waves(&r2));
            assert!(l2.iter().zip(&r2).all(|(a, b)| *a == 0 || *b == 0), "{fps}: never in both");
        }
        // Damage that is present from the start has no effect.
        let dead = flight(&mut new(), 40.0, 4.0, only, |_| (Look { runs: Some(false), ..flying }, [0, 255]));
        assert!(dead.iter().all(|r| r.1 == [1.0; 2] && r.2 == [false; 2]));
    }
}
