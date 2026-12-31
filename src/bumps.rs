//! Detects that the player on foot bumps against a passer-by, or against something firm, such as a table, a counter, a
//! parked vehicle or a wall. The title's own sounds of a bump are not felt (haptics/bump.rs). The title is queried once per
//! frame whether the player's ped touches something. A new contact counts as a bump from a certain speed towards each other
//! on: the brush of two people who pass each other is none. Something that is no person must also stop the player: a bottle
//! on the ground does not. In a fight, during a fall, while climbing and while getting into a vehicle, other modules render
//! the contacts.

use std::sync::Mutex;

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::Kind;
use crate::ride::SPEED_VECTOR;
use crate::touch::{COORDS, NORMAL, Touches, touches, vector};
use crate::vh::Api;

/// IS_PED_IN_MELEE_COMBAT (ped) -> bool, IS_PED_RAGDOLL (ped) -> bool.
const IN_MELEE: u64 = 0xE152_AEA6_B1DF_64D3;
const FALLS: u64 = 0xA7E3_A4AA_B81B_1688;
/// GET_VEHICLE_PED_IS_ENTERING (ped, false) -> vehicle, 0: none.
const ENTERS: u64 = 0x27C8_5A03_06D9_6E51;

/// Speed towards each other of the lightest bump (m/s).
const LEAST: f32 = 0.9;
/// The contact slows the player down before it is reported: the speeds of this time (s) count.
const BEFORE: f64 = 0.20;
/// Time without contact after which the same person can be bumped into again, and minimum interval between two bumps (s).
const AGAIN: f64 = 0.8;
const APART: f64 = 0.4;
/// Maximum difference between the heights of the two centres (m): a person who lies on the ground is no passer-by.
const LEVEL: f32 = 0.6;
/// Something that is no person: the share of the speed towards it that may be left
/// after the contact, and the time within which it has to be lost (s); minimum time since the last bump (s); the largest
/// vertical part of the contact normal, which excludes the ground and steps; and the number under which the map is known.
const LEFT: f32 = 0.5;
const STOPS: f64 = 0.10;
const FIRM_APART: f64 = 0.5;
const STEEP: f32 = 0.4;
const MAP: u64 = u64::MAX;
/// Number of frames for which the player's speed is kept.
const PAST: usize = 32;

type Flat = [f32; 2];

fn dot(a: Flat, b: Flat) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// A person whom the player touches: id, position relative to the player (m), and velocity (m/s).
#[derive(Clone, Copy)]
struct Other {
    of: u64,
    to: [f32; 3],
    goes: Flat,
}

/// Something that is no person: its number, its velocity (m/s), and the horizontal normal of the face that is touched,
/// pointing out of it or into it. None: not known.
#[derive(Clone, Copy)]
struct Firm {
    of: u64,
    goes: Flat,
    faces: Option<Flat>,
}

struct Bumps {
    /// Velocity of the player in the last frames, and when (s).
    past: [(f64, Flat); PAST],
    /// The persons who have been touched last, and the last time of each (s). In a group, the title reports them in turn.
    with: [(u64, f64); 4],
    last: f64,
    /// Start of a contact with something firm that has not stopped the player yet (s).
    began: Option<f64>,
}

impl Bumps {
    const NEW: Self = Self { past: [(-9.0, [0.0; 2]); PAST], with: [(0, -9.0); 4], last: -9.0, began: None };

    /// One frame at the time `now` (s). Returns whether the player bumps against the person that is touched.
    fn step(&mut self, now: f64, goes: Flat, other: Option<Other>) -> bool {
        self.past.rotate_right(1);
        self.past[0] = (now, goes);
        let Some(other) = other else { return false };
        let new = self.meets(now, other.of);
        let far = other.to[0].hypot(other.to[1]);
        if !new || now - self.last < APART || other.to[2].abs() > LEVEL || !(0.05..2.0).contains(&far) {
            return false;
        }
        let side = [other.to[0] / far, other.to[1] / far];
        let into = self.past.iter().filter(|p| now - p.0 < BEFORE).map(|p| dot([p.1[0] - other.goes[0], p.1[1] - other.goes[1]], side)).fold(0.0, f32::max);
        let bumps = into >= LEAST;
        if bumps {
            self.last = now;
        }
        bumps
    }

    /// Notes the contact with this number. Returns whether it is a new one.
    fn meets(&mut self, now: f64, of: u64) -> bool {
        let known = self.with.iter().position(|(one, at)| *one == of && now - at <= AGAIN);
        self.with[..=known.unwrap_or(3)].rotate_right(1);
        self.with[0] = (of, now);
        known.is_none()
    }

    /// The same as [`Self::step`] for something that is no person, called after it in the same frame.
    fn firm(&mut self, now: f64, it: Option<Firm>) -> bool {
        let Some(it) = it else { return false };
        if self.meets(now, it.of) {
            self.began = Some(now);
        }
        if self.began.is_none_or(|began| now - began > STOPS) || now - self.last < FIRM_APART {
            return false;
        }
        let is = self.past[0].1;
        let before = self.past.iter().filter(|p| now - p.0 < BEFORE + STOPS).map(|p| p.1);
        let (into, side) = if let Some(faces) = it.faces {
            let towards = before.map(|v| dot([v[0] - it.goes[0], v[1] - it.goes[1]], faces)).fold(0.0f32, |most, x| if x.abs() > most.abs() { x } else { most });
            (towards.abs(), faces.map(|x| x * towards.signum()))
        } else if it.of != MAP {
            // The direction of the speed that was lost.
            let fastest = before.fold([0.0; 2], |most, v| if dot(v, v) > dot(most, most) { v } else { most });
            let lost = [fastest[0] - is[0], fastest[1] - is[1]];
            let into = lost[0].hypot(lost[1]);
            (into, lost.map(|x| x / into.max(1e-6)))
        } else {
            return false;
        };
        let bumps = into >= LEAST && dot(is, side) < LEFT * into;
        if bumps {
            (self.last, self.began) = (now, None);
        }
        bumps
    }
}

/// Called by the script in each frame.
pub(crate) fn poll(api: &Api) {
    static ALL: Mutex<Bumps> = Mutex::new(Bumps::NEW);
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let plays = crate::haptics::plays() && crate::haptics::is_new() && crate::settings::haptics_shares()[Kind::Fights as usize] > 0.0;
    if !plays || crate::title::driving() || crate::haptics::scenes::plays() || ![PLAYER_PED_ID, SPEED_VECTOR, COORDS, IN_MELEE, FALLS].iter().all(|&id| api.has(id)) {
        return;
    }
    let player @ [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if player == [0; 2] {
        return;
    }
    let flat = |v: [f32; 3]| [v[0], v[1]];
    let goes = |[a, b]: [u64; 2]| flat(vector(api.ask(SPEED_VECTOR, &[a, b, 0])));
    let place = |[a, b]: [u64; 2]| vector(api.ask(COORDS, &[a, b, 0]));
    let (touches, one) = touches(api, player);
    let other = match (touches, one) {
        (Touches::Person, one) if one != player => {
            let (mine, its) = (place(player), place(one));
            Some(Other { of: one[0], to: [0, 1, 2].map(|i| its[i] - mine[i]), goes: goes(one) })
        }
        _ => None,
    };
    let now = crate::haptics::seconds();
    let person = all.step(now, goes(player), other);
    let firm = matches!(touches, Touches::Map | Touches::Other | Touches::Vehicle).then(|| {
        let faces = if api.has(NORMAL) { vector(api.ask(NORMAL, &player)) } else { [0.0; 3] };
        let long = faces[0].hypot(faces[1]);
        let of = if touches == Touches::Map { MAP } else { one[0] };
        let faces = ((0.9..1.1).contains(&long.hypot(faces[2])) && faces[2].abs() < STEEP).then(|| [faces[0] / long, faces[1] / long]);
        Firm { of, goes: if of == MAP { [0.0; 2] } else { goes(one) }, faces }
    });
    if !person && !all.firm(now, firm) {
        return;
    }
    let busy = [IN_MELEE, FALLS].iter().any(|&id| api.ask(id, &[a, b])[0] & 0xFF != 0)
        || !person && (crate::climb::now() == Some(true) || api.has(ENTERS) && api.ask(ENTERS, &[a, b, 0])[0] as u32 != 0);
    if !busy {
        crate::haptics::bump::tell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The player goes north at `mine` m/s and meets a person after 1 s, `aside` m to the right, who comes from there at
    /// `its` m/s. The contact lasts for 0.3 s and slows the player down before it is reported. Returns the times of all bumps.
    fn meets(mine: f32, its: f32, aside: f32) -> Vec<f64> {
        let (mut bumps, mut all) = (Bumps::NEW, Vec::new());
        let ahead = (0.55f32 * 0.55 - aside * aside).max(0.0).sqrt();
        for n in 0..90 {
            let t = f64::from(n) / 30.0;
            let on = (1.0..1.3).contains(&t);
            let goes = [0.0, if t > 0.95 && t < 1.5 { 0.3 * mine } else { mine }];
            let other = on.then_some(Other { of: 5, to: [aside, ahead, 0.02], goes: [0.0, -its] });
            all.extend(bumps.step(50.0 + t, goes, other).then_some(t));
        }
        all
    }

    #[test]
    fn a_bump_is_reported_once() {
        for (mine, its, aside) in [(1.6, 0.0, 0.2), (1.6, 1.4, 0.3), (5.5, 0.0, 0.2), (3.2, 0.0, 0.3)] {
            let all = meets(mine, its, aside);
            assert!(all.len() == 1 && (1.0..1.04).contains(&all[0]), "{mine} {its}: {all:?}");
        }
    }

    #[test]
    fn a_light_brush_is_none() {
        // Side by side, at walking pace; and a person who stands close by.
        assert!(meets(1.6, 1.4, 0.545).is_empty() && meets(0.3, 0.0, 0.1).is_empty());
        // Somebody who lies on the ground.
        let mut bumps = Bumps::NEW;
        assert!(!bumps.step(1.0, [0.0, 3.0], Some(Other { of: 5, to: [0.0, 0.5, -0.8], goes: [0.0; 2] })));
    }

    #[test]
    fn the_same_person_counts_again_only_after_a_pause() {
        let mut bumps = Bumps::NEW;
        let mut touch = |t: f64, of: u64| bumps.step(t, [0.0, 2.0], Some(Other { of, to: [0.1, 0.5, 0.0], goes: [0.0; 2] }));
        assert!(touch(1.0, 5) && !touch(1.5, 5) && !touch(2.2, 5) && touch(3.2, 5));
        // Another one, but not at once.
        assert!(!touch(3.4, 6) && touch(4.0, 7));
    }

    /// The player goes north-east at `fast` m/s and touches something after 1 s for 1.5 s. After `later` s, `left` of the
    /// speed towards it (north) remains. Returns the times of all bumps.
    fn hits(fast: f32, left: f32, later: f64, of: u64, faces: Option<Flat>) -> Vec<f64> {
        let (mut bumps, mut all) = (Bumps::NEW, Vec::new());
        for n in 0..120 {
            let t = f64::from(n) / 30.0;
            let goes = [0.4 * fast, if t >= 1.0 + later { left } else { 1.0 } * fast];
            assert!(!bumps.step(50.0 + t, goes, None));
            // Contact is lost repeatedly for single frames.
            let it = ((1.0..2.5).contains(&t) && n % 7 != 0).then_some(Firm { of, goes: [0.0; 2], faces });
            all.extend(bumps.firm(50.0 + t, it).then_some(t));
        }
        all
    }

    #[test]
    fn something_firm_is_one_bump() {
        // The normal points out of a face or into it.
        for (of, faces) in [(MAP, Some([0.0, 1.0])), (MAP, Some([0.0, -1.0])), (9, Some([0.0, -1.0])), (9, None)] {
            for fast in [1.0, 1.6, 3.5, 7.0] {
                for later in [-0.03, 0.05] {
                    let all = hits(fast, 0.1, later, of, faces);
                    assert!(all.len() == 1 && (1.0..1.12).contains(&all[0]), "{of} {faces:?} {fast} {later}: {all:?}");
                }
            }
        }
    }

    #[test]
    fn what_does_not_stop_the_player_is_no_bump() {
        // A bottle on the ground; a slow touch; a wall at the side; the ground.
        let none = |fast: f32, left: f32, of: u64, faces: Option<Flat>| hits(fast, left, 0.0, of, faces).is_empty();
        assert!(none(1.6, 0.95, 9, Some([0.0, 1.0])) && none(1.6, 0.95, 9, None) && none(0.7, 0.0, MAP, Some([0.0, 1.0])));
        assert!(none(1.6, 1.0, MAP, Some([1.0, 0.0])) && none(1.6, 0.0, MAP, None));
        // It stops 0.3 s after the contact has begun, for another reason.
        assert!(hits(1.6, 0.0, 0.3, MAP, Some([0.0, 1.0])).is_empty());
    }

    /// Among many tables: at most two in a second.
    #[test]
    fn firm_things_count_at_most_twice_a_second() {
        let (mut bumps, mut n) = (Bumps::NEW, 0);
        for frame in 0..300u64 {
            let t = frame as f64 / 30.0;
            let goes = [0.0, if frame % 6 < 3 { 1.6 } else { 0.1 }];
            bumps.step(50.0 + t, goes, None);
            n += i32::from(bumps.firm(50.0 + t, Some(Firm { of: 20 + frame / 6, goes: [0.0; 2], faces: Some([0.0, 1.0]) })));
        }
        assert!((10..=20).contains(&n), "{n}");
    }
}
