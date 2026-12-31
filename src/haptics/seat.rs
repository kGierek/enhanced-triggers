//! Haptics of getting into and out of a vehicle. Only the door is kept. The title's haptics for the player's own
//! movement (climbing over the seats, sitting down, clothes) have a strength of their own (`haptics_seat`), at which
//! 100% is the level in the title's mix.
//!
//! All of these sounds are in one bank of the title with about 2400 waveforms, different ones for each type of vehicle,
//! so they are not listed here. They are told apart by the ratio of their level in the mix for the controller to that
//! in the title's effects (measured on 99 sounds of the bank):
//!
//! - The door, its handle and its lock are sent to the controller by a general rule of the title, at about a third of
//!   the level in the effects (0.25 to 0.46).
//! - The player's movement has haptics of its own, with 0.66 to 3 times the level in the effects: clothes, a swish of
//!   0.3 s before the door closes, and what follows it.
//! - Five low thumps exist only for the controller: the seat as the player sits down, also that of a motorcycle.
//!
//! The ratio depends neither on the loudness of a sound nor on its distance.
//!
//! The level in the effects is only known once the title has mixed them, before or after the group for the controller.
//! A waveform that occurs for the first time is therefore unchanged for one frame of the mixer (5 ms) before it is
//! classified.
//!
//! Clothes also have a bank of their own, which exists only for the controller. The title uses it when the player draws
//! a gun as well, so it counts only shortly after a sound of a vehicle's door, and while the player gets in: pulling out
//! the driver takes several seconds, with a rustle for each movement. The blows and the fall have other banks.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::heard::{SOURCES, What};
use super::{FRAME, RING, listen, measure};
use crate::ride::Kind;

/// Sound bank of vehicle doors, with everything that belongs to getting in and out; and the bank of clothes.
const DOORS: u32 = 40;
const CLOTHES: u32 = 488;
/// The waveforms of the first bank that are those of a gearbox, with up to 1.4 in the mix for the controller: a new gear that engages, and three kinds
/// of vehicles. While driving, none of them is felt.
const GEARS: [u16; 23] = [
    830, 1167, 1897, 2268, //
    438, 1879, 2306, //
    208, 513, 913, 1186, 1622, 1891, 2309, 2325, //
    99, 314, 607, 831, 1276, 1693, 1720, 2293,
];
/// Highest ratio of the level for the controller to that in the effects, all channels combined, at which a sound is the
/// door.
const DOOR: f32 = 0.55;
/// Time after a sound of a vehicle's door during which clothes count (samples). The longest delay measured is 2.1 s.
const AFTER: u64 = 5 * 48_000 / 2;
/// The same after the last frame in which the player was getting in ([`enters`]): the driver may still be falling.
const LATER: u64 = 48_000;
/// Time after getting in or out (samples). In an aircraft or a boat only sounds within this time count as the player's
/// movement: later ones are creaks, landing gear or planks. Sounds within this time after leaving one do not count.
const JUST: u64 = 3 * 48_000;
/// Speed (m/s) below which a vehicle with wheels counts as stationary, so that the player may be about to get out.
const STANDS: f32 = 1.5;

/// Classification of a sound: not known yet, the door, or the player's movement.
const UNKNOWN: u8 = 0;
const THE_DOOR: u8 = 1;
const MOVEMENT: u8 = 2;

/// A voice of the title in its group for the controller. Used only on the mixer thread.
struct Voice {
    /// Bank and waveform; and the last frame of the mixer that contained the voice (position in the ring / [`FRAME`],
    /// from 1 on).
    plays: AtomicU64,
    last: AtomicU64,
    /// Its level in that frame, both channels combined.
    strong: AtomicU32,
    is: AtomicU8,
    /// Whether the player may have been getting in or out when it began ([`moves`]).
    counts: AtomicBool,
    /// Its gain at the end and at the start of that frame.
    by: [AtomicU32; 2],
}
static VOICES: [Voice; SOURCES] = [const {
    Voice {
        plays: AtomicU64::new(0), last: AtomicU64::new(0), strong: AtomicU32::new(0), is: AtomicU8::new(UNKNOWN), counts: AtomicBool::new(false),
        by: [const { AtomicU32::new(0) }; 2],
    }
}; SOURCES];
/// Position in the ring (samples) up to which a voice waits to be classified. The title's other groups are examined
/// only until then.
static ASKS: AtomicU64 = AtomicU64::new(0);
/// One bit per waveform: it was classified as the player's movement the last time. From then on it has the configured
/// strength from its start.
static WAVES: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
/// Position in the ring at which the last sound of the bank [`DOORS`] began (0: none yet).
static DOOR_AT: AtomicU64 = AtomicU64::new(0);
/// Position in the ring at which the script last reported that the player is getting into a vehicle (0: never).
static ENTERS: AtomicU64 = AtomicU64::new(0);
/// Whether the player is in a vehicle, since when (position in the ring), and whether that vehicle, or the last one,
/// has wheels.
static IN: AtomicBool = AtomicBool::new(false);
static SINCE: AtomicU64 = AtomicU64::new(0);
static WHEELS: AtomicBool = AtomicBool::new(true);

fn get(of: &AtomicU32) -> f32 {
    f32::from_bits(of.load(Relaxed))
}

fn put(to: &AtomicU32, x: f32) {
    to.store(x.to_bits(), Relaxed);
}

/// Level of all channels combined.
fn together(gains: &[f32]) -> f32 {
    gains.iter().map(|g| g * g).sum::<f32>().sqrt()
}

fn plays(bank: u32, wave: u32) -> u64 {
    u64::from(bank) << 32 | u64::from(wave)
}

/// Whether this waveform was classified as the player's movement the last time.
fn was_movement(wave: u32) -> bool {
    let n = wave as u16;
    WAVES.get(usize::from(n / 64)).is_some_and(|w| w.load(Relaxed) >> (n % 64) & 1 != 0)
}

/// Classifies a voice; `heard`: its level in the effects.
fn known(of: &Voice, wave: u32, heard: f32) {
    let strong = get(&of.strong);
    let movement = strong > DOOR * heard;
    of.is.store(if movement { MOVEMENT } else { THE_DOOR }, Relaxed);
    let n = wave as u16;
    if let Some(w) = WAVES.get(usize::from(n / 64)) {
        let bit = 1 << (n % 64);
        w.store(if movement { w.load(Relaxed) | bit } else { w.load(Relaxed) & !bit }, Relaxed);
    }
    tell(n, strong, heard);
}

/// Whether the player may be getting in or out at the position `at` of the ring. In a vehicle: shortly after getting
/// in, and while a vehicle with wheels is stationary. On foot: always, except shortly after leaving an aircraft or a
/// boat.
fn moves(at: u64) -> bool {
    let (just, wheels) = (at.saturating_sub(SINCE.load(Relaxed)) < JUST, WHEELS.load(Relaxed));
    if IN.load(Relaxed) { just || wheels && crate::ride::speed().is_none_or(|s| s < STANDS) } else { wheels || !just }
}

/// Called by the script in each frame in which the player is on the way into a vehicle.
pub(crate) fn enters() {
    ENTERS.store(RING.got().max(1), Relaxed);
}

/// Called on the mixer thread, once per frame; `at`: position in the ring.
pub(super) fn frame(at: u64) {
    let drives = crate::title::driving();
    if IN.swap(drives, Relaxed) != drives {
        SINCE.store(at, Relaxed);
        if drives {
            WHEELS.store(true, Relaxed);
        }
    }
    if drives && let Some(kind) = crate::ride::kind() {
        WHEELS.store(!matches!(kind, Kind::Plane | Kind::Helicopter | Kind::Boat), Relaxed);
    }
}

/// Whether this is a sound of a gearbox.
fn is_gear(what: What, wave: u32) -> bool {
    what == What::Bank(DOORS) && GEARS.contains(&(wave as u16))
}

/// Called by kinds.rs on the mixer thread for each voice in the group for the controller. Returns the gain at the end
/// and at the start of this frame. `gains`: level of the voice in the title's mix, left and right.
pub(super) fn share(id: u16, what: What, wave: u32, gains: [f32; 2]) -> [f32; 2] {
    match what {
        _ if super::wheels::drives() && is_gear(what, wave) => [0.0; 2],
        What::Bank(bank @ (DOORS | CLOTHES)) => match crate::settings::haptics_seat() {
            1.0 => [1.0; 2],
            share => step(id, bank, wave, gains, share, RING.got()),
        },
        _ => [1.0; 2],
    }
}

fn step(id: u16, bank: u32, wave: u32, gains: [f32; 2], share: f32, at: u64) -> [f32; 2] {
    let Some(of) = VOICES.get(usize::from(id)) else { return [1.0; 2] };
    let (frame, strong) = (at / FRAME as u64 + 1, together(&gains));
    let last = of.last.swap(frame, Relaxed);
    let goes_on = of.plays.swap(plays(bank, wave), Relaxed) == plays(bank, wave) && last + 1 >= frame && last <= frame;
    if goes_on && last == frame {
        // The second channel of the same sound, which is a voice of its own.
        put(&of.strong, get(&of.strong).max(strong));
        return of.by.each_ref().map(get);
    }
    if !goes_on {
        let lately = |since: &AtomicU64, long: u64| Some(since.load(Relaxed)).is_some_and(|since| since != 0 && at.saturating_sub(since) < long);
        of.counts.store(moves(at) && (bank == DOORS || lately(&DOOR_AT, AFTER) || lately(&ENTERS, LATER)), Relaxed);
        of.is.store(if bank == CLOTHES { MOVEMENT } else { UNKNOWN }, Relaxed);
        if bank == DOORS {
            DOOR_AT.store(at.max(1), Relaxed);
        }
    } else if of.is.load(Relaxed) == UNKNOWN && get(&of.strong) > 0.0 {
        // The title has mixed its effects since then, and the voice was not among them.
        known(of, wave, 0.0);
    }
    put(&of.strong, strong);
    let movement = match of.is.load(Relaxed) {
        UNKNOWN => {
            ASKS.store(at + 2 * FRAME as u64, Relaxed);
            was_movement(wave)
        }
        is => is == MOVEMENT,
    };
    let to = if movement && of.counts.load(Relaxed) { share } else { 1.0 };
    let from = if goes_on { get(&of.by[0]) } else { to };
    put(&of.by[0], to);
    put(&of.by[1], from);
    [to, from]
}

/// Called by kinds.rs on the mixer thread for each voice in every other group. `source`: id of the voice, its sound and
/// its waveform. The other parameters are those of the title's call: number of channels, group, and level per channel
/// at the end and at the start of this frame.
///
/// # Safety
///
/// The pointers are those of the title's call, which uses them itself afterwards.
#[inline]
pub(super) unsafe fn gives(source: impl FnOnce() -> Option<(u16, What, u32)>, channels: u32, group: usize, now: *const [f32; 16], was: *const [f32; 16]) {
    let at = RING.got();
    if at >= ASKS.load(Relaxed) {
        return;
    }
    let Some((id, What::Bank(DOORS), wave)) = source() else { return };
    // SAFETY: guaranteed by the caller.
    unsafe {
        if listen::part(group) == listen::Part::Effects {
            let gains = |of: *const [f32; 16]| together(&(&*of)[..(channels as usize).min(16)]);
            hears(id, wave, || gains(now), || gains(was), at);
        }
    }
}

/// A voice in the effects; `now`, `was`: its level at the end and at the start of this frame.
fn hears(id: u16, wave: u32, now: impl FnOnce() -> f32, was: impl FnOnce() -> f32, at: u64) {
    let Some(of) = VOICES.get(usize::from(id)) else { return };
    if of.is.load(Relaxed) != UNKNOWN || of.plays.load(Relaxed) != plays(DOORS, wave) || get(&of.strong) <= 0.0 {
        return;
    }
    // Both levels have to be from the same moment. If the group for the controller was mixed before in this frame, that
    // is the end of the frame; if it was mixed in the previous frame, it is the start of this one.
    let heard = match (at / FRAME as u64 + 1).checked_sub(of.last.load(Relaxed)) {
        Some(0) => now(),
        Some(1) => was(),
        _ => return,
    };
    known(of, wave, heard);
}

/// Statistics for [`told`]: for the door and for the player's movement the number of sounds, and the lowest and the
/// highest ratio of the level for the controller to that in the effects (`f32` bits, which have the same order for
/// positive values); and the number of sounds that exist only for the controller.
static TOLD: [[AtomicU32; 3]; 2] = [const { [AtomicU32::new(0), AtomicU32::new(u32::MAX), AtomicU32::new(0)] }; 2];
static ALONE: AtomicU32 = AtomicU32::new(0);
/// Diagnostic builds: the last sounds by their waveforms, each with that ratio (0: only for the controller).
static LATEST: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
static MANY: AtomicU32 = AtomicU32::new(0);

fn tell(wave: u16, strong: f32, heard: f32) {
    let beside = if heard > 0.0 { strong / heard } else { 0.0 };
    if measure::ON {
        let n = MANY.fetch_add(1, Relaxed) as usize;
        LATEST[n % LATEST.len()].store(1 << 63 | u64::from(wave) << 32 | u64::from(beside.to_bits()), Relaxed);
    }
    if heard <= 0.0 {
        ALONE.fetch_add(1, Relaxed);
        return;
    }
    let [many, least, most] = &TOLD[usize::from(strong > DOOR * heard)];
    many.fetch_add(1, Relaxed);
    least.fetch_min(beside.to_bits(), Relaxed);
    most.fetch_max(beside.to_bits(), Relaxed);
}

/// Summary of the sounds since the last call. None: there were none.
pub(super) fn told() -> Option<String> {
    let each = TOLD.each_ref().map(|[many, least, most]| (many.swap(0, Relaxed), [least.swap(u32::MAX, Relaxed), most.swap(0, Relaxed)].map(f32::from_bits)));
    let (alone, share) = (ALONE.swap(0, Relaxed), crate::settings::haptics_seat());
    let [door, movement] = each.map(|(many, [least, most])| if many == 0 { "0x".into() } else { format!("{many}x ({least:.2} to {most:.2} of the effects)") });
    if each.iter().all(|e| e.0 == 0) && alone == 0 {
        return None;
    }
    MANY.store(0, Relaxed);
    let waves = LATEST.iter().map(|l| l.swap(0, Relaxed)).filter(|l| *l != 0).map(|l| format!(" {} {:.2}", (l >> 32) as u16, f32::from_bits(l as u32)));
    let waves: String = waves.collect::<Vec<_>>().join(",");
    Some(format!("getting in and out: the door {door}, the body {movement} and {alone}x the pad's alone, at {:.0}%{}{waves}", 100.0 * share, if waves.is_empty() { "" } else { "; waves:" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: u64 = FRAME as u64;
    /// The first of the voice ids that are used only in this module.
    const ID: u16 = 3500;

    /// Gain of a voice at the end and at the start of each of its first `frames` frames. `pad`, `effects`: its level in
    /// the two groups (0: not in that group); `first`: the effects are mixed before the group for the controller.
    fn goes(id: u16, bank: u32, wave: u32, [pad, effects]: [f32; 2], first: bool, share: f32, at: u64, frames: u64) -> Vec<[f32; 2]> {
        let other = |at| if effects > 0.0 { hears(id, wave, || effects, || effects, at) };
        let each = (0..frames).map(|n| {
            let at = at + n * STEP;
            if first {
                other(at);
            }
            let by = step(id, bank, wave, [pad * 0.707; 2], share, at);
            if !first {
                other(at);
            }
            by
        });
        each.collect()
    }

    fn stands() {
        crate::title::drives(false);
        IN.store(false, Relaxed);
        SINCE.store(0, Relaxed);
        DOOR_AT.store(0, Relaxed);
        ENTERS.store(0, Relaxed);
        WHEELS.store(true, Relaxed);
    }

    /// With measured levels: the door as it closes, the swish before it, the seat.
    #[test]
    fn the_door_is_kept_and_the_movement_is_attenuated() {
        let _one = super::super::tests::one();
        stands();
        for (n, first) in [(0, true), (1, false)] {
            let at = 1_000_000 * STEP + u64::from(n) * 100_000 * STEP;
            let (id, waves) = (ID + n, 2000 + 10 * u32::from(n));
            assert!(goes(id, DOORS, waves, [0.105, 0.32], first, 0.0, at, 40).iter().all(|by| *by == [1.0; 2]), "the door, unchanged");
            // The waveform is not known yet: it fades out during the second frame, and the next time it is silent from
            // its start.
            let swish = goes(id, DOORS, waves + 1, [0.30, 0.15], first, 0.0, at + 100 * STEP, 30);
            assert!(swish[0] == [1.0; 2] && swish[1] == [0.0, 1.0] && swish[2..].iter().all(|by| *by == [0.0; 2]), "{first}: {swish:?}");
            assert!(goes(id, DOORS, waves + 1, [0.30, 0.15], first, 0.0, at + 200 * STEP, 30).iter().all(|by| *by == [0.0; 2]));
            // The seat as the player sits down: only for the controller.
            let seat = goes(id, DOORS, waves + 2, [0.10, 0.0], first, 0.0, at + 300 * STEP, 30);
            assert!(seat[0] == [1.0; 2] && seat[1] == [0.0, 1.0] && seat[2..].iter().all(|by| *by == [0.0; 2]), "{first}: {seat:?}");
            assert!(goes(id, DOORS, waves + 2, [0.10, 0.0], first, 0.0, at + 400 * STEP, 30).iter().all(|by| *by == [0.0; 2]));
            // The same waveform for another ped, with the ratio of the general rule: it is kept, except for its first
            // frame.
            let other = goes(id, DOORS, waves + 1, [0.006, 0.02], first, 0.0, at + 500 * STEP, 30);
            assert!(other[1] == [1.0, 0.0] && other[2..].iter().all(|by| *by == [1.0; 2]), "{first}: {other:?}");
            // At 50%.
            let half = goes(id, DOORS, waves + 3, [0.30, 0.15], first, 0.5, at + 600 * STEP, 30);
            assert!(half[1] == [0.5, 1.0] && half[29] == [0.5; 2]);
        }
    }

    /// The title's sound of an engaging gear is muted in a vehicle; the other sounds of the bank are not, and none of them on foot.
    #[test]
    fn a_gear_is_no_door() {
        let _one = super::super::tests::one();
        stands();
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        let of = |wave: u32| share(ID + 40, What::Bank(DOORS), wave, [0.12, 0.12]);
        super::super::wheels::drives_in_tests(true);
        assert_eq!([830, 1167, 1897, 2268].map(of), [[0.0; 2]; 4]);
        assert!([1950, 1272, 2000].map(of).iter().all(|by| *by != [0.0; 2]) && share(ID + 41, What::Bank(704), 830, [0.1; 2]) == [1.0; 2]);
        super::super::wheels::drives_in_tests(false);
        assert!(of(830) != [0.0; 2]);
    }

    /// A sound that starts with silence is classified as soon as it has a level.
    #[test]
    fn what_is_silent_at_first_is_waited_for() {
        let _one = super::super::tests::one();
        stands();
        let at = 3_000_000 * STEP;
        for n in 0..4 {
            assert_eq!(step(ID + 5, DOORS, 2100, [0.0; 2], 0.0, at + n * STEP), [1.0; 2]);
            hears(ID + 5, 2100, || 0.0, || 0.0, at + n * STEP);
        }
        assert_eq!(step(ID + 5, DOORS, 2100, [0.05; 2], 0.0, at + 4 * STEP), [1.0; 2]);
        hears(ID + 5, 2100, || 0.21, || 0.0, at + 4 * STEP);
        assert_eq!(step(ID + 5, DOORS, 2100, [0.05; 2], 0.0, at + 5 * STEP), [1.0; 2], "the door");
        // Both channels are voices with the same id: they have the same gain.
        assert_eq!([step(ID + 6, DOORS, 2101, [0.2, 0.0], 0.0, at), step(ID + 6, DOORS, 2101, [0.0, 0.2], 0.0, at)], [[1.0; 2]; 2]);
        hears(ID + 6, 2101, || 0.1, || 0.1, at);
        assert_eq!([(); 2].map(|_| step(ID + 6, DOORS, 2101, [0.2, 0.0], 0.0, at + STEP)), [[0.0, 1.0]; 2]);
    }

    /// Clothes are removed only while the player gets in or out, shortly after a sound of a door. When a gun is drawn
    /// they are unchanged.
    #[test]
    fn clothes_count_after_a_door_only() {
        let _one = super::super::tests::one();
        stands();
        let at = 5_000_000 * STEP;
        assert!(goes(ID + 7, CLOTHES, 64, [0.5, 0.0], true, 0.0, at, 20).iter().all(|by| *by == [1.0; 2]));
        goes(ID + 8, DOORS, 2200, [0.05, 0.15], true, 0.0, at + 30 * STEP, 10);
        assert!(goes(ID + 7, CLOTHES, 64, [0.5, 0.0], true, 0.0, at + 130 * STEP, 20).iter().all(|by| *by == [0.0; 2]));
        assert!(goes(ID + 7, CLOTHES, 64, [0.5, 0.0], true, 0.0, at + 600 * STEP, 20).iter().all(|by| *by == [1.0; 2]), "three seconds later");
        // The driver is pulled out, long after the sound of the door.
        ENTERS.store(at + 900 * STEP, Relaxed);
        assert!(goes(ID + 7, CLOTHES, 65, [0.5, 0.0], true, 0.0, at + 960 * STEP, 20).iter().all(|by| *by == [0.0; 2]));
        assert!(goes(ID + 7, CLOTHES, 65, [0.5, 0.0], true, 0.0, at + 1200 * STEP, 20).iter().all(|by| *by == [1.0; 2]), "in the vehicle, or away from it");
    }

    /// The bank is unchanged while the player drives, and in an aircraft or a boat except shortly after getting in.
    #[test]
    fn nothing_is_taken_from_a_flight() {
        let _one = super::super::tests::one();
        let gone = |at: u64, n: u32| goes(ID + 9, DOORS, 2300 + n, [0.30, 0.15], true, 0.0, at, 4)[3] == [0.0; 2];
        let mut at = 7_000_000 * STEP;
        let mut n = 0;
        let mut later = |seconds: f32| { at += (48_000.0 * seconds) as u64 / STEP * STEP; n += 1; (at, n) };
        stands();
        let (t, i) = later(10.0);
        assert!(gone(t, i), "on foot");
        // A car: shortly after getting in, and while it is stationary, but not while it drives.
        crate::title::drives(true);
        crate::ride::as_if_at(20.0);
        crate::ride::as_if_in(Some(Kind::Other));
        let (t, i) = later(1.0);
        frame(t);
        assert!(gone(t + STEP, i), "just in");
        let (t, i) = later(4.0);
        assert!(!gone(t, i), "the player drives");
        crate::ride::as_if_at(0.2);
        let (t, i) = later(1.0);
        assert!(gone(t, i), "it stands");
        // A plane: only shortly after getting in. The sounds of leaving it are unchanged as well.
        crate::title::drives(false);
        frame(t + 10 * STEP);
        crate::title::drives(true);
        frame(t + 20 * STEP);
        crate::ride::as_if_in(Some(Kind::Plane));
        frame(t + 21 * STEP);
        let (t, i) = later(1.0);
        assert!(gone(t, i), "just in");
        let (t, i) = later(4.0);
        assert!(!gone(t, i), "its gear, its door");
        crate::title::drives(false);
        crate::ride::as_if_in(None);
        frame(t + 10 * STEP);
        let (t, i) = later(1.0);
        assert!(!gone(t, i), "just out");
        let (t, i) = later(4.0);
        assert!(gone(t, i), "the next one");
        crate::ride::as_if_at(f32::NAN);
        stands();
    }

    /// At 100% no sound is examined.
    #[test]
    fn at_all_of_it_nothing_is_done() {
        let _one = super::super::tests::one();
        let asks = ASKS.load(Relaxed);
        crate::settings::read_for_tests("haptics_seat = 100%");
        assert_eq!(crate::settings::haptics_seat(), 1.0);
        for bank in [DOORS, CLOTHES, 433] {
            assert_eq!(share(ID + 10, What::Bank(bank), 2400, [0.3; 2]), [1.0; 2]);
        }
        assert_eq!((ASKS.load(Relaxed), VOICES[usize::from(ID) + 10].last.load(Relaxed)), (asks, 0));
        crate::settings::to_default(crate::settings::HAPTICS_SEAT);
        assert_eq!(crate::settings::haptics_seat(), 0.0, "none at this setting");
    }
}
