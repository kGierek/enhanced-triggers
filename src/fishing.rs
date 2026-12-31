//! Fishing: R2 pulls the rod back for the cast and sets the hook, L2 stays free. The fish is reeled in with the stick,
//! without an effect on the triggers.
//!
//! The title itself has one notch on R2 while the lure is in the water. It shows a bite only through the motors and the
//! haptic sounds.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::animals::{self, Interaction};
use crate::haptics::fishing::Event;
use crate::haptics::rod::{self, Does};
use crate::tackle;
use crate::trigger::Trigger;
use crate::vh::Api;

/// Weapon hash of the fishing rod.
const ROD: u32 = 0xCCCA_787D;

/// States of the title's interaction, by the hashes of their names: the rod is unfolded or folded in the hands; and it is picked
/// up (two of them) or put into the tackle box.
const UNFOLDS: u32 = 0x990B_A400;
const FOLDS: u32 = 0x7C43_50E5;
const MOVES: [u32; 3] = [0xEEA7_5ECA, 0x680A_46E6, 0xDE45_2E01];

/// The title's own effect while the lure is in the water: the point of the strike.
pub(crate) const STRIKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 4, 0, 0, 0, 0, 0]);
/// Resistance of R2 while the rod is pulled back or held: half of the controller's lightest strength.
const LIGHT: Trigger = Trigger::Halves([0, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
/// Resistance of R2 as the finger lets go: the bent rod pushes the trigger back, by one step more if it has been held.
const BACK: [u8; 10] = [0, 1, 1, 1, 2, 2, 2, 3, 3, 3];
const HELD_FOR: u64 = 600;
/// Durations of the vibrations of R2 (ms): a nibble; a bite, one pulse if the haptics have the tugs as well, else
/// several; and the two pulses of a line that is cut.
const NIBBLES: u64 = 300;
const BITES: [u64; 2] = [75, 350];
const SNIPS: u64 = 450;
/// Time (ms) after which a strike before the second tug counts as successful if the fish is still on the line.
const STAYS: u64 = 500;

/// Short vibrations of R2.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shake {
    /// A fish tests the bait: too early to strike.
    Nibble,
    Bite,
    /// The line is cut.
    Snip,
}

/// Trigger effects of the rod: the constant ones of L2 and R2, and a vibration of R2.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Fishing {
    pub hold: [Trigger; 2],
    pub shake: Option<Shake>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// The player holds the rod; R2 pulls it back.
    Ready,
    Back(u64),
    /// The line goes out.
    Cast(u64),
    Water(Bites),
    /// The strike has been made; time since which a fish is on the hook (ms; 0: no bite was detected). The triggers
    /// have no effect.
    Reel(u64),
    /// The line is cut (circle).
    Cut(u64),
}

/// Time since which the lure is in the water, and times of the first and the second tug (ms; 0: none yet).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Bites {
    since: u64,
    first: u64,
    second: u64,
    /// Start of the last tug after these two, and time at which one was last detected.
    again: u64,
    last: u64,
}

impl Bites {
    /// A fish tugs once when it tests the bait, and again 0.55 to 0.70 s later when it bites. A strike at the first tug
    /// usually loses the fish.
    fn step(mut self, at: u64, tug: bool) -> Self {
        // The splash of the lure itself.
        if !tug || at.wrapping_sub(self.since) < 1000 {
            return self;
        }
        // A tug lasts up to 0.2 s.
        let new = at.wrapping_sub(std::mem::replace(&mut self.last, at)) > 150;
        if !new {
        } else if self.first == 0 || at.wrapping_sub(self.first) > 5000 {
            (self.first, self.second, self.again) = (at, 0, 0);
        } else if self.second != 0 {
            self.again = at;
        } else if at.wrapping_sub(self.first) >= 400 {
            self.second = at;
        }
        self
    }
}

struct Line {
    phase: Phase,
    /// Time at which the stick was last deflected (ms).
    stick: u64,
    /// Whether R2 was released and circle was held in the previous step.
    free: bool,
    circle: bool,
    /// Time at which a tug was last detected (ms).
    tugged: u64,
    /// Time of the strike (ms).
    struck: u64,
    draw: Draw,
}

/// Movement of R2: detects that the finger lets go of it.
#[derive(Clone, Copy)]
struct Draw {
    /// The last positions with their times (s), the newest first.
    way: [(f64, u8); 24],
    /// Time since which the finger lets go, and the lowest position since then.
    goes: Option<(f64, u8)>,
}

/// The finger lets go if R2 comes back by this much (of 255) within this time (s). A finger that holds R2 trembles by 2
/// to 3, and a return without a cast is slower: it stays light, so that the trigger does not push unexpectedly.
const LETS_GO: (u8, f64) = (8, 0.016);
/// It pulls again if R2 goes in by this much, and holds R2 if that has moved by less than this within this time (s).
const AGAIN: u8 = 14;
const HOLDS: (u8, f64) = (5, 0.060);
/// Up to this position R2 is at rest.
const RESTS: u8 = 4;

impl Draw {
    const NEW: Self = Self { way: [(0.0, 0); 24], goes: None };

    fn step(&mut self, at: f64, r2: u8) -> bool {
        // The positions of the last 60 ms at least, even if this is called every millisecond.
        if at - self.way[0].0 >= 0.003 {
            self.way.copy_within(..23, 1);
            self.way[0] = (at, r2);
        }
        let within = |s: f64| self.way.iter().filter(move |w| at - w.0 <= s).map(|w| w.1);
        self.goes = match self.goes {
            _ if r2 <= RESTS => None,
            Some((since, low)) => {
                let low = low.min(r2);
                let [least, most] = within(HOLDS.1).fold([r2; 2], |[a, b], x| [a.min(x), b.max(x)]);
                let holds = at - since >= HOLDS.1 && most - least < HOLDS.0;
                (!holds && r2 - low < AGAIN).then_some((since, low))
            }
            None if within(LETS_GO.1).any(|x| x.saturating_sub(r2) >= LETS_GO.0) => Some((at, r2)),
            None => None,
        };
        self.goes.is_some()
    }
}

/// Input of the state machine ([`Line`]): the title's effect on R2, the positions of L2 and R2, whether the stick is
/// turned, circle is held, and a tug is detected.
#[derive(Clone, Copy, Default)]
struct Sees {
    title: Option<Trigger>,
    pulls: [u8; 2],
    turns: bool,
    circle: bool,
    tug: bool,
    /// Whether a fish is on the line, if that is known (tackle.rs).
    fish: Option<bool>,
    /// The finger lets go of R2 ([`Draw`]).
    lets_go: bool,
    /// The haptics render the tugs of the fish as well.
    grips: bool,
}

impl Line {
    const NEW: Self = Self { phase: Phase::Ready, stick: 0, free: false, circle: false, tugged: 0, struck: 0, draw: Draw::NEW };

    /// Advances the state and returns the trigger effects.
    fn step(&mut self, at: u64, Sees { title, pulls, turns, circle, tug, fish, lets_go, grips }: Sees) -> Fishing {
        if turns {
            self.stick = at;
        }
        let cut = circle && !self.circle;
        self.circle = circle;
        // Updated in each step, so that every press of R2 is detected.
        let pressed = std::mem::replace(&mut self.free, pulls[1] < 40) && pulls[1] >= 40;
        let rests = at.wrapping_sub(self.stick);
        let was = self.phase;
        self.phase = match self.phase {
            // The title removes its effect on R2 with a delay of 0.3 to 1.1 s.
            Phase::Cut(from) if at.wrapping_sub(from) < if title == Some(STRIKE) { 2000 } else { 500 } => Phase::Cut(from),
            Phase::Cut(_) => Phase::Ready,
            Phase::Water(_) | Phase::Reel(_) if cut => Phase::Cut(at),
            // Reeling goes on as long as the fish is on the line, even if the player rests.
            Phase::Reel(0) if fish == Some(true) && at.wrapping_sub(self.struck) >= STAYS => Phase::Reel(at),
            Phase::Reel(from) if fish == Some(true) => Phase::Reel(from),
            // A tug without a fish is a movement of the lure or of the reel.
            Phase::Water(bites) if title == Some(STRIKE) => Phase::Water(bites.step(at, tug && fish != Some(false))),
            _ if title == Some(STRIKE) => Phase::Water(Bites { since: at, first: 0, second: 0, again: 0, last: 0 }),
            Phase::Water(bites) if pulls[1] >= 60 => Phase::Reel(if bites.second != 0 { at } else { 0 }),
            Phase::Water(_) => Phase::Ready,
            // No fish on the line after all: no reeling, or the player casts again.
            Phase::Reel(_) if rests > 1000 && pulls[0] >= 180 && pressed => Phase::Back(at),
            Phase::Reel(_) if rests > 4000 && pulls[1] < 40 => Phase::Ready,
            Phase::Ready if pulls[0] >= 180 && pulls[1] >= 40 => Phase::Back(at),
            Phase::Back(_) if pulls[0] < 60 => Phase::Ready,
            Phase::Back(from) if pulls[1] < 40 => if at.wrapping_sub(from) >= 250 { Phase::Cast(at) } else { Phase::Ready },
            Phase::Cast(from) if at.wrapping_sub(from) > 6000 => Phase::Ready,
            same => same,
        };
        // The time without reeling counts from the strike on: the stick may not have been moved for long before it.
        if matches!((was, self.phase), (Phase::Water(_), Phase::Reel(_))) {
            (self.stick, self.struck) = (at, at);
        }
        let within = |from: u64, ms: u64| from != 0 && at.wrapping_sub(from) < ms;
        let rod = |more: u8| if lets_go { Trigger::MultiFeedback(BACK.map(|z| if z > 0 { z + more } else { 0 })) } else { LIGHT };
        let r2 = match self.phase {
            Phase::Ready => rod(0),
            Phase::Back(from) => rod(u8::from(at.wrapping_sub(from) >= HELD_FOR)),
            Phase::Water(_) => STRIKE,
            Phase::Cast(_) | Phase::Cut(_) | Phase::Reel(_) => Trigger::Off,
        };
        let bites = BITES[usize::from(!grips)];
        let shake = match self.phase {
            Phase::Water(b) if within(b.second, bites) || within(b.again, bites) => Some(Shake::Bite),
            Phase::Water(b) if !grips && b.second == 0 && within(b.first, NIBBLES) => Some(Shake::Nibble),
            Phase::Cut(from) if within(from, SNIPS) => Some(Shake::Snip),
            _ => None,
        };
        // L2 is held for the whole time and therefore has no resistance.
        Fishing { hold: [Trigger::Off, r2], shake }
    }

    /// Whether a new tug begins with this step: the title's sound of one lasts up to 0.2 s.
    fn tugs(&mut self, at: u64, tug: bool) -> bool {
        tug && at.wrapping_sub(std::mem::replace(&mut self.tugged, at)) > 150
    }
}

/// The haptic event of a step from one phase to the next.
fn event(was: Phase, is: Phase) -> Option<Event> {
    match (was, is) {
        (Phase::Cast(_), Phase::Cast(_)) | (Phase::Cut(_), Phase::Cut(_)) => None,
        (_, Phase::Cast(_)) => Some(Event::Cast),
        (_, Phase::Cut(_)) => Some(Event::Cut),
        (Phase::Water(was), Phase::Water(is)) if is.second != 0 && is.second != was.second => Some(Event::Bite),
        (Phase::Water(was), Phase::Water(is)) if is.first != was.first => Some(Event::Nibble),
        (Phase::Water(was), Phase::Water(is)) if is.again != was.again => Some(Event::Tug),
        (Phase::Water(_) | Phase::Reel(0), Phase::Reel(from)) if from != 0 => Some(Event::Hooked),
        _ => None,
    }
}

/// Time of the last tug (ms): the title's motors above their constant level, or a loud haptic sound.
static TUG: AtomicU64 = AtomicU64::new(0);
/// Time at which the player last held the rod, and at which it was last ready for use (ms; 0: never).
static HELD: AtomicU64 = AtomicU64::new(0);
static FISHES: AtomicU64 = AtomicU64::new(0);
/// Position of the right stick (x, y); 128: center.
static STICK: [AtomicU32; 2] = [const { AtomicU32::new(128) }; 2];

/// Position of the right stick, from each report of the controller.
pub(crate) fn stick(x: u8, y: u8) {
    STICK[0].store(x.into(), Relaxed);
    STICK[1].store(y.into(), Relaxed);
}

/// Position of the right stick (x, y); 128: centre.
pub(crate) fn right_stick() -> [u8; 2] {
    [0, 1].map(|i| STICK[i].load(Relaxed) as u8)
}

/// The title's strength for the second motor, in steps of 1/256: one step is the constant low level, two to five are a
/// tug or a turn of the reel. This is only used where the title's haptic sounds are not available, as they differ
/// clearly.
pub(crate) fn motor(strength: f32) {
    if strength > 0.006 && FISHES.load(Relaxed) != 0 && !SOUNDS.load(Relaxed) {
        tugged();
    }
}

/// A tug of the fish has been detected; also from tackle.rs, when the script reports a fish on the line.
pub(crate) fn tugged() {
    TUG.store(unsafe { GetTickCount64() }, Relaxed);
}

/// Peak of the current frame of the title's mix for the controller's actuators. It is available with the title's
/// vibration setting at 0 as well; the motors are not driven then. Offsets for build 1.0.2.1, as used by one of the
/// layers; see also haptics.rs and haptics/kinds.rs.
fn haptic_sound(base: usize) -> Option<f32> {
    fn read<T: Copy + Default>(at: usize) -> Option<T> {
        let (mut to, mut got) = (T::default(), 0);
        // SAFETY: the buffer is plain data of that size, and the call fails for an address that is not mapped instead
        // of causing a fault. Checking each address beforehand would take 0.1 s.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, (&raw mut to).cast(), size_of::<T>(), &mut got) };
        (ok != 0 && got == size_of::<T>()).then_some(to)
    }
    const MANAGER: usize = 0xA92_4088;
    const PAD_HAPTICS: usize = 0xAA3_6944;
    let manager: usize = read(base + MANAGER)?;
    let group = u32::from(read::<u16>(base + PAD_HAPTICS)?);
    if group >= read::<u32>(manager + 0x14)? {
        return None;
    }
    let group = read::<usize>(manager + 0x18)? + group as usize * 0x820;
    let channel: usize = read(group + 0x670)?;
    // The 256 samples of the frame, in eight parts.
    (0..8).try_fold(0.0f32, |loud, i| {
        let part: [f32; 32] = read(channel + i * 128)?;
        Some(part.iter().filter(|s| s.is_finite()).fold(loud, |l, s| l.max(s.abs())))
    })
}

/// Peak from which on a sound counts as a tug. Measured: 1.3 to 2.2 for a tug, at most 0.25 for the lure and the reel.
const LOUD: f32 = 0.8;

/// Called on the sending thread every few milliseconds; active only while the lure is in the water.
pub(crate) fn listen() {
    let Some(loud) = IN_WATER.load(Relaxed).then(|| haptic_sound(crate::title::base())).flatten() else { return };
    if loud > LOUD {
        tugged();
    }
    if loud > 0.0 {
        SOUNDS.store(true, Relaxed);
    }
}
static IN_WATER: AtomicBool = AtomicBool::new(false);
/// The title's haptic sounds are available: at least one has been detected.
static SOUNDS: AtomicBool = AtomicBool::new(false);
/// The line is in the water or is being reeled in.
static LINE_OUT: AtomicBool = AtomicBool::new(false);

/// From the title's mixer, on its thread: a haptic sound of the title that the option "Fishing" mutes
/// (haptics/fishing.rs) has this level in the current frame. It is no longer in the mix that [`listen`] reads.
pub(crate) fn hears(loud: f32) {
    SOUNDS.store(true, Relaxed);
    if loud > LOUD && LINE_OUT.load(Relaxed) {
        tugged();
    }
}

/// What the player does with the rod, which is in the hand if `held`, or with a landed fish.
fn does(held: bool, uses: Option<Interaction>, is_fish: impl Fn(u32) -> bool) -> Does {
    match uses {
        Some(i) if held && i.state == UNFOLDS => Does::Unfolds,
        Some(i) if held && i.state == FOLDS => Does::Folds,
        Some(i) if MOVES.contains(&i.state) => Does::Moves,
        // The last state of the interaction with a fish: it is thrown back or kept.
        Some(i) if animals::WITHDRAW.contains(&i.state) && is_fish(i.target) => Does::Returns,
        _ => Does::Nothing,
    }
}

/// Called by the script in each frame: whether the player holds the rod and is not showing a fish.
pub(crate) fn poll(api: &Api, weapon: u32) {
    const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
    const FISHING: u64 = 443;
    /// Task of drawing the rod and of showing a fish.
    const SHOWS: u64 = 330;
    let (at, base) = (unsafe { GetTickCount64() }, crate::title::base());
    if weapon == ROD {
        HELD.store(at, Relaxed);
    }
    let held = HELD.load(Relaxed);
    let recently = held != 0 && at.wrapping_sub(held) <= 5000;
    // Diagnostic builds also list the sounds as the rod is picked up.
    if base != 0 && rod::listens() && (recently || crate::haptics::measure::ON) {
        let what = does(weapon == ROD, animals::interaction(base), |ped| animals::is_fish(base, ped));
        rod::does(what, weapon == ROD, crate::ground::clock(base).unwrap_or(0));
    } else {
        rod::does(Does::Nothing, false, 0);
    }
    if !recently || ![crate::ammo::PLAYER_PED_ID, TASK_ACTIVE].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
    if [a, b] == [0; 2] {
        return;
    }
    let is = |task| api.ask(TASK_ACTIVE, &[a, b, task])[0] & 0xFF != 0;
    let [fishes, shows] = [FISHING, SHOWS].map(is);
    if fishes && !shows {
        FISHES.store(at, Relaxed);
    }
    if fishes || shows {
        tackle::poll(api, [a, b], shows);
    }
}

pub(crate) fn now(titles: [Option<Trigger>; 2], in_vehicle: bool, pulls: [u8; 2]) -> Option<Fishing> {
    static LINE: Mutex<Line> = Mutex::new(Line::NEW);
    let at = unsafe { GetTickCount64() };
    let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
    let fishes = FISHES.load(Relaxed);
    // Any other effect of the title is that of a weapon or a vehicle and takes precedence.
    let free = titles[0].is_none_or(|t| t == Trigger::Off) && titles[1].is_none_or(|t| t == Trigger::Off || t == STRIKE);
    if in_vehicle || !free || fishes == 0 || at.wrapping_sub(fishes) > 300 {
        if std::mem::replace(&mut line.phase, Phase::Ready) != Phase::Ready {
            tackle::ends();
            crate::haptics::fishing::state(None);
        }
        IN_WATER.store(false, Relaxed);
        LINE_OUT.store(false, Relaxed);
        return None;
    }
    let was = line.phase;
    let stick = STICK.each_ref().map(|s| s.load(Relaxed) as u8);
    let tug = at.wrapping_sub(TUG.load(Relaxed)) < 40;
    let lets_go = line.draw.step(tackle::now(), pulls[1]);
    let fishing = line.step(at, Sees {
        title: titles[1],
        pulls,
        turns: stick.iter().any(|s| s.abs_diff(128) > 60) || tackle::turns(),
        circle: crate::pad::held() & crate::pad::B != 0,
        tug,
        fish: tackle::fish_on(),
        lets_go,
        grips: crate::haptics::plays() && crate::haptics::fishing::is_on(),
    });
    let tugs = line.tugs(at, tug);
    IN_WATER.store(matches!(line.phase, Phase::Water(_)), Relaxed);
    LINE_OUT.store(matches!(line.phase, Phase::Water(_) | Phase::Reel(_)), Relaxed);
    haptics(was, line.phase, at, tugs, stick);
    let tugs = |p| if let Phase::Water(b) = p { Some((b.first, b.second)) } else { None };
    if std::mem::discriminant(&line.phase) != std::mem::discriminant(&was) || tugs(line.phase) != tugs(was) {
        match line.phase {
            Phase::Water(b) if b.second != 0 => tracing::info!("fishing: a bite, {} ms after the first tug", b.second.wrapping_sub(b.first)),
            Phase::Water(b) if b.first != 0 => tracing::info!("fishing: a tug, {} ms in the water", b.first.wrapping_sub(b.since)),
            Phase::Water(_) => tracing::info!("fishing: in the water"),
            Phase::Reel(0) => tracing::info!("fishing: struck, no bite seen"),
            Phase::Reel(_) => tracing::info!("fishing: struck"),
            Phase::Cut(_) => tracing::info!("fishing: the line is cut"),
            Phase::Cast(_) => tracing::info!("fishing: cast"),
            _ => {}
        }
    }
    Some(fishing)
}

/// Reports this step to the haptics: the events, and the speed of the reel. `tugs`: a new tug has begun.
fn haptics(was: Phase, is: Phase, at: u64, tugs: bool, stick: [u8; 2]) {
    if let Some(event) = event(was, is) {
        tackle::sees(event);
    }
    let reels = matches!(is, Phase::Reel(_));
    if matches!(was, Phase::Reel(_)) && !reels {
        tackle::ends();
    }
    // A whirr that begins at another time is not that of the line.
    if crate::haptics::fishing::whirred() && matches!(is, Phase::Cast(_)) {
        tackle::whirs();
    }
    match is {
        Phase::Water(bites) => {
            let long = at.wrapping_sub(bites.since) >= 1000;
            if tugs && !long {
                tackle::tugs(true);
            }
            tackle::floats(long);
        }
        Phase::Reel(_) if tugs => tackle::tugs(false),
        _ => {}
    }
    let state = match is {
        Phase::Water(_) | Phase::Reel(_) => Some(tackle::reels(reels, stick)),
        Phase::Back(_) | Phase::Cast(_) | Phase::Cut(_) => Some([0.0; 2]),
        Phase::Ready => None,
    };
    crate::haptics::fishing::load(reels && tackle::fish_on() != Some(false));
    crate::haptics::fishing::state(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Line {
        fn hold(&mut self, at: u64, sees: Sees) -> [Trigger; 2] {
            self.step(at, sees).hold
        }
        fn shake(&mut self, at: u64, sees: Sees) -> Option<Shake> {
            self.step(at, sees).shake
        }
    }

    fn see(title: Trigger, pulls: [u8; 2]) -> Sees {
        Sees { title: Some(title), pulls, ..Sees::default() }
    }

    /// A cast, a strike after the bite, and the reeling.
    #[test]
    fn a_cast_a_bite_and_a_strike() {
        let off = Trigger::Off;
        let mut l = Line::NEW;
        let lets_go = |r2: u8| Sees { lets_go: true, ..see(off, [255, r2]) };
        assert_eq!(l.hold(10_000, see(off, [255, 0])), [off, LIGHT]);
        assert_eq!(l.hold(10_100, see(off, [255, 200])), [off, LIGHT]);
        assert_eq!(l.hold(10_200, lets_go(180)), [off, Trigger::MultiFeedback(BACK)]);
        assert_eq!(l.hold(11_200, see(off, [255, 255])), [off, LIGHT], "held");
        assert_eq!(l.hold(11_250, lets_go(230)), [off, Trigger::MultiFeedback([0, 2, 2, 2, 3, 3, 3, 4, 4, 4])]);
        assert_eq!(l.hold(11_300, see(off, [255, 0])), [off; 2]);
        let wet = see(STRIKE, [255, 0]);
        let tug = Sees { tug: true, ..wet };
        assert_eq!(l.hold(13_600, wet), [off, STRIKE]);
        assert_eq!(l.step(13_650, tug), Fishing { hold: [off, STRIKE], shake: None }, "the splash of the lure");
        // Measured times of three tugs.
        assert_eq!(l.shake(27_855, tug), Some(Shake::Nibble));
        assert_eq!(l.shake(27_900, tug), Some(Shake::Nibble), "the same tug");
        assert_eq!(l.shake(28_200, wet), None);
        assert_eq!(l.shake(28_406, tug), Some(Shake::Bite));
        assert_eq!(l.shake(28_743, tug), Some(Shake::Bite));
        assert_eq!(l.shake(29_220, wet), None);
        let struck = l.step(29_278, see(off, [255, 255]));
        assert_eq!(struck, Fishing { hold: [off; 2], shake: None });
        assert_eq!(l.shake(29_800, see(off, [255, 255])), None);
        assert_eq!(l.hold(30_000, Sees { turns: true, ..see(off, [0, 0]) }), [off; 2]);
        assert_eq!(l.hold(33_000, see(off, [255, 0])), [off; 2], "the stick is released for 3 s");
        assert_eq!(l.hold(35_000, see(off, [255, 0])), [off, LIGHT], "no fish on the line");
    }

    /// The stick has not been moved since long before the strike: the reeling does not end as R2 is released.
    #[test]
    fn the_strike_starts_the_reeling() {
        let off = Trigger::Off;
        let mut l = Line::NEW;
        l.step(100_000, see(STRIKE, [255, 0]));
        l.step(130_000, see(off, [255, 255]));
        l.step(130_300, see(off, [255, 0]));
        assert_eq!(l.phase, Phase::Reel(0));
        l.step(133_900, see(off, [255, 0]));
        assert_eq!(l.phase, Phase::Reel(0), "3.9 s after it");
        l.step(134_100, see(off, [255, 0]));
        assert_eq!(l.phase, Phase::Ready, "no reeling for 4 s");
    }

    /// A measured course (s, from the release of R2 on) in steps of 5 ms: the lure is in the water at 2.45; turning the
    /// reel looks like a tug at 3.91, 6.92, 10.17 and 11.32; the fish is on the line from 17.59 to 28.48 and tugs at
    /// 17.63, 18.26 and 19.22; strike at 19.58 (the title's effect ends at 19.6), the line is cut at 28.36.
    #[test]
    fn the_haptics_have_each_event_of_a_measured_course_once() {
        let _one = crate::haptics::fishing::alone();
        let off = Trigger::Off;
        let mut line = Line::NEW;
        let (mut all, mut shook) = (vec![], vec![]);
        crate::haptics::fishing::waiting();
        for at in (8_000u64..40_000).step_by(5) {
            let within = |from: u64, long: u64| (from..from + long).contains(&at);
            let pulls = match at { ..8_300 => [255, 0], ..10_000 => [255, 255], _ if within(29_580, 400) => [255, 255], ..29_000 => [255, 0], _ => [0, 0] };
            let tug = [13_910, 16_920, 20_170, 21_320, 27_630, 28_260, 29_220].iter().any(|from| within(*from, 190));
            let was = line.phase;
            let sees = Sees { pulls, turns: at > 32_200, circle: within(38_360, 100), tug, fish: Some(within(27_590, 10_890)), grips: true, ..see(if (12_450..29_600).contains(&at) { STRIKE } else { off }, pulls) };
            let shake = line.step(at, sees).shake;
            if shake.is_some() && shook.last().is_none_or(|(was, last)| Some(*was) != shake || at - last > 5) {
                shook.push((shake.unwrap(), at));
            } else if let (Some(_), Some(last)) = (shake, shook.last_mut()) {
                last.1 = at;
            }
            let tugs = line.tugs(at, tug);
            haptics(was, line.phase, at, tugs, [128; 2]);
            all.extend(crate::haptics::fishing::waiting().into_iter().map(|event| (event, at)));
        }
        // The cast and the splash are reported by tackle.rs, as the lure cannot be observed here.
        all.retain(|(event, _)| !matches!(event, Event::Cast | Event::Splash));
        assert_eq!(all, [(Event::Nibble, 27_630), (Event::Bite, 28_260), (Event::Tug, 29_220), (Event::Hooked, 29_600), (Event::Cut, 38_360)]);
        // In R2 one pulse for the bite and one for each further tug.
        assert_eq!(shook.iter().map(|s| s.0).collect::<Vec<_>>(), [Shake::Bite, Shake::Bite, Shake::Snip]);
        tackle::ends();
        assert_eq!(crate::haptics::fishing::waiting(), []);
    }

    /// The title's motors and faint sounds go with the reel as well: without a fish on the line nothing of that is a
    /// tug.
    #[test]
    fn reeling_is_no_tug() {
        let run = |fish: Option<bool>| {
            let mut line = Line::NEW;
            let mut all = vec![];
            for at in (10_000u64..20_000).step_by(5) {
                // From 12 s on, something that looks like a tug every 0.7 s.
                let tug = at >= 12_000 && at % 700 < 40;
                let was = line.phase;
                let shake = line.step(at, Sees { tug, fish, ..see(STRIKE, [0, 0]) }).shake;
                all.extend(event(was, line.phase).map(|e| (e, shake)));
            }
            all
        };
        assert_eq!(run(Some(false)), []);
        for fish in [Some(true), None] {
            let all = run(fish);
            assert_eq!(all[..3], [(Event::Nibble, Some(Shake::Nibble)), (Event::Bite, Some(Shake::Bite)), (Event::Tug, Some(Shake::Bite))], "{fish:?}");
        }
    }

    /// With the haptics the trigger has a single pulse per tug, and nothing for a nibble.
    #[test]
    fn with_the_haptics_a_bite_is_one_pulse() {
        for (grips, long) in [(true, 75), (false, 350)] {
            let mut line = Line::NEW;
            let mut shook = [0u64; 2];
            for at in (10_000u64..14_000).step_by(5) {
                let tug = [12_000, 12_650].iter().any(|from| (*from..from + 190).contains(&at));
                match line.step(at, Sees { tug, fish: Some(at >= 12_000), grips, ..see(STRIKE, [0, 0]) }).shake {
                    Some(Shake::Nibble) => shook[0] += 5,
                    Some(Shake::Bite) => shook[1] += 5,
                    _ => {}
                }
            }
            assert_eq!(shook, [if grips { 0 } else { 300 }, long], "{grips}");
        }
    }

    /// The reeling lasts as long as the fish is on the line, also while the player rests or presses the triggers; after
    /// that the rod is ready again.
    #[test]
    fn the_fight_lasts_as_long_as_the_fish_is_on_the_line() {
        let off = Trigger::Off;
        let on = |at: u64, pulls| Sees { fish: Some((12_000..40_000).contains(&at)), tug: [12_000, 12_650].iter().any(|t| (*t..t + 190).contains(&at)), ..see(if at < 13_900 { STRIKE } else { off }, pulls) };
        let mut line = Line::NEW;
        let mut all = vec![];
        for at in (10_000u64..46_000).step_by(5) {
            let pulls = match at { 13_900..14_300 => [255, 255], 25_000..25_800 => [255, 200], _ => [0, 0] };
            let was = line.phase;
            line.step(at, on(at, pulls));
            all.extend(event(was, line.phase).map(|e| (e, at)));
            assert!(!(13_900..40_000).contains(&at) || matches!(line.phase, Phase::Reel(13_900)), "{at}: {:?}", line.phase);
        }
        assert_eq!(all, [(Event::Nibble, 12_000), (Event::Bite, 12_650), (Event::Hooked, 13_900)]);
        assert_eq!(line.phase, Phase::Ready);
    }

    /// A strike at the first tug: only what happens next tells whether the fish is on the hook.
    #[test]
    fn a_strike_before_the_second_tug_counts_if_the_fish_stays() {
        for (stays, meant) in [(300, vec![Event::Nibble]), (5_000, vec![Event::Nibble, Event::Hooked])] {
            let mut line = Line::NEW;
            let mut all = vec![];
            for at in (10_000u64..18_000).step_by(5) {
                let was = line.phase;
                let struck = at >= 12_200;
                let sees = Sees { fish: Some((12_000..12_200 + stays).contains(&at)), tug: (12_000..12_190).contains(&at), ..see(if struck { Trigger::Off } else { STRIKE }, if (12_200..12_500).contains(&at) { [255, 255] } else { [0, 0] }) };
                line.step(at, sees);
                all.extend(event(was, line.phase));
            }
            assert_eq!(all, meant, "{stays}");
        }
    }

    /// Positions of R2 over time (ms), every 4 ms with a tremble of 3 at 9 Hz: whether the finger counts as letting go.
    fn goes(way: impl Fn(f32) -> f32, ms: u32) -> Vec<(u32, u8, bool)> {
        let mut draw = Draw::NEW;
        (0..ms / 4).map(|i| {
            let t = 4 * i;
            let r2 = (way(t as f32) + 3.0 * (std::f32::consts::TAU * 0.009 * t as f32).sin()).clamp(0.0, 255.0) as u8;
            (t, r2, draw.step(1.0 + f64::from(t) / 1000.0, r2))
        }).collect()
    }

    #[test]
    fn r2_pushes_only_when_it_is_released() {
        let ramp = |t: f32, from: f32, long: f32| ((t - from) / long).clamp(0.0, 1.0);
        // Pulled in 0.3 s, held at different positions, let go in 60, 120 and 300 ms (the latter only from far in).
        for held in [120.0, 200.0, 255.0, 270.0] {
            for long in [60.0, 120.0, 300.0].into_iter().filter(|long| held / long > 0.6) {
                let all = goes(|t| held * (ramp(t, 0.0, 300.0) - ramp(t, 1500.0, long)), 2200);
                let from = all.iter().find(|a| a.2).unwrap_or_else(|| panic!("{held} {long}: never"));
                assert!((1500..1500 + long as u32 / 3 + 24).contains(&from.0) && f32::from(from.1) > 0.6 * held.min(255.0), "{held} {long}: {from:?}");
                assert!(all.iter().filter(|a| a.0 > from.0 && a.1 > 20).all(|a| a.2), "{held} {long}: up to the end");
                assert!(!all.last().unwrap().2, "{held} {long}: at rest");
            }
            // A return in 1.5 s without a cast is light all the way.
            assert!(goes(|t| held * (ramp(t, 0.0, 300.0) - ramp(t, 1500.0, 1500.0)), 3200).iter().all(|a| !a.2), "{held}: slowly");
        }
        // Let go halfway and held there, then pulled again: light as soon as it stops, and all the way in.
        let all = goes(|t| 255.0 * ramp(t, 0.0, 300.0) - 130.0 * ramp(t, 1000.0, 80.0) + 130.0 * ramp(t, 1600.0, 300.0), 2300);
        let on: Vec<u32> = all.iter().filter(|a| a.2).map(|a| a.0).collect();
        assert!((1000..1030).contains(&on[0]) && *on.last().unwrap() < 1180 && on.windows(2).all(|w| w[1] - w[0] == 4), "{on:?}");
    }

    /// A finger against the trigger's spring and motor (magic.rs): without a resistance the full travel takes about 60
    /// ms. The position is reported every 4 ms, and an effect arrives 12 ms after it. While the rod is pulled back and
    /// held, the motor has half a step at most; when the finger lets go, the push of the rod is there on the way back.
    #[test]
    fn the_rod_is_light_to_pull_and_pushes_the_finger_back() {
        let run = |force: &dyn Fn(u32) -> f32, ms: u32| {
            let (mut line, mut x) = (Line::NEW, 0.0f32);
            let mut on = std::collections::VecDeque::from(vec![Trigger::Off; 4]);
            let mut all = vec![];
            let mut effect = Trigger::Off;
            for t in 0..ms {
                if t % 4 == 0 {
                    let r2 = x as u8;
                    let lets_go = line.draw.step(1.0 + f64::from(t) / 1000.0, r2);
                    on.push_back(line.step(10_000 + u64::from(t), Sees { lets_go, ..see(Trigger::Off, [255, r2]) }).hold[1]);
                    effect = on.pop_front().unwrap();
                }
                let zone = (x / 255.0 * 9.0).min(8.99) as usize;
                let motor = match effect {
                    Trigger::Halves(z) => 0.5 * f32::from(z[zone]),
                    Trigger::MultiFeedback(z) => f32::from(z[zone]),
                    _ => 0.0,
                };
                x = (x + (force(t) - 1.3 - 1.2 * x / 255.0 - 0.75 * motor) / 0.94).clamp(0.0, 255.0);
                all.push((t, x, motor));
            }
            all
        };
        // Pulled with 3.6 N, held with it, and let go within 30 ms at 1.2 s.
        let all = run(&|t| 3.6 * (1.0 - ((t as f32 - 1200.0) / 30.0).clamp(0.0, 1.0)), 1600);
        let most = |from: u32, to: u32| all.iter().filter(|a| (from..to).contains(&a.0)).fold(0.0f32, |m, a| m.max(a.2));
        assert!(all[600].1 > 250.0 && most(0, 1200) <= 0.5, "pulled in {:?}, {} steps at most", all.iter().find(|a| a.1 > 250.0), most(0, 1200));
        let push = all.iter().find(|a| a.2 >= 2.0).unwrap();
        let back = all.iter().find(|a| a.0 > 1200 && a.1 < 20.0).unwrap().0;
        println!("pushed from {push:?}, at rest after {} ms", back - 1200);
        assert!(push.0 - 1200 < 60 && push.1 > 130.0 && back - 1200 < 110, "{push:?} {back}");
        // A finger that wants to stay at 150 and corrects its force after 120 ms: no lasting change between the two.
        let wants = std::cell::Cell::new([0.0f32; 121]);
        let mut x = 0.0f32;
        let (mut line, mut changes, mut was) = (Line::NEW, vec![], Trigger::Off);
        for t in 0..6000u32 {
            let mut late = wants.get();
            late.copy_within(1.., 0);
            late[120] = x;
            wants.set(late);
            let force = (2.4 + 0.012 * (150.0 - late[0])).clamp(0.0, 8.0);
            let zone = (x / 255.0 * 9.0).min(8.99) as usize;
            let motor = match was { Trigger::Halves(z) => 0.5 * f32::from(z[zone]), Trigger::MultiFeedback(z) => f32::from(z[zone]), _ => 0.0 };
            x = (x + (force - 1.3 - 1.2 * x / 255.0 - 0.75 * motor) / 0.94).clamp(0.0, 255.0);
            if t % 4 == 0 {
                let lets_go = line.draw.step(1.0 + f64::from(t) / 1000.0, x as u8);
                let effect = line.step(10_000 + u64::from(t), Sees { lets_go, ..see(Trigger::Off, [255, x as u8]) }).hold[1];
                if effect != was { changes.push(t); was = effect; }
            }
        }
        println!("held at 150 by a slow hand: {} changes, {changes:?}", changes.len());
        assert!(changes.iter().filter(|t| **t > 3000).count() <= 2, "{changes:?}");
    }

    /// The rod is unfolded and folded while it is in the hand. A fish has the same states as other animals.
    #[test]
    fn the_action_follows_from_the_state_of_the_interaction() {
        let is = |held: bool, state: u32| does(held, Some(Interaction { target: 7, state }), |ped| ped == 7);
        assert_eq!([is(true, UNFOLDS), is(true, FOLDS), is(false, UNFOLDS), is(false, FOLDS)], [Does::Unfolds, Does::Folds, Does::Nothing, Does::Nothing]);
        assert_eq!(MOVES.map(|state| is(false, state)), [Does::Moves; 3]);
        assert_eq!(animals::WITHDRAW.map(|state| is(false, state)), [Does::Returns; 2]);
        assert_eq!(animals::WITHDRAW.map(|state| does(false, Some(Interaction { target: 8, state }), |ped| ped == 7)), [Does::Nothing; 2]);
        assert_eq!([is(true, 0x1234), does(true, None, |_| true)], [Does::Nothing; 2]);
    }

    /// The option mutes the title's sound of a tug: its level is reported instead, as long as the line is out.
    #[test]
    fn a_muted_tug_is_noticed() {
        let _one = crate::haptics::fishing::alone();
        let noticed = |out: bool, loud: f32| {
            TUG.store(0, Relaxed);
            LINE_OUT.store(out, Relaxed);
            hears(loud);
            TUG.load(Relaxed) != 0
        };
        assert_eq!([(true, 1.3), (true, 0.25), (false, 1.3)].map(|(out, loud)| noticed(out, loud)), [true, false, false]);
        TUG.store(0, Relaxed);
        LINE_OUT.store(false, Relaxed);
    }

    /// The title's structures, with only the fields that are read.
    #[test]
    fn the_peak_of_the_titles_mix_is_read() {
        let mut image = vec![0u8; 0xAA3_7000];
        let mut groups = vec![0u8; 4 * 0x820];
        let mut manager = vec![0u8; 0x20];
        let mut sound = vec![0.1f32; 256];
        sound[200] = -1.5;
        let base = image.as_ptr() as usize;
        assert_eq!(haptic_sound(base), None, "the title's data do not exist yet");
        let put = |to: &mut [u8], at: usize, v: usize| to[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(&mut groups, 2 * 0x820 + 0x670, sound.as_ptr() as usize);
        manager[0x14] = 4;
        put(&mut manager, 0x18, groups.as_ptr() as usize);
        image[0xAA3_6944] = 2;
        put(&mut image, 0xA92_4088, manager.as_ptr() as usize);
        assert_eq!(haptic_sound(base), Some(1.5));
    }

    /// The sound of a single tug lasts for 0.19 s without a pause.
    #[test]
    fn one_long_tug_is_no_bite() {
        let mut b = Bites { since: 1, first: 0, second: 0, again: 0, last: 0 };
        for at in (14_000..14_190).step_by(5) {
            b = b.step(at, true);
        }
        for at in (14_190..14_700).step_by(5) {
            b = b.step(at, false);
        }
        assert_eq!((b.first, b.second), (14_000, 0));
        assert_eq!(b.step(14_730, true).second, 14_730);
        // A sound that does not end is a single tug as well.
        let mut b = Bites { since: 1, first: 0, second: 0, again: 0, last: 0 };
        for at in (14_000..16_000).step_by(5) {
            b = b.step(at, true);
        }
        assert_eq!((b.first, b.second), (14_000, 0));
    }

    #[test]
    fn circle_cuts_the_line_and_the_rod_is_ready_again() {
        let off = Trigger::Off;
        for title in [off, STRIKE] {
            let mut l = Line { phase: Phase::Reel(0), ..Line::NEW };
            let reels = Sees { turns: true, ..see(title, [0, 0]) };
            if title == STRIKE {
                l.step(9_000, reels);
            }
            let o = Sees { circle: true, ..reels };
            assert_eq!(l.shake(10_000, o), Some(Shake::Snip));
            assert_eq!(l.shake(10_100, o), Some(Shake::Snip));
            assert_eq!(l.step(10_480, reels), Fishing { hold: [off; 2], shake: None });
            assert_eq!(l.hold(11_060, reels)[1], if title == off { LIGHT } else { off }, "the title removes its effect later");
            assert_eq!(l.hold(11_100, Sees { turns: true, ..see(off, [255, 0]) }), [off, LIGHT], "the stick moves");
        }
        // A strike without a fish, followed by a new cast; not while R2 is still held.
        let mut l = Line { phase: Phase::Reel(0), ..Line::NEW };
        assert_eq!(l.hold(10_000, see(off, [255, 255])), [off; 2]);
        l.stick = 9_500;
        l.step(10_100, see(off, [255, 0]));
        assert_eq!(l.phase, Phase::Reel(0), "not after 4 s without reeling");
        l.step(10_600, see(off, [255, 90]));
        assert_eq!(l.phase, Phase::Back(10_600));
    }
}
