//! Fishing: L2 holds the rod, R2 takes it back for the cast and strikes; the fish is
//! reeled in with the stick, the triggers free.
//!
//! The title itself has one notch on R2 while the float is in the water, and tells
//! nothing of a bite but by the motors and the haptic sounds.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::trigger::Trigger;
use crate::vh::Api;

/// The fishing rod, by its hash as a weapon.
const ROD: u32 = 0xCCCA_787D;

/// The title's own while the float is in the water: where to strike.
pub(crate) const STRIKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 4, 0, 0, 0, 0, 0]);
/// Both hands on the rod; held faster while it goes back.
const GRIP: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 1, 1, 1, 1, 1]);
const FAST: Trigger = Trigger::MultiFeedback([1; 10]);
/// R2 as the rod goes back: the further the harder, and a little more once held.
const BACK: [u8; 10] = [0, 1, 1, 1, 2, 2, 2, 3, 3, 3];
const NIBBLES: u64 = 300;
const BITES: u64 = 700;
const PULLS: u64 = 500;
const SNIPS: u64 = 450;

/// What shakes the triggers for a moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shake {
    /// A fish tries the lure: too early to strike.
    Nibble,
    Bite,
    /// Struck, the fish pulls at the rod (L2).
    Pull,
    /// The line is cut.
    Snip,
}

/// What the rod does to L2 and R2.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Fishing {
    pub hold: [Trigger; 2],
    pub shake: Option<Shake>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// The rod in the hands; R2 takes it back.
    Ready,
    Back(u64),
    /// The line flies out.
    Cast(u64),
    Water(Bites),
    /// Struck, with a fish on it since (ms; 0: none seen): reeled in by the stick, the
    /// triggers do nothing.
    Reel(u64),
    /// Circle: the line is cut.
    Cut(u64),
}

/// The float in the water since; the first tug at it and the second (ms; 0: not yet).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Bites {
    since: u64,
    first: u64,
    second: u64,
    /// When one was last felt.
    last: u64,
}

impl Bites {
    /// The title's motors run weakly all the time and more strongly at a tug: once when the fish tests
    /// the bait, and 0.55 to 0.70 s later when it bites. With a strike at the first tug, the fish is
    /// gone (in-game log).
    fn step(mut self, at: u64, tug: bool) -> Self {
        // The float's own splash.
        if !tug || at.wrapping_sub(self.since) < 1000 {
            return self;
        }
        // One tug is felt for up to 0.2 s.
        let new = at.wrapping_sub(std::mem::replace(&mut self.last, at)) > 150;
        if !new {
        } else if self.first == 0 || at.wrapping_sub(self.first) > 5000 {
            (self.first, self.second) = (at, 0);
        } else if self.second == 0 && at.wrapping_sub(self.first) >= 400 {
            self.second = at;
        }
        self
    }
}

struct Line {
    phase: Phase,
    /// When the stick was last away from its rest (ms).
    stick: u64,
    /// R2 was free, circle was held, the step before.
    free: bool,
    circle: bool,
}

/// What the line goes by: the title's R2, how far L2 and R2 are, the stick, circle, a tug.
#[derive(Clone, Copy, Default)]
struct Sees {
    title: Option<Trigger>,
    pulls: [u8; 2],
    turns: bool,
    circle: bool,
    tug: bool,
}

impl Line {
    const NEW: Self = Self { phase: Phase::Ready, stick: 0, free: false, circle: false };

    /// What L2 and R2 are to have.
    fn step(&mut self, at: u64, Sees { title, pulls, turns, circle, tug }: Sees) -> Fishing {
        if turns {
            self.stick = at;
        }
        let cut = circle && !self.circle;
        self.circle = circle;
        // Asked each time, so that it is known when R2 is free.
        let pressed = std::mem::replace(&mut self.free, pulls[1] < 40) && pulls[1] >= 40;
        let rests = at.wrapping_sub(self.stick);
        self.phase = match self.phase {
            // The title takes a moment to let R2 go: 0.3 to 1.1 s.
            Phase::Cut(from) if at.wrapping_sub(from) < if title == Some(STRIKE) { 2000 } else { 500 } => Phase::Cut(from),
            Phase::Cut(_) => Phase::Ready,
            Phase::Water(_) | Phase::Reel(_) if cut => Phase::Cut(at),
            Phase::Water(bites) if title == Some(STRIKE) => Phase::Water(bites.step(at, tug)),
            _ if title == Some(STRIKE) => Phase::Water(Bites { since: at, first: 0, second: 0, last: 0 }),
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
        let within = |from: u64, ms: u64| from != 0 && at.wrapping_sub(from) < ms;
        let hold = match self.phase {
            Phase::Ready => [GRIP, Trigger::MultiFeedback(BACK)],
            Phase::Back(from) => {
                let more = u8::from(at.wrapping_sub(from) >= 600);
                [FAST, Trigger::MultiFeedback(BACK.map(|z| if z > 0 { z + more } else { 0 }))]
            }
            Phase::Cast(_) => [GRIP, Trigger::Off],
            Phase::Water(_) => [GRIP, STRIKE],
            Phase::Cut(_) | Phase::Reel(_) => [Trigger::Off; 2],
        };
        let shake = match self.phase {
            Phase::Water(b) if within(b.second, BITES) => Some(Shake::Bite),
            Phase::Water(b) if b.second == 0 && within(b.first, NIBBLES) => Some(Shake::Nibble),
            Phase::Reel(from) if within(from, PULLS) => Some(Shake::Pull),
            Phase::Cut(from) if within(from, SNIPS) => Some(Shake::Snip),
            _ => None,
        };
        Fishing { hold, shake }
    }
}

/// When the title last let a tug be felt (ms): its motors above their faint hum, or a loud
/// haptic sound.
static TUG: AtomicU64 = AtomicU64::new(0);
/// When the player last had the rod in hand, and at the ready (ms; 0: not).
static HELD: AtomicU64 = AtomicU64::new(0);
static FISHES: AtomicU64 = AtomicU64::new(0);
/// The right stick (x, y), 128 in the middle.
static STICK: [AtomicU32; 2] = [const { AtomicU32::new(128) }; 2];

/// The right stick, from each of the pad's reports.
pub(crate) fn stick(x: u8, y: u8) {
    STICK[0].store(x.into(), Relaxed);
    STICK[1].store(y.into(), Relaxed);
}

/// How strong the title wants the second motor. In steps of 1/256: the hum is one, a
/// tug two to five.
pub(crate) fn motor(strength: f32) {
    if strength > 0.006 && FISHES.load(Relaxed) != 0 {
        TUG.store(unsafe { GetTickCount64() }, Relaxed);
    }
}

/// The loudest sample the title's mixer has for the pad's actuators just now. It is there
/// with the game's vibration at 0 as well, where the motors are not asked. The places
/// are VODKA's (`haptics.rs`) for this build.
fn haptic_sound(base: usize) -> Option<f32> {
    fn read<T: Copy + Default>(at: usize) -> Option<T> {
        let (mut to, mut got) = (T::default(), 0);
        // SAFETY: plain data of that size; what is not mapped is an error, not a fault.
        // Checking each place first takes 0.1 s here.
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
    // 256 samples.
    (0..8).try_fold(0.0f32, |loud, i| {
        let part: [f32; 32] = read(channel + i * 128)?;
        Some(part.iter().filter(|s| s.is_finite()).fold(loud, |l, s| l.max(s.abs())))
    })
}

/// Values from in-game logs: 1.3 to 2.2 for a tug, at most 0.25 for the float and the reel.
const LOUD: f32 = 0.8;

/// From the sending thread, every few ms, while the float is in the water.
pub(crate) fn listen() {
    if IN_WATER.load(Relaxed) && haptic_sound(crate::title::base()).is_some_and(|l| l > LOUD) {
        TUG.store(unsafe { GetTickCount64() }, Relaxed);
    }
}
static IN_WATER: AtomicBool = AtomicBool::new(false);

/// From the script, each frame: whether the rod is in the hands, and no fish is.
pub(crate) fn poll(api: &Api, weapon: u32) {
    const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
    const FISHING: u64 = 443;
    /// Taking the rod out, and showing a fish.
    const SHOWS: u64 = 330;
    let at = unsafe { GetTickCount64() };
    if weapon == ROD {
        HELD.store(at, Relaxed);
    }
    let held = HELD.load(Relaxed);
    if held == 0 || at.wrapping_sub(held) > 5000 || ![crate::ammo::PLAYER_PED_ID, TASK_ACTIVE].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(crate::ammo::PLAYER_PED_ID, &[]);
    let is = |task| api.ask(TASK_ACTIVE, &[a, b, task])[0] & 0xFF != 0;
    if [a, b] != [0; 2] && is(FISHING) && !is(SHOWS) {
        FISHES.store(at, Relaxed);
    }
}

pub(crate) fn now(titles: [Option<Trigger>; 2], in_vehicle: bool, pulls: [u8; 2]) -> Option<Fishing> {
    static LINE: Mutex<Line> = Mutex::new(Line::NEW);
    let at = unsafe { GetTickCount64() };
    let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
    let fishes = FISHES.load(Relaxed);
    // A gun's or a vehicle's effect is not the rod's.
    let free = titles[0].is_none_or(|t| t == Trigger::Off) && titles[1].is_none_or(|t| t == Trigger::Off || t == STRIKE);
    if in_vehicle || !free || fishes == 0 || at.wrapping_sub(fishes) > 300 {
        line.phase = Phase::Ready;
        IN_WATER.store(false, Relaxed);
        return None;
    }
    let was = line.phase;
    let fishing = line.step(at, Sees {
        title: titles[1],
        pulls,
        turns: STICK.iter().any(|s| s.load(Relaxed).abs_diff(128) > 60),
        circle: crate::pad::held() & crate::pad::B != 0,
        tug: at.wrapping_sub(TUG.load(Relaxed)) < 40,
    });
    IN_WATER.store(matches!(line.phase, Phase::Water(_)), Relaxed);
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

    /// A cast, a strike and the reeling, as in an in-game log.
    #[test]
    fn a_cast_a_bite_and_a_strike() {
        let off = Trigger::Off;
        let mut l = Line::NEW;
        assert_eq!(l.hold(10_000, see(off, [255, 0])), [GRIP, Trigger::MultiFeedback(BACK)]);
        assert_eq!(l.hold(10_100, see(off, [255, 200])), [FAST, Trigger::MultiFeedback(BACK)]);
        assert_eq!(l.hold(11_200, see(off, [255, 255]))[1], Trigger::MultiFeedback([0, 2, 2, 2, 3, 3, 3, 4, 4, 4]));
        assert_eq!(l.hold(11_300, see(off, [255, 0])), [GRIP, off]);
        let wet = see(STRIKE, [255, 0]);
        let tug = Sees { tug: true, ..wet };
        assert_eq!(l.hold(13_600, wet), [GRIP, STRIKE]);
        assert_eq!(l.hold(13_650, tug), [GRIP, STRIKE], "its splash");
        // 36:27.855, 36:28.406 and :28.743 in the log.
        assert_eq!(l.shake(27_855, tug), Some(Shake::Nibble));
        assert_eq!(l.shake(27_900, tug), Some(Shake::Nibble), "the same one");
        assert_eq!(l.hold(28_200, wet), [GRIP, STRIKE]);
        assert_eq!(l.shake(28_406, tug), Some(Shake::Bite));
        assert_eq!(l.shake(28_743, tug), Some(Shake::Bite));
        assert_eq!(l.hold(29_220, wet), [GRIP, STRIKE]);
        let struck = l.step(29_278, see(off, [255, 255]));
        assert_eq!(struck, Fishing { hold: [off; 2], shake: Some(Shake::Pull) });
        assert_eq!(l.shake(29_800, see(off, [255, 255])), None);
        assert_eq!(l.hold(30_000, Sees { turns: true, ..see(off, [0, 0]) }), [off; 2]);
        assert_eq!(l.hold(33_000, see(off, [255, 0])), [off; 2], "a rest");
        assert_eq!(l.hold(35_000, see(off, [255, 0]))[0], GRIP, "nothing was on it");
    }

    /// The places in the title, in a copy of nothing else.
    #[test]
    fn a_haptic_sound_is_heard() {
        let mut image = vec![0u8; 0xAA3_7000];
        let mut groups = vec![0u8; 4 * 0x820];
        let mut manager = vec![0u8; 0x20];
        let mut sound = vec![0.1f32; 256];
        sound[200] = -1.5;
        let base = image.as_ptr() as usize;
        assert_eq!(haptic_sound(base), None, "nothing there yet");
        let put = |to: &mut [u8], at: usize, v: usize| to[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(&mut groups, 2 * 0x820 + 0x670, sound.as_ptr() as usize);
        manager[0x14] = 4;
        put(&mut manager, 0x18, groups.as_ptr() as usize);
        image[0xAA3_6944] = 2;
        put(&mut image, 0xA92_4088, manager.as_ptr() as usize);
        assert_eq!(haptic_sound(base), Some(1.5));
    }

    /// The vibration off, 17:23:48 in the log: the sound of one tug lasts.
    #[test]
    fn one_long_tug_is_no_bite() {
        let mut b = Bites { since: 1, first: 0, second: 0, last: 0 };
        for at in (14_000..14_190).step_by(5) {
            b = b.step(at, true);
        }
        for at in (14_190..14_700).step_by(5) {
            b = b.step(at, false);
        }
        assert_eq!((b.first, b.second), (14_000, 0));
        assert_eq!(b.step(14_730, true).second, 14_730);
        // One that does not end.
        let mut b = Bites { since: 1, first: 0, second: 0, last: 0 };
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
            assert_eq!(l.hold(11_060, reels)[0], if title == off { GRIP } else { off }, "the title's comes off a little later");
            assert_eq!(l.hold(11_100, Sees { turns: true, ..see(off, [255, 0]) }), [GRIP, Trigger::MultiFeedback(BACK)], "the stick moves");
        }
        // Struck, nothing there, and cast again at once; not while R2 is just still held.
        let mut l = Line { phase: Phase::Reel(0), ..Line::NEW };
        assert_eq!(l.hold(10_000, see(off, [255, 255])), [off; 2]);
        l.stick = 9_500;
        l.step(10_100, see(off, [255, 0]));
        assert_eq!(l.phase, Phase::Reel(0), "not by the 4 s");
        assert_eq!(l.hold(10_600, see(off, [255, 90]))[0], FAST);
    }
}
