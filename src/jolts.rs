//! Trigger effects derived from the title's own haptic sounds as they begin: a jolt on both triggers for a crash or an
//! explosion, and pulses for the handling of a gun (the steps of a reload, the strokes of a pump or a bolt) on the
//! trigger of the hand that performs it. In the grips, all of this comes from the title's haptics or from the effects
//! that replace them (src/haptics.rs).
//!
//! A sound is detected when the title mixes it. From there it takes about 30 ms to the grips, but only 5 ms to a
//! trigger. The effect on the trigger is delayed accordingly, so that both are perceived as one event; by then the
//! level of the sound is known as well. The severity of a crash also depends on the change of the vehicle's speed, as
//! in haptics/crash.rs; without the haptics it is derived from that change alone.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::haptics::Kind;
use crate::haptics::heard::{Begun, Reader};
use crate::haptics::strokes;
use crate::trigger::{Knock, as_strong, group};

/// Delay of the trigger effect after a sound has first reached its peak; and the time after which a sound without such
/// a peak is discarded.
const WAITS: Duration = Duration::from_millis(22);
const LATEST: Duration = Duration::from_millis(150);
/// Minimum severity of a crash for an effect on the triggers (0 to 1). Light contact and scraping are left to the
/// grips.
const CRASHES: f32 = 0.35;
/// A crash has its full level in the mix from the beginning. A sound that begins below this level is the hum of sliding
/// tyres.
const HUMS: f32 = 0.02;
/// Levels of an explosion in the title's mix: the lowest one with an effect on the triggers, and the one with the
/// strongest effect.
const BLASTS: [f32; 2] = [0.2, 0.8];
/// Minimum level for the sounds of handling a gun. The title plays each of them on one side only, or on both sides.
const BEATS: f32 = 0.04;
/// Pulse on L2 for a stroke of a pump or a bolt, and its duration (ms).
const STROKE: (Knock, u64) = (Knock { hard: 4, hz: 14 }, 60);

/// Severity of a crash, 0 to 1: from the level of the title's sound, from the sudden change of the vehicle's speed
/// (m/s), and from both. The same formulas as in haptics/crash.rs, so that the triggers match the grips.
fn by_ear(loud: f32) -> f32 {
    ((loud - 0.035) / 0.915).clamp(0.0, 1.0).powf(0.75)
}

fn by_speed(change: f32) -> f32 {
    ((change - 0.6) / 13.4).clamp(0.0, 1.0).powf(0.7)
}

fn by_both(ear: f32, speed: Option<f32>) -> f32 {
    speed.map_or(0.78 * ear, |speed| (0.25 * ear + 0.75 * speed).max(0.85 * speed))
}

/// The enabled effects, each 0 off, 1 light, 2 normal, 3 strong: `jolt` for a crash or an explosion, `hands` for the
/// handling of a gun. `works`: the strokes of a pump or a bolt are needed for the effect sequence of a gun (magic.rs).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Set {
    jolt: u8,
    hands: u8,
    works: bool,
}

fn set() -> Set {
    let o = crate::settings::options();
    Set { jolt: o.jolt, hands: if o.guns { o.reload } else { 0 }, works: crate::magic::hears() }
}

/// Number of strokes of a pump or a bolt detected after their shots: with the feel "clear" by haptics/strokes.rs, otherwise
/// here. None: not available, because the haptics are not playing.
static STROKES: AtomicU32 = AtomicU32::new(0);
pub(crate) fn strokes() -> Option<u32> {
    crate::haptics::plays().then(|| if crate::haptics::is_new() { strokes::given() } else { STROKES.load(Relaxed) })
}

/// Time from the detection of a stroke until the grips move with it, less the time that a trigger needs for a command (ms).
pub(crate) fn behind() -> u16 {
    if crate::haptics::is_new() {
        return strokes::behind();
    }
    // The grips have the title's own click, which has been in the buffer for the audio device for a few milliseconds.
    const LATER: Duration = Duration::from_millis(6);
    let grips = LATER + Duration::from_micros(crate::haptics::recoil::palm());
    grips.saturating_sub(WAITS + Duration::from_micros(crate::haptics::recoil::finger())).as_millis().min(80) as u16
}

/// Whether the handling of a gun has an effect on the triggers.
pub(crate) fn hands() -> bool {
    set().hands > 0 && crate::haptics::plays()
}

/// What the player is doing.
#[derive(Clone, Copy, Default, Debug)]
struct At {
    drives: bool,
    /// The vehicle is in the air or has just landed. A landing has a jolt of its own (ride.rs).
    lands: bool,
    loads: bool,
    /// Time since the last round (ms), and its weapon group.
    round: Option<(u64, u32)>,
    /// The feel is "clear": haptics/strokes.rs detects the strokes of a pump and of a bolt.
    anew: bool,
}

/// The pulse on one trigger, and when it ends.
type On = Option<(Knock, Instant)>;

/// A sound of the title that has begun, and whose effect is being delayed.
struct Waits {
    of: Begun,
    since: Instant,
    /// Its level at the last increase by more than 10%, and the time of that increase.
    loud: f32,
    grew: Instant,
}

impl Waits {
    /// Whether the effect is due: [`WAITS`] after the sound has first reached its peak. With the feel "clear" (`anew`)
    /// the time of the peak is reported (heard.rs); otherwise it is the time of the last increase, provided that the
    /// sound is loud enough.
    fn due(&mut self, now: Instant, anew: bool) -> bool {
        if anew {
            let later = |struck: u64| struck.saturating_sub(self.of.at) as f32 / 48_000.0;
            return self.of.struck().is_some_and(|struck| self.of.ago() - later(struck) >= WAITS.as_secs_f32());
        }
        let loud = self.of.loud().into_iter().fold(0.0, f32::max);
        if loud > 1.1 * self.loud {
            (self.loud, self.grew) = (loud, now);
        }
        let least = match self.of.kind {
            Kind::Explosions => BLASTS[0],
            Kind::Handling => BEATS,
            _ => HUMS,
        };
        loud >= least && now.saturating_duration_since(self.grew) >= WAITS
    }
}

struct Jolts {
    /// Reads the sounds of the title that have just begun.
    reader: Option<Reader>,
    waits: Vec<Waits>,
    on: [On; 2],
    /// Time of the last handling pulse on each trigger, and the number of these pulses in the current reload.
    beat: [Option<Instant>; 2],
    beats: u32,
    /// Number of strokes that haptics/strokes.rs has detected, as last read, and when the pulse for the last one is due.
    strokes: Option<u32>,
    due: Option<Instant>,
    /// The last jolt: its time, its strength, and the number of recent jolts, which decreases by one every 1.5 s.
    last: Option<(Instant, f32, f32)>,
    /// The last sudden change of the vehicle's speed: its time, and the severity of a crash derived from it. And the
    /// time of the last crash sound.
    saw: Option<(Instant, f32)>,
    heard: Option<Instant>,
}

static JOLTS: Mutex<Jolts> = Mutex::new(Jolts::NEW);

impl Jolts {
    const NEW: Self = Self { reader: None, waits: Vec::new(), on: [None; 2], beat: [None; 2], beats: 0, strokes: None, due: None, last: None, saw: None, heard: None };

    /// A jolt on both triggers for a crash or an explosion, `hard` from 0 to 1. Shortly after another one, or after
    /// several, only a much stronger jolt has an effect, as they would otherwise merge into a rattle.
    fn jolts(&mut self, at: Instant, level: u8, hard: f32) {
        let mut lately = 0.0;
        if let Some((was, how, many)) = self.last {
            let since = at.saturating_duration_since(was).as_secs_f32();
            lately = (many - since / 1.5).max(0.0);
            if (since < 0.35 || lately >= 2.0) && hard < how + 0.3 {
                return;
            }
        }
        self.last = Some((at, hard, lately + 1.0));
        let [least, more] = [[0.0; 2], [3.0, 2.0], [4.0, 4.0], [6.0, 2.0]][usize::from(level.min(3))];
        let knock = Knock { hard: (least + more * hard).round() as u8, hz: 9 };
        self.on = [Some((knock, at + Duration::from_millis(110))); 2];
        static LINES: AtomicU32 = AtomicU32::new(0);
        if LINES.fetch_add(1, Relaxed) < 30 {
            tracing::info!("triggers: both jolt, {} of 8, for a crash or a blast of {:.0}% of the hardest", knock.hard, 100.0 * hard);
        }
    }

    /// A crash of the severity `hard`: has an effect only from [`CRASHES`] on.
    fn crashes(&mut self, at: Instant, level: u8, hard: f32) {
        if hard >= CRASHES {
            self.jolts(at, level, (hard - CRASHES) / (1.0 - CRASHES));
        }
    }

    /// A sudden change of the vehicle's speed; `hard`: the severity of a crash derived from it. It has an effect at
    /// once if the title's sounds are not available (`alone`), or if the sound came first and the crash is much harder
    /// than it sounded.
    fn sees(&mut self, at: Instant, level: u8, hard: f32, alone: bool) {
        let fresh = |then: Instant| at.saturating_duration_since(then) < Duration::from_millis(100);
        if self.saw.is_none_or(|(then, was)| hard >= was || !fresh(then)) {
            self.saw = Some((at, hard));
        }
        if alone || self.heard.is_some_and(fresh) {
            self.crashes(at, level, if alone { hard } else { 0.85 * hard });
        }
    }

    /// Processes one of the title's sounds, with its peak level left and right.
    fn hears(&mut self, at: Instant, kind: Kind, [left, right]: [f32; 2], is: At, set: Set) {
        let loud = left.max(right);
        match kind {
            // On foot, sounds of this kind are the player's own feet, a fall, or an object that is kicked.
            Kind::Crashes if set.jolt > 0 && is.drives => {
                self.heard = Some(at);
                let saw = self.saw.filter(|s| at.saturating_duration_since(s.0) < Duration::from_millis(100)).map(|s| s.1);
                let hard = if is.lands { 0.85 * saw.unwrap_or(0.0) } else { by_both(by_ear(loud), saw) };
                self.crashes(at, set.jolt, hard);
            }
            Kind::Explosions if set.jolt > 0 && loud >= BLASTS[0] => {
                self.jolts(at, set.jolt, ((loud - BLASTS[0]) / (BLASTS[1] - BLASTS[0])).min(1.0));
            }
            Kind::Handling if (set.hands > 0 || set.works) && !is.drives && loud >= BEATS => {
                let pumps = is.round.is_some_and(|(ago, of)| strokes::within(ago) && matches!(of, group::SHOTGUN | group::SNIPER | group::REPEATER));
                // The left hand operates the pump. Both hands take part in a reload; a sound that is clearly louder on
                // the right belongs to the right hand.
                let (slot, knock, ms) = match (is.loads, pumps) {
                    // A part that engages, a slide, a bolt.
                    (true, _) if right > 1.2 * left => (1, Knock { hard: if loud < 0.1 { 3 } else if loud < 0.2 { 4 } else { 5 }, hz: 10 }, 80),
                    (true, _) => (0, Knock { hard: 3, hz: 12 }, 60),
                    (false, true) if !is.anew => (0, STROKE.0, STROKE.1),
                    _ => return,
                };
                let apart = self.beat[slot].is_none_or(|was| at.saturating_duration_since(was) >= Duration::from_millis(90));
                if apart && (!is.loads || self.beats < 10) {
                    self.beat[slot] = Some(at);
                    STROKES.fetch_add(u32::from(!is.loads), Relaxed);
                    if set.hands == 0 {
                        return;
                    }
                    self.beats += u32::from(is.loads);
                    self.on[slot] = Some((Knock { hard: as_strong(knock.hard, set.hands), ..knock }, at + Duration::from_millis(ms)));
                }
            }
            _ => {}
        }
    }

    /// A stroke that haptics/strokes.rs has detected: `many` so far. Its pulse on L2 starts `behind` ms after it.
    fn stroke(&mut self, at: Instant, many: u32, behind: u16, set: Set) {
        if self.strokes.replace(many).is_some_and(|was| was != many) && set.hands > 0 {
            self.due = Some(at + Duration::from_millis(behind.into()));
        }
        if self.due.is_some_and(|due| at >= due) {
            self.due = None;
            let (knock, ms) = STROKE;
            self.on[0] = Some((Knock { hard: as_strong(knock.hard, set.hands), ..knock }, at + Duration::from_millis(ms)));
        }
    }
}

/// Called by the sending thread every few ms. Does nothing if no effect is enabled or if the haptics are not playing.
pub(crate) fn listen() {
    let set = set();
    let on = crate::haptics::plays() && set != Set::default();
    let mut all = JOLTS.lock().unwrap_or_else(|e| e.into_inner());
    let jolts = &mut *all;
    if !on {
        if jolts.reader.is_some() {
            *jolts = Jolts::NEW;
        }
        return;
    }
    let now = Instant::now();
    let drives = crate::title::driving();
    let air = if drives { crate::ride::air() } else { (false, None) };
    let round = crate::shot::last_round().map(|(ago, group)| (ago.as_millis() as u64, group));
    let is = At { drives, lands: air.0 || air.1.is_some(), loads: crate::ammo::loading(), round, anew: crate::haptics::is_new() };
    if !is.loads {
        jolts.beats = 0;
    }
    let reader = jolts.reader.get_or_insert_with(Reader::new);
    let new = reader.by_ref().filter(|b| match b.kind {
        Kind::Crashes => set.jolt > 0 && b.loud.iter().any(|&l| l >= HUMS),
        Kind::Explosions => set.jolt > 0,
        kind => kind == Kind::Handling && (set.hands > 0 || set.works),
    });
    jolts.waits.extend(new.map(|of| Waits { of, since: now, loud: 0.0, grew: now }));
    // There are never more than a few entries.
    let (anew, mut i) = (crate::haptics::wheels::wanted(), 0);
    while i < jolts.waits.len() {
        let due = jolts.waits[i].due(now, anew);
        if !due && now.saturating_duration_since(jolts.waits[i].since) < LATEST {
            i += 1;
            continue;
        }
        let sound = jolts.waits.remove(i).of;
        if due {
            jolts.hears(now, sound.kind, sound.loud(), is, set);
        }
    }
    if is.anew {
        jolts.stroke(now, strokes::given(), strokes::behind(), set);
    }
}

/// Detects a sudden change of the vehicle's velocity (east, north). Braking, turning and spinning change it by 2 m/s at
/// most within [`Blows::OVER`], a crash by much more, in any direction. The vertical component is not used, because it
/// is that of a landing.
struct Blows(Vec<(u64, [f32; 2])>);

impl Blows {
    /// Period over which the change is determined (ms).
    const OVER: u64 = 90;

    /// Processes one frame. Returns the severity of the crash that would cause the change.
    fn step(&mut self, ms: u64, [east, north]: [f32; 2]) -> f32 {
        self.0.retain(|p| ms.saturating_sub(p.0) <= Self::OVER);
        let change = self.0.iter().map(|(_, was)| (east - was[0]).hypot(north - was[1])).fold(0.0, f32::max);
        self.0.push((ms, [east, north]));
        by_speed(change)
    }
}

/// Called by the script in each frame in a vehicle. `speed`: velocity east and north (m/s; not finite: not known);
/// `fresh`: another vehicle than before.
pub(crate) fn drives(ms: u64, speed: [f32; 2], fresh: bool) {
    static BLOWS: Mutex<Blows> = Mutex::new(Blows(Vec::new()));
    let level = crate::settings::options().jolt;
    let mut blows = BLOWS.lock().unwrap_or_else(|e| e.into_inner());
    if fresh || level == 0 || !speed.iter().all(|v| v.is_finite()) {
        blows.0.clear();
        return;
    }
    let (hard, alone) = (blows.step(ms, speed), !crate::haptics::plays());
    if hard > 0.0 {
        JOLTS.lock().unwrap_or_else(|e| e.into_inner()).sees(Instant::now(), level, hard, alone);
    }
}

/// The current pulses on L2 and R2.
pub(crate) fn now() -> [Option<Knock>; 2] {
    let (now, jolts) = (Instant::now(), JOLTS.lock().unwrap_or_else(|e| e.into_inner()));
    jolts.on.map(|on| on.filter(|(_, until)| now < *until).map(|(knock, _)| knock))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Set = Set { jolt: 2, hands: 2, works: false };

    /// Processes sounds of the title at the times at which their effects are due (ms), with what the player is doing at
    /// that time. Returns the pulses on each trigger: time and strength.
    fn felt(sounds: &[(u64, Kind, [f32; 2])], set: Set, is: impl Fn(u64) -> At) -> [Vec<(u64, u8)>; 2] {
        let (mut jolts, start) = (Jolts::NEW, Instant::now());
        let mut all = [Vec::new(), Vec::new()];
        for &(ms, kind, loud) in sounds {
            let was = jolts.on;
            jolts.hears(start + Duration::from_millis(ms), kind, loud, is(ms), set);
            for i in 0..2 {
                if jolts.on[i] != was[i] {
                    all[i].push((ms, jolts.on[i].unwrap().0.hard));
                }
            }
        }
        all
    }

    /// Reloads as measured: for each voice, the time since the title reports the reload (ms) and its level left and
    /// right. Each of the loud ones has one pulse, on its side; that of the bolt is the strongest.
    #[test]
    fn a_reload_is_felt_in_the_hand_that_does_it() {
        let loads = |_| At { loads: true, ..At::default() };
        let of = |all: &[(u64, f32, f32)]| all.iter().map(|&(ms, l, r)| (ms, Kind::Handling, [l, r])).collect::<Vec<_>>();
        let pd90 = of(&[(588, 0.076, 0.076), (850, 0.025, 0.025), (1439, 0.026, 0.026), (1744, 0.0, 0.139), (2159, 0.076, 0.076), (2269, 0.029, 0.029), (2476, 0.0, 0.390)]);
        assert_eq!(felt(&pd90, ALL, loads), [vec![(588, 3), (2159, 3)], vec![(1744, 4), (2476, 5)]]);
        let pistol = of(&[(652, 0.076, 0.074), (742, 0.025, 0.025), (823, 0.123, 0.124), (920, 0.026, 0.026), (946, 0.038, 0.038), (1112, 0.0, 0.158)]);
        assert_eq!(felt(&pistol, ALL, loads), [vec![(652, 3), (823, 3)], vec![(1112, 4)]]);
        let revolver = of(&[(433, 0.0, 0.104), (643, 0.0, 0.178), (783, 0.045, 0.045), (1681, 0.044, 0.0), (2116, 0.044, 0.0), (2625, 0.0, 0.104)]);
        assert_eq!(felt(&revolver, ALL, loads), [vec![(783, 3), (1681, 3), (2116, 3)], vec![(433, 4), (643, 4), (2625, 4)]]);
        assert_eq!([1, 3].map(|hands| felt(&pd90, Set { hands, ..ALL }, loads)), [[vec![(588, 2), (2159, 2)], vec![(1744, 2), (2476, 3)]], [vec![(588, 6), (2159, 6)], vec![(1744, 8), (2476, 8)]]]);
        // No effect with the option off, in a vehicle, or if the sounds do not belong to a reload.
        let none: [Vec<(u64, u8)>; 2] = [vec![], vec![]];
        assert_eq!(felt(&pd90, Set { hands: 0, ..ALL }, loads), none);
        assert_eq!(felt(&pd90, ALL, |_| At { loads: true, drives: true, ..At::default() }), none);
        assert_eq!(felt(&pd90, ALL, |_| At::default()), none);
        // Ten pulses at most per reload: a belt of a hundred rounds must not become a continuous rattle.
        let belt: Vec<_> = (0..40).map(|i| (100 * i, Kind::Handling, [0.2; 2])).collect();
        assert_eq!(felt(&belt, ALL, loads)[0].len(), 10);
    }

    /// With the feel "clear": one pulse on L2 for each stroke that is reported, after the given time, and none for the strokes
    /// before the first call.
    #[test]
    fn a_reported_stroke_is_felt_in_time_with_the_grips() {
        let (mut jolts, start) = (Jolts::NEW, Instant::now());
        let mut all = vec![];
        for ms in 0..600u64 {
            let many = 7 + u32::from(ms >= 100) + u32::from(ms >= 300);
            jolts.stroke(start + Duration::from_millis(ms), many, 30, ALL);
            let is = jolts.on[0].filter(|(_, until)| start + Duration::from_millis(ms) < *until);
            if is.is_some() && jolts.on[0].is_some_and(|(_, until)| until == start + Duration::from_millis(ms + STROKE.1)) {
                all.push(ms);
            }
        }
        assert_eq!((all, jolts.on[1].is_none()), (vec![130, 330], true));
        jolts.on = [None; 2];
        jolts.stroke(start + Duration::from_millis(700), 20, 0, Set { hands: 0, ..ALL });
        assert!(jolts.on[0].is_none());
    }

    /// The two strokes of a pump after its shot, on L2. Sounds at the time of the shot or much later do not count, and
    /// neither does the slide of a pistol.
    #[test]
    fn a_pump_is_felt_in_the_left_hand() {
        let strokes = [(90, [0.2; 2]), (487, [0.127, 0.1]), (646, [0.09, 0.14]), (2600, [0.1; 2])].map(|(ms, loud)| (ms, Kind::Handling, loud));
        let after = |of| move |ms: u64| At { round: Some((ms.into(), of)), ..At::default() };
        for of in [group::SHOTGUN, group::SNIPER, group::REPEATER] {
            assert_eq!(felt(&strokes, ALL, after(of)), [vec![(487, 4), (646, 4)], vec![]]);
        }
        assert_eq!(felt(&strokes, ALL, after(group::PISTOL)), [vec![], vec![]]);
    }

    /// Crashes by their sound, and explosions: one jolt each, without a rattle.
    #[test]
    fn a_crash_and_a_blast_are_as_hard_as_the_title_has_them() {
        let drives = |_| At { drives: true, ..At::default() };
        let crash = |loud: f32| felt(&[(0, Kind::Crashes, [loud, 0.7 * loud])], ALL, drives)[1].first().map(|f| f.1);
        assert_eq!([0.1, 0.33, 0.4, 0.7, 0.98, 3.0].map(crash), [None, None, Some(4), Some(6), Some(7), Some(7)]);
        let blast = |jolt| felt(&[(0, Kind::Explosions, [0.8; 2])], Set { jolt, ..ALL }, |_| At::default()).map(|f| f.first().map(|f| f.1));
        assert_eq!([0, 1, 2, 3].map(blast), [[None; 2], [Some(5); 2], [Some(8); 2], [Some(8); 2]]);
        assert_eq!(felt(&[(0, Kind::Explosions, [0.19; 2])], ALL, |_| At::default()), [vec![], vec![]], "far away");
        assert_eq!(felt(&[(0, Kind::Crashes, [1.0; 2])], ALL, |_| At::default()), [vec![], vec![]], "on foot: the player's own steps and falls");
        assert_eq!(felt(&[(0, Kind::Crashes, [0.6; 2])], ALL, |_| At { drives: true, lands: true, ..At::default() }), [vec![], vec![]], "a landing has its own effect");
        assert_eq!(felt(&[(0, Kind::Road, [1.0; 2]), (50, Kind::Shots, [1.0; 2])], ALL, drives), [vec![], vec![]]);
        // Along a wall for four seconds, 28 impacts: a few of them have an effect, and a single hard impact afterwards
        // does as well.
        let mut scrape: Vec<_> = (0..28).map(|i| (150 * i, Kind::Crashes, [0.45 + 0.02 * (i % 3) as f32; 2])).collect();
        let along = felt(&scrape, ALL, drives)[0].len();
        assert!((2..=7).contains(&along), "{along}");
        scrape.push((4200, Kind::Crashes, [1.0; 2]));
        assert_eq!(felt(&scrape, ALL, drives)[0].last(), Some(&(4200, 7)));
    }

    /// The change of the vehicle's speed shows the severity more reliably than the sound. It may be reported before or
    /// after the sound.
    #[test]
    fn a_crash_is_as_hard_as_the_loss_of_speed() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let is = At { drives: true, ..At::default() };
        let run = |loud: f32, sees: Option<(u64, f32)>| {
            let mut jolts = Jolts::NEW;
            let mut all = Vec::new();
            for ms in (0..400).step_by(5) {
                if let Some((_, hard)) = sees.filter(|s| s.0 == ms) {
                    jolts.sees(at(ms), 2, hard, false);
                }
                if ms == 200 {
                    jolts.hears(at(ms), Kind::Crashes, [loud; 2], is, ALL);
                }
                let now = jolts.on[0].filter(|on| at(ms) < on.1).map(|on| on.0.hard);
                if all.last().map(|l: &(u64, Option<u8>)| l.1) != Some(now) {
                    all.push((ms, now));
                }
            }
            all
        };
        assert_eq!(run(0.95, None), [(0, None), (200, Some(7)), (310, None)], "by its sound alone");
        assert_eq!(run(0.95, Some((170, 1.0))), [(0, None), (200, Some(8)), (310, None)], "seen before");
        assert_eq!(run(0.95, Some((170, 0.2))), [(0, None), (200, Some(4)), (310, None)], "loud, but with little loss of speed");
        assert_eq!(run(0.10, Some((170, 0.9))), [(0, None), (200, Some(7)), (310, None)], "quiet, but it stopped the vehicle");
        assert_eq!(run(0.45, Some((230, 1.0))), [(0, None), (200, Some(4)), (230, Some(7)), (340, None)], "seen after it: the rest comes then");
        assert_eq!(run(0.95, Some((230, 0.9))), [(0, None), (200, Some(7)), (310, None)], "no harder than it sounded: once");
        assert_eq!(run(0.10, Some((230, 1.0))), [(0, None), (230, Some(7)), (340, None)], "a faint sound, and then it stopped the vehicle");
        assert_eq!(run(0.10, Some((230, 0.3))), [(0, None)], "a touch");
        assert_eq!(run(0.0, Some((170, 1.0))).len(), 3, "by the speed alone where the sound says nothing of it");
        assert_eq!(run(0.10, Some((90, 1.0))), [(0, None)], "that was another one");
    }

    /// Without the title's sounds, a crash is a change of velocity that braking, turning and spinning cannot cause, at
    /// any frame rate.
    #[test]
    fn a_crash_is_known_by_how_fast_the_speed_changes() {
        for fps in [25u64, 45, 60, 144] {
            let run = |speed: &dyn Fn(f32) -> [f32; 2]| {
                let (mut blows, mut jolts, start) = (Blows(Vec::new()), Jolts::NEW, Instant::now());
                let mut all = Vec::new();
                for ms in (0..5000).step_by(1000 / fps as usize) {
                    let was = jolts.on[0];
                    jolts.sees(start + Duration::from_millis(ms), 2, blows.step(ms, speed(ms as f32 / 1000.0)), true);
                    if jolts.on[0] != was {
                        all.push((ms, jolts.on[0].unwrap().0.hard));
                    }
                }
                all
            };
            // The hardest braking, 24.7 m/s² (measured); a turn at 1.4 g; a spin, in which the direction of travel
            // stays the same.
            assert_eq!(run(&|t| [(50.0 - 24.7 * (t - 1.0).max(0.0)).max(0.0), 0.0]), [], "{fps}");
            assert_eq!(run(&|t| [25.0 * (0.55 * t).cos(), 25.0 * (0.55 * t).sin()]), [], "{fps}");
            assert_eq!(run(&|t| [(20.0 - 8.0 * t).max(0.0), 0.0]), [], "{fps}");
            // Into a wall at 20 m/s; hit from the side; and pushing another vehicle aside, which takes 6 m/s within two
            // frames.
            let wall = run(&|t| if t < 2.0 { [0.0, 20.0] } else { [0.0, 0.5] });
            assert!(wall.len() == 1 && (2000..2050).contains(&wall[0].0) && wall[0].1 == 8, "{fps}: {wall:?}");
            let side = run(&|t| if t < 2.0 { [15.0, 0.0] } else { [14.0, 9.0] });
            assert!(side.len() == 1 && (6..8).contains(&side[0].1), "{fps}: {side:?}");
            let bump = run(&|t| [0.0, 20.0 - 6.0 * ((t - 2.0) / 0.06).clamp(0.0, 1.0)]);
            assert!(bump.len() == 1 && bump[0].1 <= 5, "{fps}: {bump:?}");
        }
    }
}
