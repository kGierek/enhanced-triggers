//! Ammunition and rate of fire of the weapon in hand. The title releases R2 in the same way while a weapon reloads,
//! between a shotgun's shots and when no ammunition is left; only the round count distinguishes these cases. The native
//! counts carried rounds, not loaded ones (a weapon still fires with 0 carried), and another native reports whether the
//! player is reloading.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::trigger::group;
use crate::vh::Api;

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
/// IS_PED_SHOOTING (ped) -> bool: set in the frame in which the player fires a round (hash found by YFTX04).
const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;
/// When an automatic weapon last fired (ms).
static FIRED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The player is reloading, as last read. With the speargun: its band is being pulled back.
static LOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn loading() -> bool {
    // SAFETY: no preconditions.
    LOADING.load(Relaxed) && is_new(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, READ_AT.load(Relaxed))
}

/// Whether what was read at `read` (ms) still holds: without a gun in hand, and while no script runs, nothing is read. Another
/// thread may have read it after `now`.
fn is_new(now: u64, read: u64) -> bool {
    now.saturating_sub(read) < 500
}

/// Hash of the weapon that keeps firing during the current pull, as detected from its own rounds (0: none).
static ON: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Whether the K17 in hand is firing now, or any other weapon that keeps firing. With a fire mode mod the title does
/// not report this itself, and R2 would not vibrate at all. Criterion: a round within the last 250 ms, which is more
/// than the gap between its rounds even at low frame rates; longer in slow motion.
pub(crate) fn fires(hash: u32) -> bool {
    (hash == crate::trigger::K17 || hash != 0 && ON.load(Relaxed) == hash)
        && unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }.saturating_sub(FIRED_AT.load(Relaxed)) < 25_000 / u64::from(crate::pace::gun().max(10))
}
const AMMO_TYPE: u64 = 0xCD94_608B_8015_2C74;
const AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;
const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;

/// No ammunition carried and no reload in progress, as last read, and the time of that reading (ms).
static NOTHING: AtomicBool = AtomicBool::new(false);
static READ_AT: AtomicU64 = AtomicU64::new(0);

/// Whether no ammunition is carried and no reload is in progress. `None` if the natives were not read within the last
/// 500 ms (not a gun, or the natives are not available).
pub(crate) fn nothing_left(at: u64) -> Option<bool> {
    is_new(at, READ_AT.load(Relaxed)).then(|| NOTHING.load(Relaxed))
}

/// The weapons that keep firing while R2 is held, and the rounds per second of each at 60 frames per second (YFTX04's
/// list and measurements).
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
    (0xA13B_CF8E, 10), // assault rifle of the story mode
];

fn listed(hash: u32) -> Option<u8> {
    AUTOMATIC.iter().find(|w| w.0 == hash).map(|w| w.1)
}

/// The weapon in hand and its measured rate of fire: `hash << 8 | rounds per second`.
static RATE: AtomicU64 = AtomicU64::new(0);

/// Rounds per second of the weapon in hand, if it keeps firing while R2 is held: as measured, otherwise as listed.
pub(crate) fn rate(hash: u32) -> Option<u8> {
    let own = RATE.load(Relaxed);
    if own >> 8 == u64::from(hash) && own as u8 > 0 { Some(own as u8) } else { listed(hash) }
}

/// Hash of the weapon that has stopped although R2 is held (0: none): another mod makes it fire in bursts, or once per
/// pull. The title still treats it as firing and keeps R2 vibrating.
static STILL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(crate) fn still(hash: u32) -> bool {
    hash != 0 && STILL.load(Relaxed) == hash
}

/// Number of gaps between rounds from which on the rate of fire is determined; only the last [`GAPS`] are evaluated.
const ENOUGH: usize = 6;
const GAPS: usize = 16;
/// No gun fires twice within this time (ms of game time): if the flag is still set sooner, it is the same round. If the
/// flag has been seen cleared after a shorter time, that time applies instead: a gun sped up by another mod fires in
/// several consecutive frames.
const LEAST: u32 = 25;
/// Maximum number of rounds in a burst.
const BURST: u32 = 6;

/// Counts the rounds of the weapon in hand. The title fires a round only on a frame, so fewer frames mean fewer rounds;
/// measured at 32 frames per second: the Vatra fires 12 rounds per second instead of 15, the Hind 8 instead of 10. The
/// flag is set for one frame per round (measured for 17 guns: as many frames as rounds, also by the magazine count). At
/// low frame rates, with a mod that makes the gun compensate for lost time, rounds are fired in several consecutive
/// frames; measured at 20 frames per second: the Vatra's 16 rounds per second fall into four of every five frames.
#[derive(Default)]
struct Meter {
    weapon: u32,
    /// The flag in the previous frame; and the shortest time after a round (ms) at which it was cleared again in the
    /// very next frame.
    was: bool,
    off: Option<u32>,
    /// A round was fired in this frame.
    fired: bool,
    /// When the last round was fired (ms of game time), with R2 held since.
    last: Option<u32>,
    gaps: [u32; GAPS],
    n: usize,
    /// Frames since the last round, and in each of the gaps (for the log).
    since: u32,
    frames: [u32; GAPS],
    /// The rate calculated from the gaps, and the rate used for the buzz (rounds per second).
    told: Option<f32>,
    rate: Option<u8>,
    /// Rounds in this pull; whether the gun has stopped although R2 is held; and after how many rounds it did so last
    /// time.
    rounds: u32,
    still: bool,
    burst: Option<u32>,
    /// Results for the weapons held before: hash, rate, burst length.
    known: Vec<(u32, Option<u8>, Option<u32>)>,
}

impl Meter {
    /// Processes one frame. Returns the rounds per second once they are known; `timer` is read only while the weapon
    /// fires.
    fn step(&mut self, weapon: u32, shot: bool, held: bool, timer: impl FnOnce() -> u32) -> Option<u8> {
        if weapon != self.weapon {
            let mut known = std::mem::take(&mut self.known);
            known.retain(|k| k.0 != self.weapon);
            known.push((self.weapon, self.rate, self.burst));
            let (rate, burst) = known.iter().find(|k| k.0 == weapon).map_or((None, None), |k| (k.1, k.2));
            *self = Self { weapon, rate: rate.or(listed(weapon)), burst, known, off: self.off, ..Self::default() };
        }
        let now = (held && (shot || self.rounds > 0 && !self.still)).then(timer);
        let since = now.zip(self.last).map(|(now, last)| now.wrapping_sub(last));
        let round = shot && (!self.was || since.is_some_and(|since| since >= self.off.unwrap_or(LEAST)));
        (self.was, self.fired) = (shot, round);
        self.since += 1;
        if let Some(since) = since.filter(|_| !shot && self.since == 1) {
            self.off = Some(since.min(self.off.unwrap_or(LEAST)));
        }
        self.stops(round, since);
        if !held {
            (self.last, self.rounds) = (None, 0);
            // The gaps are whole frames, so the calculated rate always fluctuates slightly. The rate of the buzz
            // therefore changes only between two bursts, and only by a difference of more than 0.8 rounds per second.
            if let Some(told) = self.told.filter(|told| self.rate.is_some_and(|was| (told - f32::from(was)).abs() > 0.8)) {
                self.rate = Some(told.round() as u8);
            }
        } else if let Some(at) = now.filter(|_| round) {
            // A longer gap is a pause: the magazine was empty.
            if let Some(gap) = self.last.map(|last| at.wrapping_sub(last)).filter(|gap| (3..=450).contains(gap)) {
                self.gaps[self.n % GAPS] = gap;
                self.frames[self.n % GAPS] = self.since;
                self.n += 1;
                let n = self.n.min(GAPS);
                let told = n as f32 * 1000.0 / self.gaps[..n].iter().sum::<u32>() as f32;
                if n >= ENOUGH {
                    self.told = Some(told);
                    // A large difference is applied at once.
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

    /// Detects that the gun has stopped although R2 is held. `since`: ms since its last round. The first time, this
    /// shows when the next round does not follow; after that, a burst is expected to be as long as the last one.
    fn stops(&mut self, round: bool, since: Option<u32>) {
        if round {
            (self.rounds, self.still) = (self.rounds + 1, false);
            // The gun fires beyond the burst length that was seen before: that length no longer applies.
            self.burst = self.burst.filter(|&n| self.rounds <= n);
        } else if let Some(since) = since.filter(|_| self.rounds > 0 && !self.still) {
            let gap = 1000 / u32::from(self.rate.unwrap_or(10).max(1));
            let over = since > 2 * gap && self.since >= 3;
            // At a known burst length, after 40% of a gap already: well before the next cycle of the buzz.
            self.still = over || self.burst == Some(self.rounds) && 5 * since >= 2 * gap;
            if over && self.rounds <= BURST {
                self.burst = Some(self.rounds);
            }
        }
    }

    /// Whether the weapon keeps firing: at least two rounds in this pull, and it has not stopped.
    fn on(&self) -> bool {
        self.rounds >= 2 && !self.still
    }

    /// Average number of frames between two rounds.
    fn apart(&self) -> f32 {
        let n = self.n.min(GAPS);
        self.frames[..n].iter().sum::<u32>() as f32 / n.max(1) as f32
    }
}

/// The gun's own time (ms): game time or, where the gun runs faster than the game, a share of the unscaled frame time.
#[derive(Default)]
struct Clock {
    now: f64,
    /// Game time and unscaled frame time, as last read (ms).
    last: Option<[u32; 2]>,
}

impl Clock {
    /// `ahead`: the gun's pace in percent, where it is faster than the game.
    fn step(&mut self, times: [u32; 2], ahead: Option<u8>) -> u32 {
        let was = self.last.replace(times).unwrap_or(times);
        let [game, frames] = [0, 1].map(|i| f64::from(times[i].wrapping_sub(was[i]).min(1000)));
        self.now += ahead.map_or(game, |pace| frames * f64::from(pace) / 100.0);
        self.now as u64 as u32
    }
}

/// Counts the rounds of an automatic weapon. `shot`: the player fires in this frame. Returns whether that is a new
/// round.
fn count(api: &Api, weapon: u32, shot: bool) -> bool {
    static METER: Mutex<(Option<Meter>, u32, Option<Clock>)> = Mutex::new((None, 0, None));
    let mut held = METER.lock().unwrap_or_else(|e| e.into_inner());
    let (meter, lines, clock) = &mut *held;
    let times = [crate::pace::TIMER, crate::pace::UNSCALED].map(|id| api.ask(id, &[])[0] as u32);
    let now = clock.get_or_insert_default().step(times, crate::pace::ahead().then(crate::pace::gun));
    let meter = meter.get_or_insert_default();
    let (gun, was, burst) = (meter.weapon, meter.rate, meter.burst);
    // A driver fires with the bumpers; R2 is the throttle then. An empty magazine does not count as the end of a burst.
    // With the simulated trigger mechanism (sear.rs), the gun does not fire before that breaks.
    let pulled = if crate::sear::tells() { crate::sear::did().broken } else { crate::pad::for_triggers().1[1] >= 40 };
    let held = pulled && !crate::title::driving() && !loading();
    let rate = meter.step(weapon, shot, held, || now);
    RATE.store(u64::from(weapon) << 8 | u64::from(rate.unwrap_or(0)), Relaxed);
    if meter.still {
        FIRED_AT.store(0, Relaxed);
    }
    // Reset only when R2 is released and the title has ended its vibration: the next pull vibrates from its start.
    meter.still &= held || crate::title::fires_on();
    STILL.store(if meter.still { weapon } else { 0 }, Relaxed);
    let on = held && meter.on();
    if ON.swap(if on { weapon } else { 0 }, Relaxed) == 0 && on && *lines < 100 {
        *lines += 1;
        tracing::info!("weapon: {weapon:#010x} fires on; by the title R2 shakes: {}", crate::title::fires_on());
    }
    if let Some(rate) = rate.filter(|_| gun == weapon && was != rate)
        && *lines < 100
    {
        *lines += 1;
        tracing::info!("weapon: {weapon:#010x} fires {rate} rounds a second, one every {:.1} frames{}", meter.apart(), was.map_or(String::new(), |r| format!(" (before: {r})")));
    }
    if let Some(rounds) = meter.burst.filter(|_| gun == weapon && burst != meter.burst)
        && *lines < 100
    {
        *lines += 1;
        tracing::info!("weapon: {weapon:#010x} stops after {rounds} with R2 held: no buzz after that");
    }
    meter.fired
}

/// Called by the script in each frame.
pub(crate) fn poll(api: &Api, weapon: u32, gun: bool) {
    /// The state last logged: number of lines so far, the weapon, whether it had spare ammunition, whether it was
    /// reloading.
    static LAST: Mutex<(u32, u32, bool, bool)> = Mutex::new((0, 0, false, false));
    // The K17: the title sends no burst for it. The speargun: the R2 position at which the bolt is released is logged
    // (measured: 76%, see `SPEARGUN` in trigger.rs). Automatic weapons: their rounds are counted. Other guns: only
    // while their rounds are needed, for trigger effects (`shot::counts`), for the recoil in the actuators or for the
    // strength of the title's shots (guns.rs).
    let speargun = weapon == crate::trigger::BULLHEAD;
    let automatic = gun && (listed(weapon).is_some() || matches!(crate::title::group(), group::SMG | group::RIFLE | group::MG | group::HEAVY));
    let mut shoots = None;
    if (automatic || speargun || gun && (crate::shot::counts() || crate::haptics::recoil::on() || crate::haptics::guns::counts())) && api.has(PLAYER_PED_ID) && api.has(IS_PED_SHOOTING) {
        static WAS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static SHOTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let [a, b] = api.ask(PLAYER_PED_ID, &[]);
        let shooting = (a != 0 || b != 0) && api.ask(IS_PED_SHOOTING, &[a, b])[0] & 0xFF != 0;
        shoots = Some(shooting);
        let new = if automatic && api.has(crate::pace::TIMER) && api.has(crate::pace::UNSCALED) {
            count(api, weapon, shooting)
        } else {
            shooting && !WAS.load(Relaxed)
        };
        if gun {
            crate::magic::poll(api, [a, b], weapon, new);
        }
        if new && gun {
            crate::shot::round(crate::title::r2_group());
            crate::haptics::guns::round(crate::title::group());
            crate::haptics::recoil::round(weapon, crate::title::group(), rate(weapon), !crate::title::driving());
            crate::haptics::strokes::round(weapon, crate::magic::by_hand(weapon));
        }
        if shooting && automatic {
            FIRED_AT.store(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, Relaxed);
        }
        if speargun && shooting && !WAS.load(Relaxed) && SHOTS.fetch_add(1, Relaxed) < 50 {
            let r2 = crate::pad::for_triggers().1[1];
            tracing::info!("weapon: the speargun let go at R2 {r2} of 255 ({}%)", u32::from(r2) * 100 / 255);
        }
        WAS.store(shooting, Relaxed);
    }
    crate::shot::poll(api, gun, shoots);
    crate::inspect::poll(api, gun && !crate::title::driving());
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
    if !loading && !crate::title::driving() && crate::haptics::recoil::on() {
        crate::haptics::recoil::in_hand(weapon, crate::title::group(), rate(weapon).is_some());
    }
    // SAFETY: no preconditions.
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

    /// A gun as in the game: it fires on the first frame after `gap` ms since the last round. `pace`: speed of game
    /// time (1.0 is normal). Returns the rounds per second fired and those reported by the meter.
    fn fired(meter: &mut Meter, weapon: u32, gap: f64, frame: f64, pace: f64, rounds: usize) -> (f64, Option<u8>) {
        let (real, said, _) = burst(meter, weapon, gap, frame, pace, rounds, 0);
        (real, said)
    }

    /// As [`fired`], and how often the reported rate changed while R2 was held. `n`: seed of the variation in the frame
    /// times.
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
            // Frame times are never quite constant.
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

    /// A reload that is not reported as over ends by itself.
    #[test]
    fn what_was_read_long_ago_does_not_hold() {
        assert!(is_new(10_000, 10_000) && is_new(10_000, 9_501) && is_new(10_000, 10_016));
        assert!(!is_new(10_000, 9_500) && !is_new(10_000, 0));
    }

    #[test]
    fn the_rounds_tell_the_pace() {
        // Any gun at any frame rate, also with rounds in several consecutive frames, and with a flag that stays set for
        // longer than its frame, provided that there are enough frames.
        for fps in [12.0, 15.0, 18.0, 20.0, 22.0, 25.0, 28.0, 32.0, 45.0, 60.0, 90.0, 144.0, 240.0] {
            // The shortest gaps are those of guns sped up by a factor of up to three.
            for gap in [21.0, 25.0, 33.0, 42.0, 53.0, 59.0, 63.2, 65.0, 75.0, 85.7, 95.0, 100.0, 120.0, 250.0] {
                for (even, long) in [(false, false), (true, false), (false, true), (true, true)] {
                    if long && (fps < 45.0 || gap < 50.0) {
                        continue;
                    }
                    let mut meter = Meter::default();
                    if gap < 50.0 {
                        // The gun fires at its normal rate first.
                        gun(&mut meter, 1, 65.0, 1000.0 / fps, 1.0, 20, 0, even, long);
                    }
                    let (real, said, _) = gun(&mut meter, 1, gap, 1000.0 / fps, 1.0, 40, 0, even, long);
                    let said = f64::from(said.expect("told"));
                    assert!((said - real).abs() < real.max(20.0) / 12.5, "{fps} fps, a round each {gap} ms, even {even}, long {long}: {said} for {real:.1}");
                }
            }
        }
        // At 20 frames per second with a mod that compensates for lost time the Vatra fires 15.9 rounds per second
        // (measured): the rate follows them although they fall into consecutive frames.
        let mut vatra = Meter::default();
        for n in 0..8 {
            let (real, said, _) = gun(&mut vatra, 0x5EA6_E528, 63.2, 50.0, 1.0, 50, n * 7919, true, false);
            assert!(real > 15.0 && (14..=17).contains(&said.unwrap()), "{said:?} for {real:.1}");
        }
        // Measured at 32 frames per second: the Vatra fires 12 rounds per second, the Hind 8, the K17 16.
        for (gap, rate) in [(63.5, 11..=13), (98.0, 8..=8), (58.0, 15..=16)] {
            let (_, said) = fired(&mut Meter::default(), 1, gap, 31.0, 1.0, 30);
            assert!(rate.contains(&said.unwrap()), "{gap}: {said:?}");
        }
        // Average number of frames between two rounds, for the log.
        let mut meter = Meter::default();
        fired(&mut meter, 1, 98.0, 31.0, 1.0, 30);
        assert!((3.5..=4.0).contains(&meter.apart()), "{}", meter.apart());
    }

    /// Where a gap lies between two whole numbers of frames, it alternates between the two: the rate of the buzz stays
    /// constant while R2 is held.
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
        // The Vatra's listed 15 rounds per second are corrected to the actual 12 during the first burst, and only once.
        let mut meter = Meter::default();
        let (_, said, changes) = burst(&mut meter, 0x5EA6_E528, 63.5, 31.0, 1.0, 20, 0);
        assert!(changes <= 1 && (11..=13).contains(&said.unwrap()), "{changes}, {said:?}");
    }

    #[test]
    fn the_pace_is_known_again_and_not_from_taps() {
        let mut meter = Meter::default();
        // Too few rounds: the listed rate, and this weapon has none.
        assert_eq!(fired(&mut meter, 1, 98.0, 31.0, 1.0, 4).1, None);
        let first = fired(&mut meter, 1, 98.0, 31.0, 1.0, 20).1;
        assert_eq!(first, Some(8));
        // Another weapon and back: the rate is known from the first round on.
        assert_eq!(meter.step(2, false, true, || 0), None);
        assert_eq!(meter.step(1, false, true, || 0), first);
        // In slow motion, game time is the reference: the buzz is slowed down elsewhere (pace.rs).
        assert!(matches!(fired(&mut meter, 1, 98.0, 31.0, 0.3, 30).1, Some(9..=10)));
        // At a higher frame rate the gun fires faster, and the rate follows.
        assert_eq!(fired(&mut meter, 1, 98.0, 16.6, 1.0, 30).1, Some(10));
        // Pressing R2 again for each round does not define a rate, and neither does a pause.
        let mut meter = Meter::default();
        for i in 0..60u32 {
            assert_eq!(meter.step(1, i % 3 == 0, i % 3 != 2, || i * 40), None);
        }
        for i in 0..60u32 {
            assert_eq!(meter.step(1, i % 2 == 0, true, || i * 300), None);
        }
    }

    /// The gun's own time follows game time, and frame time where it runs faster; here with 40 ms per frame.
    #[test]
    fn the_guns_time_is_its_own() {
        let mut clock = Clock::default();
        let mut times = [5000, u32::MAX - 100];
        let mut go = |game: u32, frame: u32, ahead: Option<u8>| {
            times = [times[0] + game, times[1].wrapping_add(frame)];
            clock.step(times, ahead)
        };
        assert_eq!(go(0, 0, None), 0);
        assert_eq!((0..25).map(|_| go(40, 40, None)).last(), Some(1000));
        // The character's slow motion, at first not recognized as such.
        assert_eq!((0..5).map(|_| go(6, 40, None)).last(), Some(1030));
        assert_eq!((0..25).map(|_| go(6, 40, Some(36))).last(), Some(1390));
        // A long pause does not count towards the gun's time.
        assert_eq!(go(90_000, 90_000, None), 2390);
    }

    /// Pulls R2 `pulls` times and holds it for 1.5 s each time; another mod limits the gun to `burst` rounds per pull
    /// (`None`: no limit). Returns how long after the last round of each pull the stop was detected (ms), and how often
    /// a stop was detected while the gun was still firing.
    fn pulls(meter: &mut Meter, gap: f64, fps: f64, burst: Option<u32>, pulls: u32) -> (Vec<f64>, usize) {
        let (mut now, mut n, mut stopped, mut wrong) = (1000.0, pulls * 7919 + fps as u32, Vec::new(), 0);
        for _ in 0..pulls {
            let (from, mut last, mut gone, mut seen) = (now, -1e9, 0, None);
            while now - from < 1500.0 {
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                now += 1000.0 / fps * (0.9 + f64::from(n >> 16 & 0xFF) / 1275.0);
                let shot = now - last >= gap && burst.is_none_or(|b| gone < b);
                if shot {
                    // The gun was detected as stopped, but another round follows.
                    wrong += usize::from(seen.take().is_some());
                    (last, gone) = (now - (now - last - gap).min(1000.0 / fps), gone + 1);
                }
                let fired = if shot { now } else { last };
                meter.step(1, shot, true, || now as u32);
                if meter.still && seen.is_none() {
                    seen = Some(now - fired);
                }
            }
            stopped.extend(seen);
            for _ in 0..5 {
                now += 1000.0 / fps;
                meter.step(1, false, false, || unreachable!());
            }
        }
        (stopped, wrong)
    }

    /// Bursts and single rounds as with the mod SELECTOR: R2 vibrates no longer than the gun fires. The stop is
    /// detected late only in the first pull; in the following ones it is detected before the next cycle of the buzz.
    #[test]
    fn it_is_seen_that_a_gun_has_stopped() {
        for fps in [20.0, 25.0, 30.0, 45.0, 60.0, 90.0, 144.0, 240.0] {
            for gap in [42.0, 53.0, 63.2, 75.0, 100.0, 120.0] {
                let mut meter = Meter { weapon: 1, rate: Some((1000.0 / gap) as u8), ..Meter::default() };
                // Without a limit the gun never stops.
                assert_eq!(pulls(&mut meter, gap, fps, None, 6), (vec![], 0), "{gap} ms at {fps} fps");
                for burst in [3, 1, 2, 5] {
                    let frame = 1250.0 / fps;
                    let (late, wrong) = pulls(&mut meter, gap, fps, Some(burst), 6);
                    assert!(late.len() == 6 && wrong <= 1, "{burst} of {gap} ms at {fps} fps: {late:?}, {wrong}");
                    assert!(late[0] <= (2.4 * gap).max(2.0 * frame) + 2.0 * frame, "{burst} of {gap} ms at {fps} fps: {late:?}");
                    assert!(late[1..].iter().all(|l| *l <= 0.5 * gap + 2.0 * frame), "{burst} of {gap} ms at {fps} fps: {late:?}");
                }
                // Back to fully automatic fire: at most one wrong detection, then none.
                assert!(pulls(&mut meter, gap, fps, None, 6).1 <= 1);
            }
        }
    }

    /// The vibration follows the actual rounds: it starts with the second one, and a single round never starts it.
    #[test]
    fn a_gun_fires_on_by_its_own_rounds() {
        for (fps, gap) in [(28.0f32, 55u32), (60.0, 63), (144.0, 100)] {
            for (mode, some) in [(None, true), (Some(3), true), (Some(1), false)] {
                let mut meter = Meter::default();
                let (mut on, mut fired, mut next) = (0, 0, 0);
                for frame in 0..(2.0 * fps) as u32 {
                    let now = 1000 + (frame as f32 * 1000.0 / fps) as u32;
                    let shot = now >= 1000 + next && mode.is_none_or(|n| fired < n);
                    if shot {
                        (fired, next) = (fired + 1, now - 1000 + gap);
                    }
                    meter.step(7, shot, true, || now);
                    on += u32::from(meter.on());
                }
                assert_eq!(on > 0, some, "{fps} {gap} {mode:?}");
                assert!(mode.is_some() || on as f32 > 1.8 * fps, "{fps} {gap}: {on}");
                meter.step(7, false, false, || 9000);
                assert!(!meter.on(), "let go");
            }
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
