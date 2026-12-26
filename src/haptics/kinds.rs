//! Separate strength for each kind of haptics. The title's mixer adds the voices to `PadHaptics` one by one,
//! through a single function that receives the strength of each. That call is intercepted here, and for this
//! one group a different strength is passed. The title therefore still performs all of the mixing itself.
//!
//! The kind of a voice is given by the bank of its sound; banks have numbers, not names. Their meaning was
//! derived from an in-game recording of half an hour: which of them sounded during which player action.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};

use super::{BASE, FRAME, PAD_HAPTICS, order};
use crate::loader::peek;

/// In the order of their options.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Kind {
    Steps,
    Fights,
    Shots,
    Handling,
    Explosions,
    Engines,
    Road,
    Crashes,
    Doors,
    Water,
    Weather,
    Parachute,
    Phone,
    Other,
    Falls,
    Jumps,
    Menus,
}
use Kind::*;
pub(crate) const KINDS: usize = Menus as usize + 1;

/// By a bank's number. Build 1.0.2.1.
const BANKS: [(u16, Kind); 92] = [
    (7, Explosions),
    (9, Handling),
    (10, Handling),
    (11, Handling),
    (13, Fights),
    (14, Fights),
    (16, Steps),
    (31, Road),
    (33, Phone),
    (35, Steps),
    (39, Road),
    (40, Doors),
    (42, Engines),
    (45, Road),
    (50, Water),
    (203, Water),
    (252, Jumps),
    (253, Jumps),
    (257, Crashes),
    (258, Explosions),
    (260, Parachute),
    (262, Water),
    (269, Weather),
    (418, Explosions),
    (419, Explosions),
    (420, Explosions),
    (422, Shots),
    (423, Handling),
    (424, Explosions),
    (427, Shots),
    (428, Shots),
    (429, Shots),
    (432, Shots),
    (433, Shots),
    (436, Fights),
    (438, Shots),
    (439, Shots),
    (440, Handling),
    (451, Menus),
    (484, Fights),
    (486, Parachute),
    (488, Fights),
    (492, Jumps),
    (496, Parachute),
    (497, Parachute),
    (498, Parachute),
    (505, Parachute),
    (529, Road),
    (605, Road),
    (670, Crashes),
    (704, Crashes),
    (711, Crashes),
    (747, Shots),
    (752, Jumps),
    (877, Engines),
    (884, Road),
    (885, Road),
    (886, Road),
    (893, Engines),
    (894, Engines),
    (907, Engines),
    (910, Engines),
    (914, Engines),
    (916, Engines),
    (918, Engines),
    (920, Engines),
    (923, Engines),
    (980, Engines),
    (1029, Engines),
    (1060, Engines),
    (1061, Engines),
    (1078, Water),
    (1503, Crashes),
    (1559, Explosions),
    (1561, Crashes),
    (1570, Falls),
    (1571, Steps),
    (1572, Falls),
    (1582, Water),
    (1600, Engines),
    (1601, Engines),
    (1602, Engines),
    (1605, Water),
    (1610, Water),
    (1618, Handling),
    (1620, Shots),
    (1622, Explosions),
    (1633, Handling),
    (1637, Explosions),
    (1642, Crashes),
    (1722, Water),
    (1746, Engines),
];

/// By the pack a bank is in, where the bank is not known: the weapons' own, the vehicles' two.
const PACKS: [(u16, Kind); 3] = [(214, Engines), (215, Engines), (217, Shots)];

/// Sounds that are made of short pieces, by their own number.
const PIECES: [(u32, Kind); 15] = [
    (0x0000_0000, Engines),
    (0x0178_927C, Engines),
    (0x03AB_A2BD, Fights),
    (0x0838_012B, Road),
    (0x0DD5_CAD2, Handling),
    (0x0E15_D162, Phone),
    (0x10D3_065E, Handling),
    (0x2601_4BE2, Phone),
    (0x328D_33CF, Crashes),
    (0x554B_6D55, Steps),
    (0x5635_2C1C, Parachute),
    (0x6282_8E2A, Weather),
    (0x775D_82F2, Water),
    (0x8E66_12BF, Engines),
    (0xE71B_D32A, Parachute),
];

/// The one call of what gives a voice's samples to a group: voice, the group's channels, 256
/// samples, the group, the strength in each channel now and a frame ago.
const GIVE_CALL: usize = 0x4DC_CA0D;
const GIVE: usize = 0x4DC_CC10;
/// The instruction before the call: vzeroupper.
const BEFORE: [u8; 3] = [0xC5, 0xF8, 0x77];
const MIXER: usize = 0xA92_4088;
/// The sources of all voices, how large and how many, and the slots their banks are in.
const SOURCES: usize = 0x9AF_29F8;
const SOURCE_SIZE: usize = 0x9AF_2A04;
const SOURCE_COUNT: usize = 0x9AF_2A00;
const SLOTS: usize = 0xA92_46E8;
const SLOT_SIZE: usize = 0x868;

type Gains = [f32; 16];
type GiveFn = unsafe extern "system" fn(usize, u32, *const c_void, usize, *const Gains, *const Gains);
/// What it goes on to; 0: not hooked.
static GOES: AtomicUsize = AtomicUsize::new(0);
/// The strength of each kind (`f32` bits), and whether any is not 1.
static STRENGTHS: [AtomicU32; KINDS] = [const { AtomicU32::new(1.0f32.to_bits()) }; KINDS];
static ANY: AtomicBool = AtomicBool::new(false);

/// From the script: how strong each kind is to be; all as the title has them while nothing plays.
pub(super) fn set(strengths: [f32; KINDS]) {
    for (to, s) in STRENGTHS.iter().zip(strengths) {
        to.store(s.to_bits(), Relaxed);
    }
    ANY.store(strengths != [1.0; KINDS], Relaxed);
}

fn find<K: Ord + Copy>(of: &[(K, Kind)], key: K) -> Option<Kind> {
    of.binary_search_by_key(&key, |k| k.0).ok().map(|i| of[i].1)
}

/// What the voice's sound is.
///
/// # Safety
/// `voice` is one that the mixer has in hand now, on its own thread.
unsafe fn kind(voice: usize) -> Kind {
    let base = BASE.load(Relaxed);
    // SAFETY: the title has just used the voice's source and its slot itself; the numbers are looked at first.
    unsafe {
        let id = ((voice + 0x5F8) as *const i16).read();
        let sources = ((base + SOURCES) as *const usize).read();
        if id < 0 || id as u32 >= ((base + SOURCE_COUNT) as *const u32).read() || sources == 0 {
            return Other;
        }
        let source = sources + id as usize * ((base + SOURCE_SIZE) as *const u32).read() as usize;
        match ((source + 0x36) as *const u8).read() {
            0 => {
                let slot = ((source + 0x68) as *const i16).read();
                let slots = ((base + SLOTS) as *const usize).read();
                if slot < 0 || slots == 0 {
                    return Other;
                }
                let slot = slots + slot as usize * SLOT_SIZE;
                let bank = ((slot + 0xA8) as *const u32).read();
                u16::try_from(bank).ok().and_then(|b| find(&BANKS, b)).or_else(|| find(&PACKS, peek::<u16>(peek::<usize>(slot + 8)? + 0x2E)?)).unwrap_or(Other)
            }
            // Made by the engine's own synthesizer.
            3 => Engines,
            4 => find(&PIECES, ((source + 0x60) as *const u32).read()).unwrap_or(Other),
            _ => Other,
        }
    }
}

/// Click used by the title for its menus, the phone and more; and one for objects in the player's hand.
const CLICK: u32 = 0x2601_4BE2;
const IN_HAND: u32 = 0x0DD5_CAD2;
/// When a menu's own sound was last heard, in frames of the mixer (0: never).
static MENU: AtomicU64 = AtomicU64::new(0);
/// So long after it (half a second) the click is the menu's.
const MENU_FOR: u64 = 24_000;

/// Their hands meet: the hold in which they did, and when (in frames of the mixer).
static MET: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// From this on it is heard.
const HEARD: f32 = 0.004;
/// Time for which the click keeps its full level, and time by which it has faded out. The title's click has a
/// second pulse at 0.11 s and rings until 0.4 s (in-game recording), an echo where a short click is expected.
const WHOLE: f32 = 0.045 * 48_000.0;
const GONE: f32 = 0.070 * 48_000.0;

/// How much is left of the click as their hands meet, at the end and at the start of this frame at `at`; `loud`: how
/// loud it is. The first one of each hold only.
fn meets(at: u64, loud: f32) -> [f32; 2] {
    let left = |met: u64| [FRAME as u64, 0].map(|on| ((GONE - (at.saturating_sub(met) + on) as f32) / (GONE - WHOLE)).clamp(0.0, 1.0));
    let [hold, met] = [0, 1].map(|i| MET[i].load(Relaxed));
    if met != 0 && left(met)[1] > 0.0 {
        return left(met);
    }
    match crate::hands::meet() {
        Some(now) if now != hold && loud > HEARD => {
            MET[0].store(now, Relaxed);
            MET[1].store(at, Relaxed);
            left(at)
        }
        _ => [0.0; 2],
    }
}

/// What it is by the moment, and how much of it is felt at the end and at the start of this frame.
///
/// # Safety
/// As for `kind`.
unsafe fn by_moment(voice: usize, kind: Kind, loud: impl FnOnce() -> f32) -> (Kind, [f32; 2]) {
    let at = super::RING.got().max(1);
    if kind == Menus {
        MENU.store(at, Relaxed);
    }
    let strength = f32::from_bits(STRENGTHS[kind as usize].load(Relaxed));
    if !matches!(kind, Phone | Handling) {
        return (kind, [strength; 2]);
    }
    let base = BASE.load(Relaxed);
    // SAFETY: `kind` has just read the same, or it would be none of these two.
    let (sort, sound) = unsafe {
        let source = ((base + SOURCES) as *const usize).read() + ((voice + 0x5F8) as *const i16).read() as usize * ((base + SOURCE_SIZE) as *const u32).read() as usize;
        (((source + 0x36) as *const u8).read(), ((source + 0x60) as *const u32).read())
    };
    if sort != 4 || !matches!(sound, CLICK | IN_HAND) {
        return (kind, [strength; 2]);
    }
    let menu = MENU.load(Relaxed);
    if sound == CLICK && (menu != 0 && at.saturating_sub(menu) < MENU_FOR || crate::paused()) {
        return (Menus, [f32::from_bits(STRENGTHS[Menus as usize].load(Relaxed)); 2]);
    }
    if !crate::hands::lately() {
        return (kind, [strength; 2]);
    }
    // Releasing the hand has no effect: the grip only loosens.
    let left = if sound == CLICK { meets(at, loud()) } else { [0.0; 2] };
    (kind, left.map(|l| l * crate::settings::haptics_hands()))
}

/// Whether `group` is `PadHaptics`.
///
/// # Safety
/// On the mixer's own thread.
unsafe fn is_ours(group: usize) -> bool {
    let base = BASE.load(Relaxed);
    // SAFETY: the title has just gone the same way to its groups.
    unsafe {
        let groups = ((((base + MIXER) as *const usize).read() + 0x18) as *const usize).read();
        group == groups + usize::from(((base + PAD_HAPTICS) as *const u16).read()) * 0x820
    }
}

unsafe extern "system" fn give(voice: usize, channels: u32, samples: *const c_void, group: usize, now: *const Gains, was: *const Gains) {
    let _inside = crate::unload::Inside::enter();
    // SAFETY: what the call led to; on the mixer's thread, with what the title gave.
    unsafe {
        let on = std::mem::transmute::<usize, GiveFn>(GOES.load(Acquire));
        let gives = order::works();
        if (gives || ANY.load(Relaxed)) && super::LISTENS.load(Relaxed) && !crate::unload::gone() && is_ours(group) {
            let loud = || (samples as *const [f32; FRAME]).as_ref().map_or(0.0, highest) * (*now)[0].abs().max((*now)[1].abs());
            let (kind, [strength, before]) = by_moment(voice, kind(voice), loud);
            // What matters more turns it down: the title goes from what it was a frame ago to what it is now.
            let [at_end, at_start] = if gives {
                let loud = (samples as *const [f32; FRAME]).as_ref().map_or(0.0, highest);
                order::voice(kind, loud * strength * (*now)[0].abs().max((*now)[1].abs()))
            } else {
                [1.0; 2]
            };
            // It has two channels; what is above them stays.
            let other = |gains: *const Gains, by: f32, strength: f32| {
                let mut g = Strengths(*gains);
                g.0[..2].iter_mut().for_each(|g| *g *= strength * by);
                g
            };
            let (now, was) = (other(now, at_end, strength), other(was, at_start, before));
            return on(voice, channels, samples, group, &now.0, &was.0);
        }
        on(voice, channels, samples, group, now, was);
    }
}

/// The highest point of a voice's samples. As whole numbers: a larger one is larger there too, and that is much faster.
fn highest(samples: &[f32; FRAME]) -> f32 {
    f32::from_bits(samples.iter().fold(0, |top, x| top.max(x.abs().to_bits() as i32)) as u32)
}

/// The title reads them with moves that need this.
#[repr(align(32))]
struct Strengths(Gains);

/// Puts [`give`] in the place of that call. Whether it was still the title's own.
///
/// The call's bytes lie across two aligned eights, and the mixer runs meanwhile. So the jump to
/// [`give`] is made where only the upper half of the call's distance is another one: that half
/// lies in one.
///
/// # Safety
/// `base` is the mapped title of build 1.0.2.1, and this module stays while it leads here (unload.rs).
pub(super) unsafe fn hook(base: usize) -> Result<bool, String> {
    let at = base + GIVE_CALL;
    if peek::<[u8; 3]>(at - 3) != Some(BEFORE) {
        return Err("other code before it".into());
    }
    let (old, goes) = crate::title::call(at).ok_or("other code there")?;
    let into = goes & 0xFFFF;
    let room = crate::title::room_near(at, into + 14).ok_or("no memory near the title")?;
    let jump = room + into;
    // SAFETY: fresh memory of our own; the two bytes are of one instruction and in one aligned eight.
    unsafe {
        // jmp [rip+0]; the address
        (jump as *mut [u8; 6]).write([0xFF, 0x25, 0, 0, 0, 0]);
        ((jump + 6) as *mut usize).write_unaligned(give as *const () as usize);
        let mut was = 0;
        if VirtualProtect(jump as *const c_void, 14, PAGE_EXECUTE_READ, &mut was) == 0 {
            return Err("the jump cannot be made to run".into());
        }
        let far = i32::try_from(jump as isize - (at + 5) as isize).map_err(|_| "too far")?.to_le_bytes();
        if far[..2] != old[1..3] {
            return Err("the jump is not where it should be".into());
        }
        GOES.store(goes, Release);
        crate::loader::patch(at + 3, &old[3..], &far[2..])?;
    }
    Ok(goes == base + GIVE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

    /// The title's click as their hands meet: its first 45 ms, gone by 70, once in each hold.
    #[test]
    fn their_hands_meet_with_one_short_click() {
        let step = FRAME as u64;
        crate::hands::holds(None);
        assert_eq!(meets(1000, 0.05), [0.0; 2], "no hands");
        crate::hands::holds(Some(77));
        assert_eq!(meets(2000, 0.001), [0.0; 2], "not yet heard");
        let all: Vec<_> = (0..80).map(|n| meets(50_000 + n * step, 0.05)).collect();
        assert_eq!((all[0], all[7]), ([1.0; 2], [1.0; 2]), "from its very start");
        assert!(all.windows(2).all(|w| w[0][0] == w[1][1] && w[0][0] >= w[1][0]), "without a jump: {all:?}");
        let ends = all.iter().position(|l| l[0] == 0.0).unwrap() as f32 * FRAME as f32 / 48.0;
        assert!((60.0..=70.0).contains(&ends) && all[14..].iter().all(|l| *l == [0.0; 2]), "{ends} ms: no echo");
        // The next hold has its own; let go before they meet, it still comes, and then no more.
        crate::hands::holds(Some(78));
        assert_eq!(meets(200_000, 0.05), [1.0; 2]);
        crate::hands::holds(None);
        assert_eq!(meets(200_000 + 30 * step, 0.05), [0.0; 2]);
    }

    #[test]
    fn the_lists_are_in_order() {
        assert!(BANKS.windows(2).all(|w| w[0].0 < w[1].0) && PACKS.windows(2).all(|w| w[0].0 < w[1].0) && PIECES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!((find(&BANKS, 433), find(&BANKS, 434), find(&PIECES, 0x328D_33CF)), (Some(Shots), None, Some(Crashes)));
        // Each has something of its own to say.
        for k in (0..KINDS as u8).filter(|&k| k != Other as u8) {
            assert!(BANKS.iter().any(|b| b.1 as u8 == k), "{k}");
        }
    }

    /// The call and the function in an image of nothing else, with a voice of each sort: what it gives on.
    #[test]
    fn each_kind_has_its_own_strength_in_that_group_only() {
        // SAFETY: memory of our own, large enough for all that is written.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0xB07_0000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
            let put = |at: usize, v: usize| (at as *mut usize).write_unaligned(v);
            // rax: now, rcx: a frame ago (their first eight each, aligned) into the group; ret
            let code = [
                0x48, 0x8B, 0x44, 0x24, 0x28, 0x48, 0x8B, 0x4C, 0x24, 0x30, 0xC5, 0xFC, 0x28, 0x00, 0xC5, 0xFC, 0x28, 0x09, 0xC4, 0xC1, 0x7C, 0x11, 0x01, 0xC4, 0xC1, 0x7C, 0x11, 0x49, 0x20, 0xC5, 0xF8, 0x77, 0xC3,
            ];
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + GIVE) as *mut u8, code.len());
            // sub rsp, 38h; the fifth and the sixth on; vzeroupper; call; add rsp, 38h; ret
            let calls = [
                0x48, 0x83, 0xEC, 0x38, 0x48, 0x8B, 0x44, 0x24, 0x60, 0x48, 0x89, 0x44, 0x24, 0x20, 0x48, 0x8B, 0x44, 0x24, 0x68, 0x48, 0x89, 0x44, 0x24, 0x28, 0xC5, 0xF8, 0x77, 0xE8, 0xFE, 0x01, 0, 0, 0x48, 0x83, 0xC4,
                0x38, 0xC3,
            ];
            std::ptr::copy_nonoverlapping(calls.as_ptr(), (base + GIVE_CALL - 27) as *mut u8, calls.len());
            let [mixer, groups, sources, slots, holds, voice] = [0x10_0000, 0x11_0000, 0x12_0000, 0x13_0000, 0x14_0000, 0x16_0000].map(|a| base + a);
            for (at, v) in [(MIXER, mixer), (SOURCES, sources), (SLOTS, slots)] {
                put(base + at, v);
            }
            ((base + SOURCE_SIZE) as *mut u32).write_unaligned(0x300);
            ((base + SOURCE_COUNT) as *mut u32).write_unaligned(8);
            ((base + PAD_HAPTICS) as *mut u16).write(2);
            put(mixer + 0x18, groups);
            put(slots + 4 * SLOT_SIZE + 8, holds);
            // Its source: its number, its kind, and the bank and pack, or its own number.
            let says = |id: i16, sort: u8, bank: u32, pack: u16| {
                ((voice + 0x5F8) as *mut i16).write(id);
                let source = sources + 3 * 0x300;
                ((source + 0x36) as *mut u8).write(sort);
                ((source + 0x68) as *mut i16).write(4);
                ((source + 0x60) as *mut u32).write(bank);
                ((slots + 4 * SLOT_SIZE + 0xA8) as *mut u32).write(bank);
                ((holds + 0x2E) as *mut u16).write(pack);
            };
            let _one = super::super::tests::one();
            BASE.store(base, Relaxed);
            super::super::LISTENS.store(true, Relaxed);
            assert_eq!(hook(base), Ok(true));
            let gave = |group: usize| {
                let (mut now, mut was) = (Strengths([0.5; 16]), Strengths([0.25; 16]));
                (now.0[0], was.0[1]) = (1.0, 2.0);
                let call = std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27);
                call(voice, 2, std::ptr::null(), group, &now.0, &was.0);
                ((group as *const [f32; 3]).read(), ((group + 32) as *const [f32; 3]).read())
            };
            let ours = groups + 2 * 0x820;
            let own = ([1.0, 0.5, 0.5], [0.25, 2.0, 0.25]);
            let at = |s: f32| ([s, 0.5 * s, 0.5], [0.25 * s, 2.0 * s, 0.25]);
            let mut strengths = [1.0; KINDS];
            set(strengths);
            says(3, 0, 433, 204);
            assert_eq!(gave(ours), own, "all as the title has them");
            for (k, s) in strengths.iter_mut().enumerate() {
                *s = 0.125 * k as f32;
            }
            set(strengths);
            let of = |k: Kind| at(0.125 * f32::from(k as u8));
            for (id, sort, bank, pack, is) in [
                (3, 0, 433, 204, Shots),
                (3, 0, 45, 204, Road),
                (3, 0, 35, 204, Steps),
                // Another weapon's and another car's, not in the recording.
                (3, 0, 5000, 217, Shots),
                (3, 0, 70_000, 215, Engines),
                (3, 0, 5000, 204, Other),
                (3, 3, 0, 0, Engines),
                (3, 4, 0x328D_33CF, 0, Crashes),
                (3, 4, 0x1234_5678, 0, Other),
                (3, 7, 433, 217, Other),
                (-1, 0, 433, 204, Other),
                (8, 0, 433, 204, Other),
            ] {
                says(id, sort, bank, pack);
                assert_eq!((gave(ours), gave(groups)), (of(is), own), "{id} {sort} {bank} {pack}");
            }
            // An engine under a shot, all at 100%: turned down from one frame to the next, in that group only.
            set([1.0; KINDS]);
            order::set(Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), 1);
            let plays = |group: usize, loud: f32| {
                let (sounds, ones) = ([loud; FRAME], Strengths([1.0; 16]));
                std::mem::transmute::<usize, GiveFn>(base + GIVE_CALL - 27)(voice, 2, sounds.as_ptr().cast(), group, &ones.0, &ones.0);
                ((group as *const [f32; 3]).read(), ((group + 32) as *const [f32; 3]).read())
            };
            let mut ends = 1.0;
            for frame in 0..200 {
                says(3, 3, 0, 0);
                let (now, was) = plays(ours, 0.03);
                assert_eq!((now[0], now[1], now[2], was), (now[1], now[0], 1.0, [ends, ends, 1.0]), "{frame}");
                assert_eq!(plays(groups, 0.03), ([1.0; 3], [1.0; 3]));
                ends = now[0];
                assert!(if frame <= 100 { ends == 1.0 } else { ends < 0.6 }, "{frame}: {ends}");
                if frame >= 100 {
                    says(3, 0, 433, 204);
                    assert_eq!(plays(ours, -0.1), ([1.0; 3], [1.0; 3]), "the shot stays");
                }
                order::frame();
            }
            assert!((0.119..0.121).contains(&ends), "{ends}");
            order::set(None, 1);
            (0..200).for_each(|_| order::frame());
            assert!(!order::works());
            set(strengths);
            // Nothing of it plays: as the title has it.
            super::super::LISTENS.store(false, Relaxed);
            says(3, 0, 433, 204);
            assert_eq!(gave(ours), own);
            assert!(crate::loader::undo());
            assert_eq!((peek::<[u8; 5]>(base + GIVE_CALL), gave(ours)), (Some([0xE8, 0xFE, 0x01, 0, 0]), own));
            // Another mod's call there: ours goes on to it. Other code: nothing is changed.
            const THEIRS: usize = 0x4DB_FFF8;
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + THEIRS) as *mut u8, code.len());
            ((base + GIVE_CALL + 1) as *mut i32).write_unaligned(THEIRS as i32 - (GIVE_CALL as i32 + 5));
            super::super::LISTENS.store(true, Relaxed);
            assert_eq!((hook(base), gave(ours)), (Ok(false), of(Shots)));
            assert!(crate::loader::undo());
            assert_eq!(gave(ours), own);
            ((base + GIVE_CALL - 1) as *mut u8).write(0x90);
            assert!(hook(base).is_err());
            super::super::LISTENS.store(false, Relaxed);
            BASE.store(0, Relaxed);
            set([1.0; KINDS]);
            VirtualFree(base as *mut c_void, 0, MEM_RELEASE);
        }
    }
}
