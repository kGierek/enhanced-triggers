//! Contacts of the player's vehicle as they sound: another vehicle at the front, at a side or at the rear, a wall, a barrier along
//! which it scrapes, posts that it knocks over.
//!
//! The title plays up to 40 waves for such a contact, and gives those of the player's own vehicle to the controller as well, at a low
//! level (ahead.rs, `is_players`). Exactly these are rendered (waves.rs), at the level at which they are heard and for as long as they
//! last. They do not depend on whether the script notices the contact, nor on how hard it finds it.
//!
//! The range of the actuators is smaller than that of the title's mix: a faint contact is raised, and a loud one is limited
//! ([`Group::strength`]). The blow of crash.rs remains, as the actuators need a pulse of low frequency for the weight of an impact; under
//! it the sounds are lowered.

use super::LOUDER;
use super::ahead;
use super::grain;
use super::heard::What;
use super::rain::{RATE, mix};
use super::waves::{self, Began, Piece, Sounds};

/// The sounds of the body of a vehicle, and of posts, signs, cones, fences and barriers, which are plastic (572) or metal.
const BANKS: [u32; 36] = [
    39, 257, 532, 535, 536, 572, 575, 576, 603, 670, 692, 697, 701, 704, 706, 707, 711, 712, 718, 753, 883, 884, 885, 1500, 1501, 1502, 1503, 1509, 1514, 1561, 1600, 1601, 1637, 1638, 1639, 1640,
];
/// How the sounds of one kind of contact are rendered.
#[derive(Clone, Copy)]
pub(super) struct Group {
    pub(super) tone: waves::Kind,
    /// The largest number of sounds at once: also those of others, which are not rendered, are kept until it is known whose they are.
    pub(super) voices: usize,
    /// Level of the sounds by ear (dB, see [`waves::Loudest`]), and the strength that is felt of them over 25 ms (dB above the
    /// perception threshold, felt.rs). Below the first value the strength falls by [`FALLS`] times the level.
    pub(super) heard: [f32; 2],
    pub(super) felt: [f32; 2],
    /// Time constant with which the gain rises again after a loud sound (s): the shorter it is, the longer a single hit lasts.
    pub(super) rises: f32,
    /// By how much a contact that goes on becomes weaker (dB), see [`TIRES`].
    pub(super) tires: f32,
    /// Highest peak to which the sounds are raised, 1 being the range of the actuators, to which they are then limited: the higher, the
    /// denser they are.
    pub(super) peaks: f32,
}
/// Posts of plastic have -36 to -27 dB, a scrape along a barrier -24 to -16, a light collision -12, and a hard one -6.
pub(super) const VEHICLE: Group = Group { tone: waves::CRASH, voices: 112, heard: [-36.0, -6.0], felt: [24.0, 41.0], rises: 0.150, tires: 4.0, peaks: PEAKS };

impl Group {
    /// The strength that sounds with this level by ear are given.
    fn strength(&self, heard: f32) -> f32 {
        let part = (heard - self.heard[0]) / (self.heard[1] - self.heard[0]);
        if part < 0.0 { self.felt[0] + FALLS * (heard - self.heard[0]) } else { mix(self.felt, part.min(1.0)) }
    }
}

/// How far ahead the sounds are examined (ms), and how often (s).
const AHEAD: usize = 80;
const EXAMINES: f32 = 0.020;
/// Up to this peak, 1 being the range of the actuators, what is left of earlier sounds is not felt: a new one has its own gain at once.
const LEFT: f32 = 0.02;
/// How much faster than the level by ear the strength of the faintest sounds falls.
const FALLS: f32 = 1.3;
/// Highest peak to which most sounds are raised: more would raise what is between the hits.
pub(super) const PEAKS: f32 = 2.5;
/// Level by ear of no sound at all (dB).
const SILENT: f32 = -120.0;
/// Level under a blow of crash.rs, relative to that after it.
const UNDER: f32 = 0.35;
/// Time constant with which the side changes (s).
const TURNS: f32 = 0.030;
/// Contact that goes on, as along a barrier, becomes weaker: the durations at which this begins and is complete (s). Strength from which on there is contact (dB), and how much faster than real time this duration decreases without it.
const TIRES: [f32; 2] = [0.8, 3.5];
const TOUCHES: f32 = 25.0;
const RESTS: f32 = 2.0;
/// Posts of plastic; and for how long after one of their sounds others are expected (s).
const PLASTIC: What = What::Bank(572);
const IN_A_ROW: f32 = 1.0;

/// The sounds that the vehicle makes without a contact as well, as its body shakes on uneven ground and is struck by what the wheels
/// throw. There they are rendered only from this strength on (dB), at which the body has hit the ground, until they are below the
/// second one.
const SHAKES: [u32; 14] = [257, 532, 536, 576, 670, 692, 697, 701, 704, 706, 707, 711, 884, 885];
const HITS: [f32; 2] = [28.0, 16.0];

fn shakes(what: What) -> bool {
    matches!(what, What::Bank(bank) if SHAKES.contains(&bank))
}

/// The body of a damaged vehicle rattles for as long as the vehicle moves, on any ground: up to 16 sounds a second of these banks, which
/// are also those of a contact. The last two are of small stones and drops that hit the body.
const RATTLES: [u32; 6] = [704, 883, 884, 885, 1600, 1601];
/// The script does not report every contact, but such a one ends soon: without a report these sounds are rendered for this time (s). A
/// vehicle that sounds for longer rattles, which is not rendered.
const RATTLING: f32 = 2.0;
/// For how long its body then has to be silent before it no longer counts as rattling, relative to the duration of the rattle, and the
/// range of that (s): a contact that was mistaken for a rattle is forgotten soon, a damaged vehicle that waits is not.
const FORGETS: (f32, [f32; 2]) = (4.0, [10.0, 90.0]);
/// Time in which a rattle fades out (s), and the longest gap between two sounds of one (s).
const FADES_OUT: f32 = 0.35;
const GAP: f32 = 0.5;
/// For how long other sounds of a contact tell that there is one (s).
const TELLS: f32 = 0.6;

fn rattles(what: What) -> bool {
    matches!(what, What::Bank(bank) if RATTLES.contains(&bank))
}

/// The sounds of the body of a vehicle that touches nothing.
struct Rattle {
    /// For how long there have been such sounds, and for how long there have been none since (s).
    lasts: f32,
    silent: f32,
    /// Whether the vehicle rattles, and for how long it has done so (s); and the share of their strength that the sounds have now (0 to 1).
    known: bool,
    long: f32,
    share: f32,
    /// For the log: for how long they were not rendered (s).
    told: f32,
}

impl Rattle {
    const NONE: Self = Self { lasts: 0.0, silent: 0.0, known: false, long: 0.0, share: 1.0, told: 0.0 };

    /// `dt` seconds later. `free`: the vehicle touches nothing; `sounds`: whether its body sounds.
    fn goes_on(&mut self, dt: f32, free: bool, sounds: bool) {
        if !free {
            (self.lasts, self.silent, self.share) = (0.0, 0.0, 1.0);
            return;
        }
        if sounds {
            (self.lasts, self.silent) = (self.lasts + dt, 0.0);
            self.known |= self.lasts > RATTLING;
            if self.known {
                (self.long, self.told) = (self.long + dt, self.told + dt);
            }
        } else {
            self.silent += dt;
            self.lasts = if self.silent > GAP { 0.0 } else { self.lasts };
            if self.silent > (FORGETS.0 * self.long).clamp(FORGETS.1[0], FORGETS.1[1]) {
                (self.known, self.long) = (false, 0.0);
            }
        }
        self.share = if self.known { (self.share - dt / FADES_OUT).max(0.0) } else { 1.0 };
    }
}

/// Whether a sound belongs to a contact.
pub(super) fn of(what: What) -> bool {
    matches!(what, What::Bank(bank) if BANKS.binary_search(&bank).is_ok())
}

/// Whether it is one of the player's own vehicle.
pub(super) fn is_own(what: What, id: u16, run: u16) -> bool {
    of(what) && ahead::is_players(id, run)
}

pub(super) struct Contacts {
    group: Group,
    sounds: Sounds,
    /// The gain that the sounds are given now, and the one according to the last examination; and the time since that (s).
    gain: f32,
    to: f32,
    examined: f32,
    many: usize,
    begun: u32,
    /// Where the contact is (-1: left, 1: right).
    side: f32,
    /// The vehicle is on unpaved ground, and has not touched anything for a while; whether its body has hit the ground.
    pub(super) shakes: bool,
    hits: bool,
    /// The vehicle touches nothing, and what follows its last impact is over; and the sounds that its body makes nevertheless.
    pub(super) free: bool,
    rattle: Rattle,
    /// Time since the last sound of a contact that does not belong to a rattle (s).
    others: f32,
    /// Strength of what is rendered now (dB); for how long there has been contact, and since when none of the sounds was that of
    /// plastic (s).
    felt: f32,
    lasts: f32,
    plastic: f32,
    /// Level of it by ear (dB).
    heard: f32,
}

impl Contacts {
    pub(super) fn new(group: Group) -> Self {
        Self { group, sounds: Sounds::new(group.tone, group.voices), gain: 0.0, to: 0.0, examined: 0.0, many: 0, begun: 0, side: 0.0, shakes: false, hits: false, free: false, rattle: Rattle::NONE, others: 9.0, felt: 0.0, lasts: 0.0, plastic: IN_A_ROW, heard: SILENT }
    }

    pub(super) fn takes(&mut self, piece: &Piece) {
        self.sounds.takes(piece);
    }

    /// Renders the sounds in the way of this group from now on, with a new gain.
    pub(super) fn sets(&mut self, group: Group) {
        self.sounds.sets(group.tone);
        (self.group, self.gain, self.to, self.examined) = (group, 0.0, 0.0, EXAMINES);
    }

    /// Decides which sounds are rendered from now on, before [`Contacts::turn`] does. `at`: as there.
    pub(super) fn begins(&mut self, at: u64, mut is: impl FnMut(&Began) -> bool) {
        self.sounds.begins(at, |sound| is(sound).then_some([1.0; 2]));
    }

    /// Called before each block of `frames`, whose first one renders the time `at` of the title's mix. `strong`: the configured
    /// strength, 0 if they are off; `under`: the share of a blow that is over (0 to 1); `side`: where the contact is; `is`: whether a
    /// sound is to be rendered.
    pub(super) fn turn(&mut self, at: u64, frames: usize, strong: f32, under: f32, side: f32, mut is: impl FnMut(&Began) -> bool) {
        let took = frames as f32 / RATE;
        self.side += (side - self.side) * (took / TURNS).min(1.0);
        let mut share = |sound: &Began| (strong > 0.0 && is(sound)).then_some([1.0; 2]);
        self.sounds.begins(at, &mut share);
        let many = self.sounds.plays();
        let anew = self.sounds.begun() != self.begun;
        self.examined += took;
        self.plastic = if self.sounds.has(PLASTIC) { 0.0 } else { self.plastic + took };
        self.lasts = (self.lasts + if self.felt > TOUCHES && self.rattle.share > 0.0 { took } else { -RESTS * took }).clamp(0.0, TIRES[1]);
        if many == 0 {
            (self.to, self.gain, self.felt, self.hits, self.heard) = (0.0, 0.0, 0.0, false, SILENT);
        } else if many != self.many || anew || self.examined >= EXAMINES {
            self.examined = 0.0;
            let loudest = self.sounds.loudest(AHEAD);
            self.heard = loudest.heard;
            self.felt = self.group.strength(loudest.heard);
            self.hits = self.felt >= HITS[usize::from(self.hits)];
            if self.shakes && !self.hits && self.sounds.all(shakes) {
                (self.felt, self.to) = (0.0, 0.0);
            } else {
                self.to = 10f32.powf((self.felt - loudest.felt) / 20.0).min(self.group.peaks / loudest.peak.max(1e-6));
            }
        }
        (self.many, self.begun) = (many, self.sounds.begun());
        self.others = if many > 0 && !self.sounds.all(rattles) { 0.0 } else { self.others + took };
        self.rattle.goes_on(took, self.free && self.others > TELLS, many > 0);
        self.gain = if self.to < self.gain || self.gain == 0.0 || anew && self.sounds.level() * LOUDER < LEFT { self.to } else { self.gain + (self.to - self.gain) * (took / self.group.rises).min(1.0) };
        let [from, to] = TIRES;
        let less = 10f32.powf(-self.group.tires * ((self.lasts - from) / (to - from)).clamp(0.0, 1.0) / 20.0);
        let gain = self.gain * less * strong * mix([UNDER, 1.0], under.clamp(0.0, 1.0).powi(4)) * self.rattle.share;
        self.sounds.turn(at, frames, &mut share, grain::hands(self.side).map(|hand| hand * gain));
    }

    /// What is rendered now, over 25 ms, before the configured strength is applied: its level by ear, and its strength (dB).
    pub(super) fn now(&self) -> [f32; 2] {
        [self.heard, self.felt]
    }

    /// Changes the upper limit of the levels by ear ([`Group::heard`]), and the lower one by as much.
    pub(super) fn up_to(&mut self, top: f32) {
        self.group.heard = [self.group.heard[0] + top - self.group.heard[1], top];
    }

    /// Whether any is rendered.
    pub(super) fn plays(&self) -> bool {
        self.many > 0
    }

    /// By how much they replace the generated effects of contact (0 to 1).
    pub(super) fn share(&self) -> f32 {
        ((self.felt - 12.0) / 8.0).clamp(0.0, 1.0) * self.rattle.share
    }

    /// The player has left the vehicle.
    pub(super) fn leaves(&mut self) {
        self.rattle = Rattle { told: self.rattle.told, ..Rattle::NONE };
    }

    /// Summary for the log since the last call; None: the vehicle did not rattle.
    pub(super) fn told(&mut self) -> Option<String> {
        let long = std::mem::take(&mut self.rattle.told);
        (long > 0.1).then(|| format!("its body rattled for {long:.1} s without a contact, not rendered"))
    }

    /// Whether the vehicle strikes objects of plastic at the moment.
    pub(super) fn plastic(&self) -> bool {
        self.plastic < IN_A_ROW
    }

    /// Level of the last block, at the level of the title's mix.
    pub(super) fn level(&self) -> f32 {
        self.sounds.level()
    }

    /// Adds the sounds to a part of the block, at the level of the title's mix.
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) {
        self.sounds.add(to, 1.0);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::ahead::tests::{Player, title};
    use super::super::{FRAME, LOUDER, RING, felt, latency};
    use super::*;

    pub(crate) const METAL: What = What::Bank(704);

    /// Sheet metal that is struck: hits at these times (s) with these levels, each of which decays within 60 ms, over a noise.
    pub(crate) fn clangs(seconds: f32, noise: f32, all: &[(f32, f32)]) -> Vec<f32> {
        let mut dice = super::super::grain::Grains::new(11).dice;
        let of = |after: f32, by: f32| {
            let tone: f32 = [92.0, 141.0, 213.0, 1240.0].iter().map(|hz| (std::f32::consts::TAU * hz * after).sin()).sum();
            if after < 0.0 { 0.0 } else { 0.25 * tone * by * (-after / 0.06).exp() }
        };
        (0..(seconds * RATE) as usize).map(|i| noise * (2.0 * dice.roll() - 1.0) + all.iter().map(|(at, by)| of(i as f32 / RATE - at, *by)).sum::<f32>()).collect()
    }

    /// A voice: its start (s), its sound, its wave, its gain, and whether the title gives it to the controller as well.
    pub(crate) type Sound = (f32, What, Vec<f32>, f32, bool);

    /// Plays these voices for `seconds`; `renders` is called for each block of 5 ms with its first frame, and returns it. The result is
    /// the output at the actuators.
    pub(crate) fn plays(seconds: f32, sounds: Vec<Sound>, mut renders: impl FnMut(u64, &mut [[f32; 2]])) -> Vec<[f32; 2]> {
        let (from, mut fed, mut all) = (RING.got(), RING.got(), vec![]);
        let mut players: Vec<_> = sounds.into_iter().enumerate().map(|(i, (at, what, wave, gain, pad))| (at, gain, pad, Player::one(500 + i as u16, what, wave))).collect();
        while RING.got() < from + (seconds * RATE) as u64 {
            let now = (RING.got() - from) as f32 / RATE;
            for (i, (at, gain, pad, player)) in players.iter_mut().enumerate() {
                if now >= *at {
                    if *pad {
                        ahead::on_pad(500 + i as u16);
                    }
                    player.frame([*gain; 2]);
                }
            }
            ahead::frame([1, 0, 0], true);
            RING.push(&[0.0; FRAME], &[0.0; FRAME]);
            while fed + 480 <= RING.got() {
                let mut block = [[0.0; 2]; 240];
                renders(fed, &mut block);
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
                fed += 240;
            }
        }
        all
    }

    /// The same for the contacts of a vehicle. `under`: the share of a blow that is over at each time (s). Returns the output, and the
    /// contacts at the end.
    fn felt_of(seconds: f32, sounds: Vec<Sound>, under: impl Fn(f32) -> f32, side: f32) -> (Vec<[f32; 2]>, Contacts) {
        let _title = title();
        latency::reset(20.0);
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        let mut debris = super::super::debris::Debris::new(3);
        _ = debris.turn(RING.got(), 240, 1.0, None, 0.0);
        ahead::frame([1, 0, 0], true);
        let (mut contacts, mut pieces, from) = (Contacts::new(VEHICLE), waves::Reader::new(), RING.got());
        contacts.shakes = SHAKEN.get();
        let all = plays(seconds, sounds, |at, block| {
            pieces.by_ref().for_each(|piece| contacts.takes(&piece));
            contacts.turn(at, block.len(), 1.0, under((at - from) as f32 / RATE), side, |sound| is_own(sound.what, sound.id, sound.run));
            contacts.add(block);
        });
        _ = debris.turn(RING.got(), 240, 0.0, None, 0.0);
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        (all, contacts)
    }

    thread_local! {
        /// See [`Contacts::shakes`].
        static SHAKEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn strong(of: &[[f32; 2]], hand: usize) -> Vec<f32> {
        felt::levels(&of.iter().map(|x| x[hand]).collect::<Vec<_>>(), 25)
    }

    fn most(of: &[f32], from: f32, to: f32) -> f32 {
        of[(1000.0 * from) as usize..(1000.0 * to) as usize].iter().copied().fold(f32::MIN, f32::max)
    }

    /// A hit that begins just as a faint sound ends is as strong as it is alone.
    #[test]
    fn a_hit_is_examined_as_soon_as_it_begins() {
        let hit = |at: f32| (at, METAL, clangs(0.3, 0.0, &[(0.0, 0.8)]), 0.7, true);
        let alone = most(&strong(&felt_of(0.8, vec![hit(0.4)], |_| 1.0, 0.0).0, 0), 0.35, 0.6);
        for late in 0..24 {
            let at = 0.38 + 0.003 * late as f32;
            let with = most(&strong(&felt_of(0.8, vec![(0.1, METAL, clangs(0.3, 0.01, &[]), 0.7, true), hit(at)], |_| 1.0, 0.0).0, 0), 0.35, 0.6);
            assert!((with - alone).abs() < 2.0, "{at}: {with}, alone {alone}");
        }
    }

    /// Each hit of the player's vehicle is felt at its time and for as long as it sounds; those of others are not.
    #[test]
    fn the_sounds_of_the_own_vehicle_are_rendered() {
        let hits = [(0.0, 0.8), (0.35, 0.6), (0.80, 0.7)];
        let (all, _) = felt_of(1.8, vec![(0.2, METAL, clangs(1.2, 0.004, &hits), 0.7, true)], |_| 1.0, 0.0);
        let felt = strong(&all, 0);
        assert!(all[..9500].iter().flatten().all(|x| *x == 0.0));
        for (at, _) in hits {
            assert!(most(&felt, 0.2 + at, 0.27 + at) > 30.0 && most(&felt, 0.2 + at, 0.27 + at) > felt[(1000.0 * (0.17 + at)) as usize] + 8.0, "{at}: {felt:?}");
        }
        assert!(most(&felt, 1.45, 1.75) < 10.0 && all.iter().flatten().all(|x| x.abs() <= 1.0));
        let (all, _) = felt_of(0.9, vec![(0.2, METAL, clangs(0.5, 0.004, &hits), 0.7, false), (0.2, What::Bank(45), clangs(0.5, 0.004, &hits), 0.7, true)], |_| 1.0, 0.0);
        assert!(all.iter().flatten().all(|x| *x == 0.0), "another vehicle, and the tyres");
    }

    /// The louder a contact is, the stronger it is felt, within the range of the actuators.
    #[test]
    fn the_strength_follows_the_loudness() {
        let of = |gain: f32| most(&strong(&felt_of(0.6, vec![(0.1, METAL, clangs(0.4, 0.01, &[(0.0, 0.8), (0.1, 0.7)]), gain, true)], |_| 1.0, 0.0).0, 0), 0.1, 0.45);
        let each = [0.03, 0.1, 0.3, 1.0].map(of);
        assert!(each.windows(2).all(|w| (3.0..12.0).contains(&(w[1] - w[0]))) && (12.0..24.0).contains(&each[0]) && (36.0..44.0).contains(&each[3]), "{each:?}");
        assert!((VEHICLE.strength(-36.0) - 24.0).abs() < 0.01 && VEHICLE.strength(-46.0) < 12.0 && VEHICLE.strength(0.0) == 41.0);
    }

    /// The blow of an impact has priority while it lasts, and a contact that goes on becomes weaker. It is stronger on its side.
    #[test]
    fn a_blow_has_priority_and_a_long_contact_becomes_weaker() {
        let scrape = || vec![(0.1, METAL, clangs(4.6, 0.30, &[]), 0.5, true)];
        let (all, contacts) = felt_of(4.6, scrape(), |t| ((t - 0.1) / 0.2).clamp(0.0, 1.0), 0.45);
        let (left, right) = (strong(&all, 0), strong(&all, 1));
        assert!(contacts.plays() && contacts.share() > 0.9 && !contacts.plastic());
        assert!(most(&right, 0.12, 0.20) < most(&right, 0.32, 0.8) - 5.0);
        let part = |of: &[f32], from: usize| { let mut of = of[from..from + 500].to_vec(); of.sort_by(f32::total_cmp); of[250] };
        assert!((2.5..5.5).contains(&(part(&right, 400) - part(&right, 3900))), "{} {}", part(&right, 400), part(&right, 3900));
        assert!((1.0..6.0).contains(&(part(&right, 500) - part(&left, 500))));
        assert!(felt_of(0.5, vec![(0.1, PLASTIC, clangs(0.3, 0.1, &[]), 0.1, true)], |_| 1.0, 0.0).1.plastic());
    }

    /// On unpaved ground the body rattles without a contact: this is not rendered, unless it hits the ground. A post is.
    #[test]
    fn a_body_that_rattles_is_no_contact() {
        let of = |shakes: bool, what: What, gain: f32| {
            SHAKEN.set(shakes);
            let (all, _) = felt_of(1.0, vec![(0.1, what, clangs(0.7, 0.002, &[(0.0, 0.8), (0.2, 0.3)]), gain, true)], |_| 1.0, 0.0);
            SHAKEN.set(false);
            strong(&all, 0)
        };
        let [rattle, hit] = [0.05, 0.5].map(|gain| [false, true].map(|shakes| of(shakes, METAL, gain)));
        assert!((17.0..HITS[0]).contains(&most(&rattle[0], 0.1, 0.4)) && most(&rattle[1], 0.0, 0.9) < 0.0, "{} {}", most(&rattle[0], 0.1, 0.4), most(&rattle[1], 0.0, 0.9));
        // Including its end, which is weaker than that.
        let apart = hit[0].iter().zip(&hit[1]).filter(|(all, _)| **all > HITS[1] + 4.0).fold(0.0f32, |most, (a, b)| most.max((a - b).abs()));
        assert!(most(&hit[1], 0.1, 0.4) > 32.0 && apart < 0.5, "{} {apart}", most(&hit[1], 0.1, 0.4));
        assert_eq!(of(false, PLASTIC, 0.05), of(true, PLASTIC, 0.05));
    }

    /// The strength in the left hand of these sounds of a vehicle, which touches something as long as `touches` says so at a time (s).
    fn driven(seconds: f32, sounds: Vec<Sound>, touches: impl Fn(f32) -> bool) -> (Vec<f32>, Contacts) {
        let _title = title();
        latency::reset(20.0);
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        let mut debris = super::super::debris::Debris::new(3);
        _ = debris.turn(RING.got(), 240, 1.0, None, 0.0);
        ahead::frame([1, 0, 0], true);
        let (mut contacts, mut pieces, from) = (Contacts::new(VEHICLE), waves::Reader::new(), RING.got());
        let all = plays(seconds, sounds, |at, block| {
            pieces.by_ref().for_each(|piece| contacts.takes(&piece));
            contacts.free = !touches((at - from) as f32 / RATE);
            contacts.turn(at, block.len(), 1.0, 1.0, 0.0, |sound| is_own(sound.what, sound.id, sound.run));
            contacts.add(block);
        });
        _ = debris.turn(RING.got(), 240, 0.0, None, 0.0);
        (0..3).for_each(|_| { ahead::frame([0, 0, 0], true); RING.push(&[0.0; FRAME], &[0.0; FRAME]) });
        latency::reset(0.0);
        (strong(&all, 0), contacts)
    }

    /// The body of a damaged vehicle: 14 sounds a second from the first time to the second one (s), at irregular intervals.
    fn rattle(from: f32, to: f32) -> Vec<Sound> {
        let mut dice = super::super::grain::Grains::new(29).dice;
        let (mut at, mut all) = (from, vec![]);
        while at < to {
            let bank = [704, 885, 704, 884][(4.0 * dice.roll()) as usize % 4];
            all.push((at, What::Bank(bank), clangs(0.3, 0.02, &[(0.0, 0.2 + 0.2 * dice.roll())]), 0.12, true));
            at += (0.4 + 1.2 * dice.roll()) / 14.0;
        }
        all
    }

    /// The body of a damaged vehicle rattles for as long as it moves: this is felt for a moment only, and not again after a pause. A contact
    /// in between is felt as before.
    #[test]
    fn a_damaged_vehicle_is_not_felt_all_the_time() {
        let share = |of: &[f32], from: f32, to: f32| { let of = &of[(1000.0 * from) as usize..(1000.0 * to) as usize]; of.iter().filter(|db| **db > 15.0).count() as f32 / of.len() as f32 };
        let sounds = || rattle(0.2, 5.5).into_iter().chain(rattle(6.5, 8.0)).collect::<Vec<_>>();
        let (free, contacts) = driven(8.3, sounds(), |t| (4.5..4.8).contains(&t));
        let (held, _) = driven(8.3, sounds(), |_| true);
        assert!([(0.4, 5.5), (6.6, 7.9)].iter().all(|&(from, to)| share(&held, from, to) > 0.5), "{} {}", share(&held, 0.4, 5.5), share(&held, 6.6, 7.9));
        assert!(free[..2100].iter().zip(&held).all(|(a, b)| (a - b).abs() < 0.1), "it begins like a contact");
        assert!(most(&free, 2.8, 4.45) < 5.0 && most(&free, 4.5, 4.8) > 24.0 && most(&free, 5.25, 8.2) < 5.0, "{} {} {}", most(&free, 2.8, 4.45), most(&free, 4.5, 4.8), most(&free, 5.25, 8.2));
        assert!(contacts.rattle.known && contacts.share() == 0.0);
    }

    /// A vehicle that waits for a while still rattles afterwards; one that was only mistaken for such a one, or has been repaired, does not.
    #[test]
    fn a_rattle_is_forgotten() {
        let after = |rattles: f32, waits: f32| {
            let mut is = Rattle::NONE;
            let mut goes = |seconds: f32, sounds: bool| (0..(200.0 * seconds) as u32).for_each(|_| is.goes_on(0.005, true, sounds));
            goes(rattles, true);
            goes(waits, false);
            is.known
        };
        assert_eq!([after(1.9, 1.0), after(3.0, 8.0), after(3.0, 11.0), after(30.0, 60.0), after(30.0, 95.0)], [false, true, false, true, false]);
    }

    /// A contact that the script does not report is felt if it ends soon, and a post in any case.
    #[test]
    fn a_short_contact_is_felt_without_a_report() {
        let hits = || vec![(0.2, METAL, clangs(0.9, 0.004, &[(0.0, 0.8), (0.4, 0.6)]), 0.5, true)];
        let ([seen, unseen], post) = ([true, false].map(|touches| driven(1.3, hits(), |_| touches).0), driven(4.0, (0..14).map(|i| (0.2 + 0.25 * i as f32, PLASTIC, clangs(0.2, 0.0, &[(0.0, 0.7)]), 0.4, true)).collect(), |_| false).0);
        assert!(seen.iter().zip(&unseen).all(|(a, b)| (a - b).abs() < 0.1) && most(&seen, 0.15, 0.4) > 28.0);
        assert!(most(&post, 3.3, 3.7) > 24.0, "{}", most(&post, 3.3, 3.7));
    }

    /// The title's own copy of such a sound on the pad is muted while they are rendered.
    #[test]
    fn a_contact_is_rendered_once() {
        use super::super::{debris, kinds::Kind, level};
        let _title = title();
        crate::settings::read_for_tests("haptics_feel = clear\r\n");
        let own = || {
            [572, 883, 1509, 1640, 45, 885].map(|bank| {
                level::begins(3990, What::Bank(bank), Kind::Other, 0.3, 500.0);
                level::step(3990, false, &[0.3; FRAME], 0.3, [1.0; 2], &mut [0.0; FRAME]).is_some_and(|frame| frame.by[0] > 0.0)
            })
        };
        let mut all = debris::Debris::new(3);
        assert_eq!(own(), [true; 6]);
        _ = all.turn(RING.got(), 240, 1.0, None, 0.0);
        assert_eq!(own(), [false, false, false, false, true, false]);
        _ = all.turn(RING.got(), 240, 0.0, None, 0.0);
        assert_eq!(own(), [true; 6]);
    }

    /// With many sounds at once, those of the player's vehicle are not left out.
    #[test]
    fn there_is_room_for_the_sounds_of_two_vehicles() {
        let others = (0..70).map(|_| (0.1, METAL, clangs(0.3, 0.05, &[]), 0.3, false));
        let (all, _) = felt_of(0.5, others.chain([(0.1, METAL, clangs(0.3, 0.01, &[(0.0, 0.8)]), 0.6, true)]).collect(), |_| 1.0, 0.0);
        assert!(most(&strong(&all, 0), 0.1, 0.3) > 30.0);
    }
}
