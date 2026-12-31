//! The bolt or the slide of a gun that the player works outside of a reload: as a gun is drawn, and to check its chamber.
//!
//! As after a round (strokes.rs), the title accompanies each stroke with faint clicks for the controller, 24 ms apart and each stronger than the
//! previous one: a series in both hands as the part goes back, and one in the right hand as it snaps forward. With small pistols the sound of the
//! stroke itself is played on the controller as well. A single click is that of a hand which takes hold of the part or returns to the grip.
//!
//! Each stroke is a push of the shell with a metallic click at its peak: backwards and mostly in the left hand, which works the part, then
//! forwards, stronger, and mostly in the right hand, which holds the gun. The rest is not felt.
//!
//! - The part reaches its stop at the last click of the first series. The second one lags behind: the snap is heard up to 60 ms before its last
//!   click. It is therefore timed by the wave that is heard ([`SNAPS`]), which ahead.rs reports as it begins, and by the series only if that wave
//!   is not known.
//! - Other people work their guns with the same waves, but only the sounds of the player are played on the controller: a wave counts if one of
//!   them has been there within the last [`OWN`], or begins before the snap. It is also as loud on both sides, and near ([`HERE`]).
//! - With one rifle the controller gets nothing as the bolt goes back, and the series of the snap is in both hands ([`QUIET`]).
//! - A reload and the strokes after a round have effects of their own (reload.rs, strokes.rs).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::ahead::{self, Told};
use super::grain::Grains;
use super::heard::{self, Begun, What};
use super::kinds::Kind;
use super::push::Pushes;
use super::strokes::{self, Stroke};
use super::{FRAME, LOUDER, RING, scenes};

/// The banks with the sounds of these guns, and the title's click for guns.
const BANKS: [u32; 2] = [422, 423];
const CLICK: What = What::Piece(0x10D3_065E);
/// Waves of a part that snaps forward: bank, number, and the time from the beginning to the loudest moment (ms). Where another wave follows within
/// 35 ms, that of both together.
const SNAPS: [(u32, u16, u16); 12] = [
    (422, 1, 65), (422, 19, 92), (422, 36, 92), (422, 44, 64), (422, 63, 92), (422, 73, 58), (422, 91, 64), //
    (423, 2, 50), (423, 3, 61), (423, 23, 61), (423, 32, 47), (423, 63, 45),
];
/// The wave of a slide that goes back, for the pistols with which the controller gets that instead of a series.
const BACK: (u32, u16, u16) = (423, 15, 62);
/// Fairview FF-SR: its hash, and the wave of its bolt that goes back.
const QUIET: (u32, (u32, u16, u16)) = (0x2F82_4957, (422, 8, 50));
/// The lowest gain of a wave of the player's gun, and by how much the two sides may differ. Measured: 0.08 to 0.46, and 1.13.
const HERE: (f32, f32) = (0.06, 1.25);

/// Length of the first, faint part of a series (frames of the ring), in which a single click has shown its level; time of the last click of a series,
/// as the part goes back and as it snaps; and the time after which a sound is none.
const OPENS: u64 = 2 * FRAME as u64;
const LASTS: [u64; 2] = [3744, 2544];
const ENDS: u64 = 10 * FRAME as u64;
/// Levels in the title's mix: from this one on, a sound with that level in its first part is a single click; and the least that the next click of a
/// series reaches.
const SINGLE: f32 = 0.02;
const RISES: f32 = 0.008;
/// A sound is played in one hand only if its level in the other one is below this share, and in both if it is above the second one.
const ALONE: f32 = 0.25;
const ALIKE: f32 = 0.5;
/// For so long after a sound of the player's gun on the controller the waves are those of that gun (frames).
const OWN: u64 = 72_000;
/// Minimum time between two strokes in the same direction, and the latest at which a stroke is still felt after its sound (frames).
const APART: u64 = 24_000;
const LATEST: i64 = 960;
/// A series that begins within this time of a snap belongs to it (frames).
const BESIDE: u64 = 7200;

/// Whether the waves are listened to now.
static LISTENS: AtomicBool = AtomicBool::new(false);

pub(super) fn listens() -> bool {
    LISTENS.load(Relaxed)
}

/// For ahead.rs: whether the beginning of this sound is needed.
pub(super) fn wants(what: What) -> bool {
    listens() && matches!(what, What::Bank(bank) if BANKS.contains(&bank))
}

/// Whether the player holds a gun with which nothing else is going on.
fn free() -> bool {
    crate::title::gun().1 && !crate::title::driving() && !crate::ammo::loading() && !strokes::works()
}

/// The time at which the part reaches its stop (frames of the ring), if this is one of these waves, and it is heard as that of the player is.
fn stop(told: &Told, waves: &[(u32, u16, u16)]) -> Option<u64> {
    let of = waves.iter().find(|of| told.began != 0 && (What::Bank(of.0), of.1) == (told.what, told.wave))?;
    let [left, right] = ahead::gains(told.id, told.run, told.began)?;
    if left.min(right) < HERE.0 || left.max(right) > HERE.1 * left.min(right) {
        return None;
    }
    // A sound that plays more slowly has longer windows.
    Some(told.began + (48.0 * f32::from(of.2) * told.step / ahead::LOOK as f32) as u64)
}

/// What a sound on the controller is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Is {
    /// It is not known yet.
    Open,
    /// A series: 0 as the part goes back, 1 as it snaps forward.
    Series(usize),
    Other,
}

fn judge(sound: &Begun, now: u64) -> Is {
    let ([left, right], age) = (sound.loud(), now.saturating_sub(sound.at));
    if age < OPENS {
        return Is::Open;
    }
    let grows = sound.grew() - sound.at >= OPENS;
    match left.max(right) {
        top if top >= SINGLE && !grows => Is::Other,
        _ if left < ALONE * right => Is::Series(1),
        top if top >= RISES && grows && left > ALIKE * right && right > ALIKE * left => Is::Series(0),
        _ if age < ENDS => Is::Open,
        _ => Is::Other,
    }
}

/// Used on the sound thread.
pub(super) struct Rack {
    told: ahead::Reader,
    clicks: heard::Reader,
    /// Sounds on the controller of which it is not known yet what they are; and the times of snaps that are heard, of which it is not known yet
    /// whether they are those of the player (frames of the ring; 0: none).
    waits: [Option<Begun>; 6],
    heard: [u64; 4],
    pushes: Pushes,
    metal: Grains,
    /// Time of the last sound of the player's gun on the controller, and of the last stroke back and forward (frames of the ring; 0: none).
    own: u64,
    last: [u64; 2],
    /// Number of strokes since the last call of [`Rack::told`]: back, forward by a wave, forward by a series.
    made: [u32; 3],
}

impl Rack {
    pub(super) fn new() -> Self {
        LISTENS.store(false, Relaxed);
        Self { told: ahead::Reader::new(), clicks: heard::Reader::new(), waits: [None; 6], heard: [0; 4], pushes: Pushes::new(), metal: Grains::new(3), own: 0, last: [0; 2], made: [0; 3] }
    }

    /// Called before each block, whose first frame is the frame `from` of the ring. `strong`: the configured strength of handling a gun; 0: off, or
    /// the player's hands have no gun.
    pub(super) fn hears(&mut self, from: u64, strong: f32) {
        self.step(from, RING.got(), if strong > 0.0 && free() { strong } else { 0.0 });
    }

    /// `now`: the end of the last frame of the title's mixer.
    fn step(&mut self, from: u64, now: u64, strong: f32) {
        let on = strong > 0.0;
        if LISTENS.swap(on, Relaxed) != on {
            (self.told, self.clicks) = (ahead::Reader::new(), heard::Reader::new());
            (self.waits, self.heard, self.own) = ([None; 6], [0; 4], 0);
        }
        if !on {
            return;
        }
        let at = from + scenes::sooner();
        while let Some(sound) = self.clicks.next() {
            match sound.what {
                _ if sound.kind != Kind::Handling => continue,
                CLICK => {
                    if let Some(to) = self.waits.iter_mut().find(|to| to.is_none()) {
                        *to = Some(sound);
                    }
                }
                What::Bank(bank) if BANKS.contains(&bank) => {
                    if (bank, sound.wave) == (BACK.0, BACK.1) {
                        self.made[0] += u32::from(self.works(0, sound.at + 48 * u64::from(BACK.2), at, strong));
                    }
                }
                _ => continue,
            }
            self.own = sound.at.max(1);
        }
        while let Some(told) = self.told.next() {
            if let Some(stop) = stop(&told, &SNAPS).filter(|stop| !self.heard.contains(stop)) {
                self.heard.rotate_right(1);
                self.heard[0] = stop;
            } else if crate::title::gun().0 == QUIET.0 && let Some(stop) = stop(&told, &[QUIET.1]) {
                self.made[0] += u32::from(self.works(0, stop, at, strong));
                self.own = told.began;
            }
        }
        for i in 0..self.heard.len() {
            let stop = self.heard[i];
            if stop != 0 && self.own != 0 && stop < self.own + OWN {
                self.made[1] += u32::from(self.works(1, stop, at, strong));
                self.heard[i] = 0;
            }
        }
        for i in 0..self.waits.len() {
            let Some(sound) = self.waits[i] else { continue };
            match judge(&sound, now) {
                Is::Open => continue,
                Is::Series(0) if self.last[1] != 0 && self.last[1].abs_diff(sound.at) < BESIDE => {}
                Is::Series(nth) => {
                    let made = self.works(nth, sound.at + LASTS[nth], at, strong);
                    self.made[2 * nth] += u32::from(made);
                }
                Is::Other => {}
            }
            self.waits[i] = None;
        }
    }

    /// Schedules the stroke `nth` with its stop at the time `stop`, unless it is there already. `at`: the time of the next block.
    fn works(&mut self, nth: usize, stop: u64, at: u64, strong: f32) -> bool {
        let after = stop as i64 - at as i64;
        if self.last[nth] != 0 && self.last[nth].abs_diff(stop) < APART || after < -LATEST {
            return false;
        }
        self.last[nth] = stop;
        let stroke: &Stroke = &strokes::RACK[nth];
        stroke.strikes(&mut self.pushes, &mut self.metal, after as i32, strong);
        true
    }

    /// Summary for the log since the last call. None: nothing was worked.
    pub(super) fn told(&mut self) -> Option<String> {
        let [back, heard, late] = std::mem::take(&mut self.made);
        (back + heard + late > 0).then(|| format!("guns worked by hand: {back}x back, {}x forward, {late} of these without a known sound", heard + late))
    }

    /// Adds the strokes to a part of the block, and returns their level now or soon (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        let loud = self.pushes.loudest() / LOUDER;
        self.pushes.add(to, 1.0 / LOUDER);
        self.metal.add(to, 1.0 / LOUDER);
        loud
    }
}

#[cfg(test)]
mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::push::tests::played;
    use super::super::rain::RATE;
    use super::super::{felt, latency};
    use super::*;
    use crate::title::as_if;
    use crate::trigger::group;

    const RIFLE: (u32, u32) = (0x298d_4e30, group::RIFLE);
    const PISTOL: (u32, u32) = (0x362c_337e, group::PISTOL);
    /// What the title plays on the controller: the level in each of its frames, and whether the left hand has it as well.
    type Clicks = (&'static [f32], bool);
    /// A part that goes back, one that snaps forward, and a hand at the grip, as measured in the title's mix.
    const BACK_CLICKS: Clicks = (&[0.0026, 0.0020, 0.0, 0.0, 0.0008, 0.0133, 0.0042, 0.0, 0.0, 0.0261, 0.0148, 0.0006, 0.0, 0.0025, 0.0294, 0.0100], true);
    const SNAP_CLICKS: Clicks = (&[0.0034, 0.0055, 0.0, 0.0, 0.0014, 0.0656, 0.0220, 0.0, 0.0, 0.1888, 0.2738, 0.0129], false);
    const GRIP: Clicks = (&[0.0014, 0.0820, 0.0225], true);
    const DRAWN: Clicks = (&[0.0005, 0.2942, 0.1166, 0.0144, 0.0456, 0.0006], false);

    /// What plays: a wave of a bank with the time of its beginning (s), or clicks for the controller, or a wave that the controller gets as well.
    enum Plays {
        Heard(f32, u32, u16),
        /// The same at another place, with this level left and right.
        There(f32, u32, u16, [f32; 2]),
        Clicks(f32, Clicks),
        Both(f32, u32, u16),
    }
    use Plays::*;

    /// The signal in both hands while these sounds play, by the time at which they are heard, for a player with this gun.
    fn felt_of(gun: (u32, u32), sounds: &[Plays], strong: f32) -> Vec<[f32; 2]> {
        const SECONDS: f32 = 2.4;
        let _title = title();
        as_if(false, gun, [None; 2]);
        latency::reset(30.0);
        let mut rack = Rack::new();
        let sooner = scenes::sooner() as usize;
        let mut heard: Vec<_> = sounds.iter().zip(80..).filter_map(|(plays, id)| {
            let (at, bank, wave, gains) = match plays {
                Heard(at, bank, wave) | Both(at, bank, wave) => (*at, *bank, *wave, [0.20, 0.21]),
                There(at, bank, wave, gains) => (*at, *bank, *wave, *gains),
                Clicks(..) => return None,
            };
            Some((at, gains, Player::one(id, What::Bank(bank), vec![0.2; 7200]).numbered(wave)))
        }).collect();
        let (begin, mut fed, mut all) = (RING.got(), RING.got(), vec![[0.0; 2]; sooner]);
        while RING.got() < begin + (SECONDS * RATE) as u64 {
            let now = (RING.got() - begin) as f32 / RATE;
            heard.iter_mut().filter(|(at, ..)| now >= *at).for_each(|(_, gains, player)| _ = player.frame(*gains));
            for (plays, id) in sounds.iter().zip(740..) {
                let (at, what, wave, levels, both) = match plays {
                    Clicks(at, (levels, both)) => (at, CLICK, 8076, *levels, *both),
                    Both(at, bank, wave) => (at, What::Bank(*bank), *wave, &[0.3; 28][..], true),
                    Heard(..) | There(..) => continue,
                };
                if now >= *at && let Some(level) = levels.get(((now - at) * RATE) as usize / FRAME) {
                    heard::plays(id, what, wave.into(), [if both { *level } else { 0.0 }, *level], RING.got(), || (Kind::Handling, 290.0));
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                rack.hears(fed, strong);
                rack.add(&mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 240;
            }
        }
        rack.hears(fed, 0.0);
        (0..3).for_each(|_| { ahead::frame([0; 3], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        as_if(false, (0, 0), [None; 2]);
        assert!(!listens() && all.iter().flatten().all(|x| x.abs() <= 1.0));
        all
    }

    /// The pushes of the shell: when they peak (ms), their acceleration (m/s², positive: backwards), and the share of the left hand.
    fn pushes(all: &[[f32; 2]]) -> Vec<(i32, f64, f32)> {
        let shell = played(&all.iter().map(|x| 0.5 * (x[0] + x[1])).collect::<Vec<_>>());
        let mut is: Vec<(usize, f64)> = vec![];
        for (i, &x) in shell.iter().enumerate().filter(|(_, x)| x.abs() > 0.5) {
            match is.last_mut() {
                Some((at, top)) if i - *at < 4800 => if x.abs() > top.abs() { (*at, *top) = (i, x) },
                _ => is.push((i, x)),
            }
        }
        is.into_iter().map(|(at, x)| {
            let [left, right] = [0, 1].map(|hand| all[at.saturating_sub(1200)..(at + 480).min(all.len())].iter().fold(0.0f32, |top, y| top.max(y[hand].abs())));
            (at as i32 / 48, x, left / (left + right))
        }).collect()
    }

    /// Back in the left hand at the last click of the series, forward in the right one as the wave is loudest, and nothing of the hands at the grip.
    /// Both are over at once.
    #[test]
    fn a_checked_chamber_goes_back_and_snaps_forward() {
        let rifle = [Clicks(0.300, BACK_CLICKS), Heard(0.305, 422, 49), Heard(0.860, 422, 73), Heard(0.890, 422, 83), Clicks(0.903, SNAP_CLICKS), Clicks(1.390, GRIP)];
        let pistol = [Clicks(0.050, GRIP), Both(0.300, 423, 15), Both(0.860, 423, 3), Clicks(0.887, SNAP_CLICKS)];
        for (gun, sounds, at) in [(RIFLE, &rifle[..], [378, 918]), (PISTOL, &pistol[..], [362, 921])] {
            let all = felt_of(gun, sounds, 1.0);
            let is = pushes(&all);
            let hands = |hand: usize| felt::levels(&all.iter().map(|x| x[hand]).collect::<Vec<_>>(), 3);
            let top = |hand: usize, from: i32| hands(hand)[(from - 40) as usize..(from + 60) as usize].iter().fold(0.0f32, |top, db| top.max(*db));
            println!("{is:.2?}; {:.1?}", at.map(|at| [top(0, at), top(1, at)]));
            assert_eq!(is.len(), 2, "{is:.2?}");
            for (push, at) in is.iter().zip(at) {
                assert!((push.0 - at).abs() <= 10, "{is:.2?}");
            }
            assert!((0.7..1.3).contains(&is[0].1) && (-1.7..-0.9).contains(&is[1].1) && is[0].2 > 0.55 && is[1].2 < 0.40, "{is:.2?}");
            assert!((29.0..33.0).contains(&top(0, at[0])) && (32.0..36.0).contains(&top(1, at[1])) && (at[0] + 100..at[1] - 80).all(|ms| hands(0)[ms as usize].max(hands(1)[ms as usize]) < 10.0));
        }
    }

    /// A pistol that is drawn: the hand takes hold of the slide, which then snaps once. A gun whose wave is not known snaps with the title's series.
    #[test]
    fn a_drawn_gun_and_an_unknown_one() {
        let drawn = pushes(&felt_of(PISTOL, &[Clicks(0.100, DRAWN), Clicks(0.300, GRIP), Both(0.790, 423, 23), Clicks(0.817, SNAP_CLICKS)], 1.0));
        assert!(drawn.len() == 1 && (drawn[0].0 - 851).abs() <= 10 && drawn[0].1 < -0.9, "{drawn:.2?}");
        let unknown = pushes(&felt_of(RIFLE, &[Clicks(0.300, BACK_CLICKS), Heard(0.860, 422, 300), Clicks(0.900, SNAP_CLICKS)], 1.0));
        assert!(unknown.len() == 2 && (unknown[1].0 - 953).abs() <= 10 && unknown[1].1 < -0.9, "{unknown:.2?}");
    }

    /// The rifle with which the controller gets nothing as the bolt goes back, and the second series in both hands.
    #[test]
    fn the_quiet_rifle_has_both_strokes() {
        let sounds = [Heard(0.300, 422, 8), Heard(0.860, 422, 19), Clicks(0.908, BACK_CLICKS), Clicks(1.390, GRIP)];
        let is = pushes(&felt_of((QUIET.0, group::SNIPER), &sounds, 1.0));
        assert!(is.len() == 2 && (is[0].0 - 350).abs() <= 10 && is[0].1 > 0.7 && (is[1].0 - 952).abs() <= 10 && is[1].1 < -0.9, "{is:.2?}");
        // Another rifle has the series of the bolt that goes back, and its wave does not count.
        let is = pushes(&felt_of(RIFLE, &sounds, 1.0));
        assert!(is.len() == 1 && (is[0].0 - 952).abs() <= 10 && is[0].1 < -0.9, "{is:.2?}");
    }

    /// Nothing for the gun of somebody else, a gun that is drawn, a hand at the grip, a reload, a vehicle, and with the effect switched off.
    #[test]
    fn nothing_else_is_a_stroke() {
        let none = |gun, sounds: &[Plays], strong| assert!(felt_of(gun, sounds, strong).iter().flatten().all(|x| *x == 0.0));
        none(RIFLE, &[Heard(0.300, 422, 49), Heard(0.860, 422, 73)], 1.0);
        // Somebody else at one side, and further away, right after the player's hand was at the grip.
        none(RIFLE, &[Clicks(0.300, GRIP), There(0.860, 422, 73, [0.10, 0.25]), There(1.500, 422, 44, [0.04, 0.04])], 1.0);
        none(RIFLE, &[Clicks(0.300, GRIP), Clicks(0.700, DRAWN), Clicks(1.000, GRIP), Heard(1.200, 422, 28)], 1.0);
        none(RIFLE, &[Clicks(0.300, BACK_CLICKS), Heard(0.860, 422, 73)], 0.0);
        none((0, 0), &[Clicks(0.300, BACK_CLICKS), Heard(0.860, 422, 73)], 1.0);
    }

    /// The strength follows the option for handling a gun, within the range of the actuators.
    #[test]
    fn the_configured_strength_applies() {
        let top = |strong: f32| felt_of(RIFLE, &[Clicks(0.300, BACK_CLICKS), Heard(0.860, 422, 73)], strong).iter().flatten().fold(0.0f32, |top, x| top.max(x.abs()));
        let [half, whole] = [0.5, 1.0].map(top);
        assert!((whole / half - 2.0).abs() < 0.05 && (0.2..=0.6).contains(&whole), "{half} {whole}");
    }
}
