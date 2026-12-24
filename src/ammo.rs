//! Ammunition for the weapon in hand. The title releases R2 in the same way while a weapon
//! reloads, between a shotgun's shots and when no ammunition is left; only the round count
//! distinguishes these cases. The native counts carried rounds, not loaded ones (from an
//! in-game log: a weapon fires with 0 carried), and another native reports whether the
//! player is reloading.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::trigger::group;
use crate::vh::Api;

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
/// The player fires a round this frame (YFTX04's: 0x32F80E5ECB9E97D7).
const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;
/// When an automatic weapon last fired (ms).
static FIRED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The player is loading (as last read): a speargun's band pulled back.
static LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn loading() -> bool {
    LOADING.load(Relaxed)
}

/// The K17 in hand fires now: a round within the last 250 ms, more than the gap between
/// its rounds even when frames are slow; longer in slow motion.
pub(crate) fn fires(hash: u32) -> bool {
    hash == crate::trigger::K17
        && unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }.saturating_sub(FIRED_AT.load(Relaxed)) < 25_000 / u64::from(crate::pace::now().max(10))
}
const AMMO_TYPE: u64 = 0xCD94_608B_8015_2C74;
const AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;
const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;

/// Nothing carried and nothing being loaded, as last read, and when.
static NOTHING: AtomicBool = AtomicBool::new(false);
static READ_AT: AtomicU64 = AtomicU64::new(0);

/// Whether nothing is carried and nothing is being loaded; `None` when the
/// natives have not told lately (not a gun, or the layer has not got them).
pub(crate) fn nothing_left(at: u64) -> Option<bool> {
    (at.wrapping_sub(READ_AT.load(Relaxed)) < 500).then(|| NOTHING.load(Relaxed))
}

/// The weapons that fire on while R2 is held, and the rounds a second of each at 60 frames a
/// second (YFTX04's list and measurements).
const AUTOMATIC: [(u32, u8); 17] = [
    (0x58A6_DAA2, 15), // Klose K17 MCD
    (0x241C_85A2, 16), // Wortham W-10
    (0x78F7_8BAD, 12), // AdB PD-90
    (0x5EA6_E528, 15), // BZI Vatra
    (0x42A2_194A, 15), // Schlamm DW-9
    (0x817F_229B, 14), // Zhang Wu Type 9
    (0x6231_5124, 4),  // Kozlov KVGA-12
    (0x298D_4E30, 10), // Duke 556
    (0x01B4_2DD9, 10), // Kozlov Hind
    (0x5DD5_E66D, 10), // Kozlov KZ-59
    (0xD20C_3144, 10), // AdB FRA
    (0xB371_B958, 10), // Vom Feuer VF-G1
    (0x9B87_7501, 10), // Vom Feuer VF5
    (0xEDDA_1BF8, 11), // Vom Feuer VF5C
    (0xD188_2243, 10), // AdB M350
    (0xF2FB_85F4, 10), // Goodwin LMG 6
    (0xA13B_CF8E, 10), // the story's assault rifle
];

fn listed(hash: u32) -> Option<u8> {
    AUTOMATIC.iter().find(|w| w.0 == hash).map(|w| w.1)
}

/// The weapon in hand and what its own rounds came to: `hash << 8 | rounds a second`.
static RATE: AtomicU64 = AtomicU64::new(0);

/// How many rounds a second the weapon in hand fires, if it fires on while R2 is held.
pub(crate) fn rate(hash: u32) -> Option<u8> {
    let own = RATE.load(Relaxed);
    if own >> 8 == u64::from(hash) && own as u8 > 0 { Some(own as u8) } else { listed(hash) }
}

/// So many gaps between rounds tell the pace; the last [`GAPS`] count.
const ENOUGH: usize = 6;
const GAPS: usize = 16;
/// No gun fires twice within this (the game's ms): the flag still on sooner is the same round.
const LEAST: u32 = 25;

/// Counts the rounds of the weapon in hand. The game fires a round only on a frame, so fewer frames
/// mean fewer rounds: in an in-game log at 32 frames per second, the Vatra fires 12 rounds per second
/// instead of 15, the Hind 8 instead of 10. The flag is set for one frame per round (as many frames as
/// rounds for each of 17 guns, also by the magazine count). At low frame rates, with a mod that makes the
/// gun compensate for lost time, rounds are fired in several consecutive frames: at 20 frames per second
/// the Vatra's 16 rounds per second fall into four of every five frames (from an in-game log).
#[derive(Default)]
struct Meter {
    weapon: u32,
    /// The flag a frame ago.
    was: bool,
    /// When the last round went (the game's ms), R2 held down since.
    last: Option<u32>,
    gaps: [u32; GAPS],
    n: usize,
    /// Frames since the last round, and in each of the gaps (for the log).
    since: u32,
    frames: [u32; GAPS],
    /// What the gaps come to, and the pace that the buzz has.
    told: Option<f32>,
    rate: Option<u8>,
    /// What the others came to.
    known: Vec<(u32, u8)>,
}

impl Meter {
    /// One frame. The rounds a second once they are known; `timer` is asked only as one goes.
    fn step(&mut self, weapon: u32, shot: bool, held: bool, timer: impl FnOnce() -> u32) -> Option<u8> {
        if weapon != self.weapon {
            let mut known = std::mem::take(&mut self.known);
            known.retain(|k| k.0 != self.weapon);
            known.extend(self.rate.map(|rate| (self.weapon, rate)));
            let rate = known.iter().find(|k| k.0 == weapon).map(|k| k.1).or(listed(weapon));
            *self = Self { weapon, rate, known, ..Self::default() };
        }
        let now = (shot && held).then(timer);
        let another = now.zip(self.last).is_some_and(|(now, last)| now.wrapping_sub(last) >= LEAST);
        let round = shot && (!self.was || another);
        self.was = shot;
        self.since += 1;
        if !held {
            self.last = None;
            // The gaps are whole frames, so what they come to is never quite steady. The buzz
            // changes between two bursts only, and then not for a trifle.
            if let Some(told) = self.told.filter(|told| self.rate.is_some_and(|was| (told - f32::from(was)).abs() > 0.8)) {
                self.rate = Some(told.round() as u8);
            }
        } else if let Some(at) = now.filter(|_| round) {
            // A longer one is a pause: the magazine was empty.
            if let Some(gap) = self.last.map(|last| at.wrapping_sub(last)).filter(|gap| (20..=450).contains(gap)) {
                self.gaps[self.n % GAPS] = gap;
                self.frames[self.n % GAPS] = self.since;
                self.n += 1;
                let n = self.n.min(GAPS);
                let told = n as f32 * 1000.0 / self.gaps[..n].iter().sum::<u32>() as f32;
                if n >= ENOUGH {
                    self.told = Some(told);
                    // Far off, it changes at once.
                    if self.rate.is_none_or(|was| (told - f32::from(was)).abs() > 2.5) {
                        self.rate = Some(told.round() as u8);
                    }
                }
            }
            self.last = Some(at);
        }
        if round {
            self.since = 0;
        }
        self.rate
    }

    /// Frames from one round to the next.
    fn apart(&self) -> f32 {
        let n = self.n.min(GAPS);
        self.frames[..n].iter().sum::<u32>() as f32 / n.max(1) as f32
    }
}

/// The rounds of an automatic weapon, counted; `shot`: one goes this frame.
fn count(api: &Api, weapon: u32, shot: bool) {
    static METER: Mutex<(Option<Meter>, u32)> = Mutex::new((None, 0));
    let mut held = METER.lock().unwrap_or_else(|e| e.into_inner());
    let (meter, lines) = &mut *held;
    let meter = meter.get_or_insert_default();
    let (gun, was) = (meter.weapon, meter.rate);
    // Who drives shoots with the bumpers: R2 is the gas then.
    let held = crate::pad::for_triggers().1[1] >= 40 && !crate::title::driving();
    let rate = meter.step(weapon, shot, held, || api.ask(crate::pace::TIMER, &[])[0] as u32);
    RATE.store(u64::from(weapon) << 8 | u64::from(rate.unwrap_or(0)), Relaxed);
    if let Some(rate) = rate.filter(|_| gun == weapon && was != rate)
        && *lines < 100
    {
        *lines += 1;
        tracing::info!("weapon: {weapon:#010x} fires {rate} rounds a second, one every {:.1} frames{}", meter.apart(), was.map_or(String::new(), |r| format!(" (before: {r})")));
    }
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api, weapon: u32, gun: bool) {
    /// Lines, the weapon, whether there were spare rounds and whether it loaded.
    static LAST: Mutex<(u32, u32, bool, bool)> = Mutex::new((0, 0, false, false));
    // The K17: the title sends no burst for it. The speargun: the R2 position at which the bolt is
    // released is logged (76% in an in-game log; its click is placed just before that point).
    // Automatic weapons: their rounds are counted.
    let speargun = weapon == crate::trigger::BULLHEAD;
    let automatic = gun && (listed(weapon).is_some() || matches!(crate::title::group(), group::SMG | group::RIFLE | group::MG | group::HEAVY));
    if (automatic || speargun) && api.has(PLAYER_PED_ID) && api.has(IS_PED_SHOOTING) {
        static WAS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static SHOTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let [a, b] = api.ask(PLAYER_PED_ID, &[]);
        let shooting = (a != 0 || b != 0) && api.ask(IS_PED_SHOOTING, &[a, b])[0] & 0xFF != 0;
        if automatic && api.has(crate::pace::TIMER) {
            count(api, weapon, shooting);
        }
        if shooting && !speargun {
            FIRED_AT.store(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, Relaxed);
        }
        if speargun && shooting && !WAS.load(Relaxed) && SHOTS.fetch_add(1, Relaxed) < 50 {
            let r2 = crate::pad::for_triggers().1[1];
            tracing::info!("weapon: the speargun let go at R2 {r2} of 255 ({}%)", u32::from(r2) * 100 / 255);
        }
        WAS.store(shooting, Relaxed);
    }
    if !gun || ![PLAYER_PED_ID, AMMO_TYPE, AMMO_BY_TYPE, IS_PED_RELOADING].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if a == 0 && b == 0 {
        return;
    }
    let kind = api.ask(AMMO_TYPE, &[a, b, u64::from(weapon)])[0] as u32;
    if kind == 0 {
        return;
    }
    let spare = api.ask(AMMO_BY_TYPE, &[a, b, u64::from(kind)])[0] as i32;
    let loading = api.ask(IS_PED_RELOADING, &[a, b])[0] & 0xFF != 0;
    NOTHING.store(spare <= 0 && !loading, Relaxed);
    LOADING.store(loading, Relaxed);
    // SAFETY: a plain query.
    READ_AT.store(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, Relaxed);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 < 300 && (last.1, last.2, last.3) != (weapon, spare > 0, loading) {
        last.0 += 1;
        (last.1, last.2, last.3) = (weapon, spare > 0, loading);
        tracing::info!("ammo: weapon {weapon:#010x}, {spare} spare{}", if loading { ", loading" } else { "" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gun as the game's: a round with the first frame once `gap` ms are over since the last,
    /// `pace` the game's time in percent. The rounds a second it fired and what the meter said.
    fn fired(meter: &mut Meter, weapon: u32, gap: f64, frame: f64, pace: f64, rounds: usize) -> (f64, Option<u8>) {
        let (real, said, _) = burst(meter, weapon, gap, frame, pace, rounds, 0);
        (real, said)
    }

    /// Also how often the pace changed while R2 was held; `n`: another run of the same.
    fn burst(meter: &mut Meter, weapon: u32, gap: f64, frame: f64, pace: f64, rounds: usize, n: u32) -> (f64, Option<u8>, usize) {
        gun(meter, weapon, gap, frame, pace, rounds, n, false, false)
    }

    /// `even`: the gun compensates for the time lost to the frame rate, at most one round per frame, as with a
    /// separate mod for that purpose. `long`: the flag is still set in the frame after a round.
    #[allow(clippy::too_many_arguments)]
    fn gun(meter: &mut Meter, weapon: u32, gap: f64, frame: f64, pace: f64, rounds: usize, mut n: u32, even: bool, long: bool) -> (f64, Option<u8>, usize) {
        let (mut now, mut last, mut left, mut was) = (1000.0, -1e9, rounds, false);
        let (mut first, mut end, mut said, mut changes) = (0.0, 0.0, meter.step(weapon, false, false, || unreachable!()), 0);
        while left > 0 {
            // Frames are never quite even.
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            now += frame * (0.9 + f64::from(n >> 16 & 0xFF) / 1275.0) * pace;
            let shot = now - last >= gap;
            if shot {
                if left == rounds {
                    first = now;
                }
                let late = if even { (now - last - gap).min(frame * pace) } else { 0.0 };
                (last, end, left) = (now - late, now, left - 1);
            }
            let is = meter.step(weapon, shot || long && std::mem::replace(&mut was, shot), true, || now as u32);
            changes += usize::from(is != said);
            said = is;
        }
        ((rounds - 1) as f64 * 1000.0 / (end - first), meter.step(weapon, false, false, || unreachable!()), changes)
    }

    #[test]
    fn the_rounds_tell_the_pace() {
        // Any gun at any frame rate, also where a round goes in each of several frames in a row;
        // and where the flag stays on for longer than its frame, if there are enough of those.
        for fps in [12.0, 15.0, 18.0, 20.0, 22.0, 25.0, 28.0, 32.0, 45.0, 60.0, 90.0, 144.0, 240.0] {
            for gap in [53.0, 59.0, 63.2, 65.0, 75.0, 85.7, 95.0, 100.0, 120.0, 250.0] {
                for (even, long) in [(false, false), (true, false), (false, true), (true, true)] {
                    if long && fps < 45.0 {
                        continue;
                    }
                    let (real, said, _) = gun(&mut Meter::default(), 1, gap, 1000.0 / fps, 1.0, 40, 0, even, long);
                    let said = f64::from(said.expect("told"));
                    assert!((said - real).abs() < 1.6, "{fps} fps, a round each {gap} ms, even {even}, long {long}: {said} for {real:.1}");
                }
            }
        }
        // Measured in game at 20 FPS with a mod that compensates for lost time: Vatra 15.9 rounds/s, buzz fell to 4.
        let mut vatra = Meter::default();
        for n in 0..8 {
            let (real, said, _) = gun(&mut vatra, 0x5EA6_E528, 63.2, 50.0, 1.0, 50, n * 7919, true, false);
            assert!(real > 15.0 && (14..=17).contains(&said.unwrap()), "{said:?} for {real:.1}");
        }
        // From an in-game log: at 32 frames per second the Vatra fires 12 rounds per second, the Hind 8, the K17 16.
        for (gap, rate) in [(63.5, 11..=13), (98.0, 8..=8), (58.0, 15..=16)] {
            let (_, said) = fired(&mut Meter::default(), 1, gap, 31.0, 1.0, 30);
            assert!(rate.contains(&said.unwrap()), "{gap}: {said:?}");
        }
        // How many frames that is, for the log.
        let mut meter = Meter::default();
        fired(&mut meter, 1, 98.0, 31.0, 1.0, 30);
        assert!((3.5..=4.0).contains(&meter.apart()), "{}", meter.apart());
    }

    /// Between two whole numbers of frames the gaps are now the one, now the other: the buzz
    /// stays as it is while R2 is held.
    #[test]
    fn the_buzz_does_not_waver() {
        for (gap, fps) in [(63.5, 32.0), (59.5, 34.0), (57.0, 35.0), (97.0, 31.0), (85.0, 47.0), (63.5, 60.0), (63.2, 20.0), (75.0, 20.0), (85.7, 20.0), (63.2, 25.0), (56.0, 25.0)] {
            for even in [false, true] {
                let mut meter = Meter::default();
                let run = |meter: &mut Meter, n| gun(meter, 1, gap, 1000.0 / fps, 1.0, 30, n, even, false);
                run(&mut meter, 7);
                let changes: usize = (0..200).map(|n| run(&mut meter, n * 7919).2).sum();
                assert!(changes <= 6, "{gap} ms at {fps} fps, even {even}: {changes} in 200 bursts");
            }
        }
        // From the list, the Vatra's 15 come down to its 12 in the first burst, and only once.
        let mut meter = Meter::default();
        let (_, said, changes) = burst(&mut meter, 0x5EA6_E528, 63.5, 31.0, 1.0, 20, 0);
        assert!(changes <= 1 && (11..=13).contains(&said.unwrap()), "{changes}, {said:?}");
    }

    #[test]
    fn the_pace_is_known_again_and_not_from_taps() {
        let mut meter = Meter::default();
        // Too few rounds: as listed.
        assert_eq!(fired(&mut meter, 1, 98.0, 31.0, 1.0, 4).1, None);
        let first = fired(&mut meter, 1, 98.0, 31.0, 1.0, 20).1;
        assert_eq!(first, Some(8));
        // Another weapon, and back: known from the first round.
        assert_eq!(meter.step(2, false, true, || 0), None);
        assert_eq!(meter.step(1, false, true, || 0), first);
        // In slow motion the game's own time is the measure: the pace is slowed elsewhere.
        assert!(matches!(fired(&mut meter, 1, 98.0, 31.0, 0.3, 30).1, Some(9..=10)));
        // More frames, more rounds: it follows.
        assert_eq!(fired(&mut meter, 1, 98.0, 16.6, 1.0, 30).1, Some(10));
        // R2 pressed again for each round is no pace of the weapon's; nor is a pause.
        let mut meter = Meter::default();
        for i in 0..60u32 {
            assert_eq!(meter.step(1, i % 3 == 0, i % 3 != 2, || i * 40), None);
        }
        for i in 0..60u32 {
            assert_eq!(meter.step(1, i % 2 == 0, true, || i * 300), None);
        }
    }

    #[test]
    fn a_weapon_goes_by_its_own_rounds_or_the_list() {
        assert_eq!(AUTOMATIC.map(|w| w.1).iter().filter(|&&r| !(4..=16).contains(&r)).count(), 0);
        let [hind, k17] = [0x01B4_2DD9, crate::trigger::K17];
        RATE.store(u64::from(hind) << 8 | 8, Relaxed);
        assert_eq!([hind, k17, 0x5875_B5DC].map(rate), [Some(8), Some(15), None], "the semi-automatic K17 has none");
        RATE.store(u64::from(hind) << 8, Relaxed);
        assert_eq!(rate(hind), Some(10));
        RATE.store(0, Relaxed);
        assert_eq!(rate(0), None);
    }
}
