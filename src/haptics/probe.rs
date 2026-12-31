//! Diagnostic builds only: identifies the title's sounds. When a state reported by the title changes, the change is
//! written to the log, and for some seconds also every sound that begins in any of the title's mix groups except
//! speech, music and radio, with its time after the change. The sound that occurs after each such change, and at no
//! other time, belongs to it. Used for the phone (src/phone.rs), for binoculars and cameras (src/looks.rs), for the
//! switches, lids, windows and the roof of a vehicle (src/fittings.rs), and for animals (src/animals.rs).
//!
//! Also logs the first occurrences of each controller sound that is not known yet, with the item in hand at that time.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::RING;
use super::heard::{self, What};
use super::listen::{Begun, Part, Tap};
use super::measure::ON;

/// Duration of the logging after a change.
const LISTENS: Duration = Duration::from_secs(8);
/// Maximum number of lines per bank after each change. A passing crowd produces a thousand sounds in ten seconds, most
/// of them from a few banks; with this limit, at most 350 are logged.
const OF_EACH: u32 = 8;
/// Age at which a sound is logged (frames of the ring, 0.2 s). By then its peak level is known.
const LATER: u64 = 9600;
/// Level below which a sound is inaudible; it is not logged.
const FAINT: f32 = 0.002;

/// One observation, started by a change.
struct Time {
    sounds: Tap,
    /// Time of the last change, by the system clock and by the ring's frame counter; and the sounds that are still to
    /// be logged.
    at: Instant,
    ring: u64,
    waits: Vec<Begun>,
    lines: u32,
    /// Number of occurrences of each sound since then.
    told: Vec<(What, u32)>,
}

pub(crate) struct Probe {
    /// Name in the log; maximum number of observations; and maximum number of lines per observation.
    of: &'static str,
    many: u32,
    most: u32,
    is: [u32; 2],
    times: u32,
    now: Option<Time>,
}

impl Probe {
    const fn new(of: &'static str, many: u32, most: u32) -> Self {
        Self { of, many, most, is: [0; 2], times: 0, now: None }
    }

    /// Processes one frame. `is`: the state and the item as currently reported by the title. Returns the lines for the
    /// log.
    fn step(&mut self, is: [u32; 2], at: Instant) -> Vec<String> {
        let (was, mut says) = (std::mem::replace(&mut self.is, is), vec![]);
        if was != is {
            if self.now.is_none() && self.times < self.many {
                self.times += 1;
                self.now = Some(Time { sounds: Tap::all(), at, ring: RING.got(), waits: vec![], lines: 0, told: vec![] });
            }
            if let Some(now) = &mut self.now {
                says.push(format!("{}, time {} of {}: state {:08X} after {:08X}, thing {:08X}, {} ms after the last change", self.of, self.times, self.many, is[0], was[0], is[1], at.duration_since(now.at).as_millis()));
                (now.at, now.ring) = (at, RING.got());
                now.told.clear();
            }
        }
        let Some(now) = &mut self.now else { return says };
        let over = at.duration_since(now.at) >= LISTENS;
        now.waits.extend(now.sounds.by_ref().filter(|b| !b.already && !matches!(b.group.part(), Part::Speech | Part::Music | Part::Radio)));
        let (got, ring, lines, told, of, most) = (RING.got(), now.ring, &mut now.lines, &mut now.told, self.of, self.most);
        now.waits.retain(|b| {
            if !over && got.saturating_sub(b.at) < LATER {
                return true;
            }
            if b.loud() < FAINT || *lines >= most {
                return false;
            }
            let nth = match told.iter_mut().find(|t| t.0 == b.what) {
                Some(t) => { t.1 += 1; t.1 }
                None => { told.push((b.what, 1)); 1 }
            };
            if nth <= OF_EACH {
                *lines += 1;
                says.push(format!("{of}: {:+} ms: {b}", (b.at as i64 - ring as i64) / 48));
                if *lines == most {
                    says.push(format!("{of}: no more lines for this time"));
                }
            }
            false
        });
        if over {
            self.now = None;
        }
        says
    }
}

/// Called by src/phone.rs every frame: the state of the player's phone, and the phone sound that is currently playing
/// (0: none).
pub(crate) fn phone(is: [u32; 2]) {
    static PROBE: Mutex<Probe> = Mutex::new(Probe::new("phone", 6, 50));
    if ON && super::plays() {
        for line in PROBE.lock().unwrap_or_else(|e| e.into_inner()).step(is, Instant::now()) {
            tracing::info!("{line}");
        }
    }
}

/// Called by src/looks.rs every frame while binoculars or a camera are in hand or in use: the state (bit 0: in hand,
/// bit 1: in use, bit 2: aiming, from bit 4 on: number of zoom movements), and the item in hand.
pub(crate) fn looks(is: [u32; 2]) {
    static PROBE: Mutex<Probe> = Mutex::new(Probe::new("binoculars", 5, 100));
    if ON && super::plays() {
        for line in PROBE.lock().unwrap_or_else(|e| e.into_inner()).step(is, Instant::now()) {
            tracing::info!("{line}");
        }
    }
}

/// Called by src/fittings.rs every frame: total number of times that a switch, a lid, a window or the roof of the
/// vehicle was operated.
pub(crate) fn vehicle(times: u32) {
    static PROBE: Mutex<Probe> = Mutex::new(Probe::new("vehicle", 10, 90));
    if ON && super::plays() {
        for line in PROBE.lock().unwrap_or_else(|e| e.into_inner()).step([times, 0], Instant::now()) {
            tracing::info!("{line}");
        }
    }
}

/// Called by src/animals.rs every frame: name hash of the title's interaction state, and the detected action (0: none).
pub(crate) fn animals(is: [u32; 2]) {
    static PROBE: Mutex<Probe> = Mutex::new(Probe::new("animals", 8, 70));
    if ON && super::plays() {
        for line in PROBE.lock().unwrap_or_else(|e| e.into_inner()).step(is, Instant::now()) {
            tracing::info!("{line}");
        }
    }
}

/// Called from src/breakin.rs every frame: the number of events at a lock, a safe or a meter so far, and the kind of the last one.
pub(crate) fn breakin(is: [u32; 2]) {
    static PROBE: Mutex<Probe> = Mutex::new(Probe::new("breakin", 12, 120));
    if ON && super::plays() {
        for line in PROBE.lock().unwrap_or_else(|e| e.into_inner()).step(is, Instant::now()) {
            tracing::info!("{line}");
        }
    }
}

/// Maximum number of lines per unknown sound, and maximum number of unknown sounds.
const FIRST: u32 = 3;
const UNKNOWN: usize = 60;

/// Called by clicks.rs on the audio thread when a controller sound begins. The sound is logged if level.rs has no entry
/// for it.
pub(super) fn unknown(b: &heard::Begun) {
    static SAID: Mutex<Vec<(What, u32)>> = Mutex::new(Vec::new());
    if ON && let Some(line) = says(b, &mut SAID.lock().unwrap_or_else(|e| e.into_inner())) {
        tracing::info!("{line}");
    }
}

fn says(b: &heard::Begun, said: &mut Vec<(What, u32)>) -> Option<String> {
    if super::level::known(b.what) {
        return None;
    }
    let many = said.len();
    match said.iter_mut().find(|s| s.0 == b.what) {
        Some(s) if s.1 < FIRST => s.1 += 1,
        None if many < UNKNOWN => said.push((b.what, 1)),
        _ => return None,
    }
    let loud = b.loud().into_iter().fold(0.0, f32::max);
    let what = match b.what {
        What::Bank(bank) => format!("bank {bank} no {}", b.wave),
        What::Piece(piece) => format!("piece {piece:08X}"),
        What::Made => "made".into(),
    };
    Some(format!("not known yet: {what}, {loud:.4} at first, at {:.0} Hz, with {:08X} in the hand{}", b.hz, crate::title::gun().0, if crate::title::driving() { ", in a vehicle" } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME, listen};
    use super::*;

    /// One frame of the title's mixer with the given voices: source, sound and level.
    fn mixes(voices: &[(u16, What, f32)]) {
        for &(id, what, loud) in voices {
            // The number of the name "SFX Mix", at its offset in a mix group.
            let mut group = vec![0u32; 0x820 / 4];
            group[0x810 / 4] = 0x8047_4388;
            let (samples, gains) = ([loud; FRAME], [1.0; 16]);
            // SAFETY: the pointers refer to the buffers above.
            unsafe { listen::gives(|| Some((id, what, 0)), 2, samples.as_ptr().cast(), group.as_ptr() as usize, &gains) };
        }
        RING.push(&[0.0; FRAME], &[0.0; FRAME]);
        listen::frame();
    }

    /// Limits in this test: number of observations, and lines per observation.
    const TIMES: u32 = 12;
    const LINES: u32 = 400;

    #[test]
    fn an_unknown_sound_is_logged_the_first_times() {
        let _one = super::super::tests::one();
        let (mut heard, mut said) = (heard::Reader::new(), vec![]);
        let mut one = |what: What, n: u64| {
            heard::plays(3310, what, 7, [0.02, 0.01], n * 10 * FRAME as u64, || (super::super::kinds::Kind::Other, 900.0));
            says(&heard.next().unwrap(), &mut said)
        };
        let line = one(What::Bank(6001), 1);
        assert_eq!(line.as_deref(), Some("not known yet: bank 6001 no 7, 0.0200 at first, at 900 Hz, with 00000000 in the hand"));
        assert!(one(What::Bank(433), 2).is_none() && one(What::Bank(1486), 3).is_none(), "those have a row");
        assert_eq!((4..9).filter_map(|n| one(What::Bank(6001), n)).count(), FIRST as usize - 1);
        assert_eq!((0..100).filter_map(|n| one(What::Piece(n), 20 + u64::from(n))).count(), UNKNOWN - 1);
    }

    #[test]
    fn each_change_is_logged_with_the_sounds_after_it() {
        let _one = super::super::tests::one();
        super::super::now_is(super::super::Is::Plays);
        let (mut probe, t0) = (Probe::new("item", TIMES, LINES), Instant::now());
        let after = |ms: u64| t0 + Duration::from_millis(ms);
        let (steps, flick) = (What::Bank(35), What::Bank(777));
        mixes(&[(3300, steps, 0.5)]);
        assert!(probe.step([0, 0], t0).is_empty() && probe.now.is_none(), "no item in the hand: no observation");
        // An item is taken in hand. Sounds that were already playing are not logged, and new ones only once their level
        // is known.
        let says = probe.step([0x6130_5CC2, 0xABCD], t0);
        assert!(says.len() == 1 && says[0].contains("time 1 of 12: state 61305CC2 after 00000000, thing 0000ABCD"), "{says:?}");
        // A sound that begins in the next frame cannot be distinguished from those that were already playing.
        mixes(&[(3300, steps, 0.5)]);
        for n in 0..60 {
            mixes(&[(3300, steps, 0.5), (3301, flick, if (20..24).contains(&n) { 0.1 } else { 0.0005 })]);
        }
        let says = probe.step([0x6130_5CC2, 0xABCD], after(320));
        assert!(says.len() == 1 && says[0].contains("+5 ms: bank 777 no 0 in SFX Mix, 0.1000"), "as loud as it gets: {says:?}");
        // From here on, times are relative to the second change. A sound below the audible level is not logged.
        let says = probe.step([0x1AF2_1F22, 0xABCD], after(400));
        assert!(says.len() == 1 && says[0].contains("state 1AF21F22 after 61305CC2") && says[0].contains(", 400 ms after"), "{says:?}");
        (0..20).for_each(|_| mixes(&[(3302, What::Piece(9), 0.001)]));
        (0..60).for_each(|_| mixes(&[(3303, What::Piece(10), 0.01)]));
        let says = probe.step([0x1AF2_1F22, 0xABCD], after(900));
        assert!(says.len() == 1 && says[0].contains("+106 ms: piece 0000000A"), "{says:?}");
        // A crowd: the number of lines per sound is limited, and counted again after the next change.
        let own = |says: &[String], what: &str| says.iter().filter(|s| s.contains(what)).count();
        for (n, state) in [(1, 0x1AF2_1F22), (2, 5)] {
            probe.step([state, 0xABCD], after(900 + n));
            (0..20).for_each(|i| mixes(&[(3306, What::Bank(35), 0.1), (3307, What::Piece(100 * n as u32 + i), 0.1)]));
            (0..20).for_each(|_| mixes(&[(3306, What::Bank(36), 0.1)]));
            // A faint sound that plays all the time.
            let hum = (3309, What::Bank(1), 0.0001);
            (0..20).for_each(|_| { mixes(&[hum, (3308, What::Bank(35), 0.1)]); mixes(&[hum]); });
            (0..60).for_each(|_| mixes(&[hum]));
            let says = probe.step([state, 0xABCD], after(950 + n));
            assert_eq!((own(&says, "bank 35 "), own(&says, "bank 36 "), own(&says, "piece")), (OF_EACH as usize, 1, 20), "{says:?}");
        }
        // The observation ends, and the pending sounds are logged.
        mixes(&[(3304, What::Piece(11), 0.01)]);
        assert_eq!((probe.step([5, 0xABCD], after(8950)).len(), probe.now.is_none()), (1, true));
        // The number of observations is limited, and so is the number of lines in each.
        for n in 2..=TIMES + 3 {
            let at = after(20_000 * u64::from(n));
            assert_eq!(probe.step([n, 0], at).len(), usize::from(n <= TIMES), "{n}");
            if n == 2 {
                for i in 0..450u32 {
                    mixes(&[(3305, What::Piece(1000 + i), 0.01)]);
                }
            }
            let all = probe.step([n, 0], at + LISTENS);
            assert!(probe.now.is_none() && all.len() == if n == 2 { LINES as usize + 1 } else { 0 }, "{}", all.len());
        }
        super::super::now_is(super::super::Is::Off);
    }
}
