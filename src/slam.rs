//! Detects that the player rams an opponent into something hard, as in a takedown that ends on a car, a wall or a
//! table. The title reports at most a strike of the player on the opponent, but not what the opponent hits. The head
//! and the chest of the opponent are therefore tracked per frame while the player strikes or grapples. A contact is due
//! when one of them moves fast towards a surface, found by a ray of the title, and reaches it within the next frames
//! ([`SOON`]). It is reported at once, so that the effect (haptics/melee.rs) coincides with the title's sound.
//!
//! Only contacts that the player causes count: one of the player's hands has to be close. For a ragdoll it has to be
//! closer: an opponent who falls to the ground is a ragdoll, but one who is held by the player can be a ragdoll as
//! well.

use std::sync::Mutex;

use crate::cover::Met;
use crate::ground::Whose;
use crate::haptics::measure;
use crate::haptics::melee::{Arm, strikes};
use crate::vh::Api;

type Place = [f32; 3];

/// GET_MELEE_TARGET_FOR_PED (ped) -> entity; DOES_ENTITY_EXIST (entity) -> bool; GET_PED_IS_GRAPPLING and
/// IS_PED_RAGDOLL (ped) -> bool; GET_PED_GRAPPLE_STATE (ped) -> number, -1: none; IS_ENTITY_ATTACHED_TO_ANY_PED
/// (entity) -> bool; GET_PED_BONE_COORDS and GET_FRAME_TIME (as in climb.rs).
const TARGET: u64 = 0xED68_02C6_E75C_1611;
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
const GRAPPLES: u64 = 0xEE44_9C98_F166_1C40;
const LIMP: u64 = 0xA7E3_A4AA_B81B_1688;
const STATE: u64 = 0x68E5_597F_DCEE_0EA2;
const HELD: u64 = 0x12D3_5765_37BE_EAC2;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
/// Bones of the player's hands.
const HANDS: [u64; 2] = [34606, 22798];
/// Tracked bones of the opponent: head (SKEL_Head) and chest (SKEL_Spine3); the distance from the bone to the outside
/// of the body (m), and the share of the strength that a contact of this part has.
const PARTS: [(u64, f32, f32); 2] = [(21030, 0.17, 1.0), (14413, 0.20, 0.6)];

/// How long the opponent is tracked after the last frame in which the player strikes or grapples (s).
const AFTER: f64 = 1.5;
/// Minimum time over which a speed is measured (s), and number of positions kept: sufficient for that time at 240
/// frames per second.
const SPAN: f64 = 0.016;
const PAST: usize = 6;
/// Speeds (m/s): minimum of a moving part, and of its component towards the surface; that component for a contact of
/// usual strength; and the speed above which a position is a teleport.
const FAST: f32 = 2.0;
const TOWARDS: f32 = 1.4;
const USUAL: f32 = 3.0;
const TAKEN: f32 = 15.0;
/// The ray starts this far behind the bone (m), as a position can be slightly inside of a surface.
const BEHIND: f32 = 0.05;
/// Cosine of the largest angle between motion and surface normal for which the thickness of the body is corrected.
const STEEP: f32 = 0.5;
/// Maximum distance (m) between one of the player's hands and the part that hits something: in general, and for a
/// ragdoll.
const HOLDS: [f32; 2] = [0.75, 0.45];
/// Minimum time between two contacts (s).
const AGAIN: f64 = 0.35;
/// How far ahead a contact is reported (frames). More than one frame, as the part accelerates.
const SOON: f32 = 1.5;
/// Strength in the title's moves that corresponds to a contact of usual strength.
const STRONG: f32 = 40.0;
/// Diagnostic builds: maximum number of takedowns whose course is written to the log, and maximum length of one course.
const LINES: u32 = 40;
const LONG: usize = 1800;

fn less(a: Place, b: Place) -> Place {
    [0, 1, 2].map(|i| a[i] - b[i])
}

fn long([x, y, z]: Place) -> f32 {
    x.hypot(y).hypot(z)
}

/// Positions of one part of the opponent with their times (s), newest first.
#[derive(Clone, Copy)]
struct Part([Option<(f64, Place)>; PAST]);

impl Part {
    const NEW: Self = Self([None; PAST]);

    /// Adds the position in this frame. Returns the velocity since the last position that is at least [`SPAN`] older
    /// (m/s).
    fn step(&mut self, now: f64, at: Place) -> Option<Place> {
        let was = self.0.iter().flatten().find(|was| now - was.0 >= SPAN - 1e-4).copied();
        self.0.rotate_right(1);
        self.0[0] = Some((now, at));
        let (then, from) = was?;
        Some(less(at, from).map(|x| x / (now - then) as f32))
    }
}

/// A ray of the title: the first hit between two positions.
type Ray<'a> = &'a dyn Fn(Place, Place) -> Option<Met>;

/// A contact of the opponent.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Contact {
    /// Index in [`PARTS`], and the component of its speed towards the surface (m/s).
    part: usize,
    fast: f32,
    /// Time until the contact (s), and the ground number of the surface.
    after: f32,
    ground: u32,
}

/// Contact of a part at `at` that is due within the next `soon` seconds.
fn contact(part: usize, at: Place, velocity: Place, soon: f32, ray: Ray) -> Option<Contact> {
    let speed = long(velocity);
    if !(FAST..TAKEN).contains(&speed) {
        return None;
    }
    let (way, thick) = (velocity.map(|x| x / speed), PARTS[part].1);
    let along = |far: f32| [0, 1, 2].map(|i| at[i] + way[i] * far);
    let dot = |a: Place, b: Place| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let met = ray(along(-BEHIND), along(thick / STEEP + speed * soon))?;
    // The title may return either side of a surface.
    let facing = dot(met.faces, way).abs().min(1.0);
    let after = (dot(less(met.at, at), way) - thick / facing.max(STEEP)) / speed;
    (after <= soon && speed * facing >= TOWARDS).then(|| Contact { part, fast: speed * facing, after: after.max(0.0), ground: met.ground })
}

struct Watch {
    /// Game time (s), and the time until which the opponent is tracked.
    now: f64,
    until: f64,
    who: [u64; 2],
    parts: [Part; PARTS.len()],
    /// Time of the last contact (s).
    hit: f64,
    /// Diagnostic builds: the frames of this takedown, the highest speed of the head in it (m/s), and the number of
    /// lines written so far.
    course: String,
    top: f32,
    lines: u32,
}

impl Watch {
    const NEW: Self = Self { now: 0.0, until: -1.0, who: [0; 2], parts: [Part::NEW; PARTS.len()], hit: -9.0, course: String::new(), top: 0.0, lines: 0 };

    /// Processes one frame. `strikes`: the player performs a melee action. Returns a contact that is due.
    fn look(&mut self, api: &Api, player: [u64; 2], strikes: bool, ray: Ray) -> Option<Contact> {
        let ask = |id: u64, cells: &[u64]| if api.has(id) { api.ask(id, cells) } else { [0; 2] };
        let says = |id: u64, who: [u64; 2]| ask(id, &who)[0] & 0xFF != 0;
        let dt = Some(f32::from_bits(ask(FRAME_TIME, &[])[0] as u32)).filter(|dt| (0.0005..0.5).contains(dt)).unwrap_or(1.0 / 30.0);
        self.now += f64::from(dt);
        let grapples = says(GRAPPLES, player);
        if strikes || grapples {
            self.until = self.now + AFTER;
        }
        if self.now > self.until {
            self.rest();
            return None;
        }
        let target = ask(TARGET, &player);
        if target != [0; 2] && target != self.who {
            (self.who, self.parts) = (target, [Part::NEW; PARTS.len()]);
        }
        if self.who == [0; 2] || target == [0; 2] && !says(EXISTS, self.who) {
            self.who = [0; 2];
            return None;
        }
        // A vector is returned as x and y in the first cell, z in the second.
        let place = |[a, b]: [u64; 2], bone: u64| {
            let [xy, z] = ask(BONE_COORDS, &[a, b, bone, 0, 0]);
            [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits)
        };
        let (limp, hands) = (says(LIMP, self.who), HANDS.map(|hand| place(player, hand)));
        let mut due = None;
        for (part, (bone, ..)) in PARTS.into_iter().enumerate() {
            let at = place(self.who, bone);
            if !at.iter().all(|x| x.is_finite()) {
                continue;
            }
            let velocity = self.parts[part].step(self.now, at);
            let near = hands.iter().fold(f32::INFINITY, |near, hand| near.min(long(less(*hand, at))));
            let fast = velocity.map_or(0.0, long);
            if part == 0 {
                self.notes(dt, fast, near, at[2], [grapples, limp]);
            }
            if due.is_none() && near <= HOLDS[usize::from(limp)] && self.now - self.hit >= AGAIN {
                due = velocity.and_then(|velocity| contact(part, at, velocity, SOON * dt, ray));
            }
        }
        if due.is_some() {
            self.hit = self.now;
        }
        due
    }

    /// Diagnostic builds: adds the state of the head in this frame to the course.
    fn notes(&mut self, dt: f32, fast: f32, near: f32, high: f32, [grapples, limp]: [bool; 2]) {
        use std::fmt::Write;
        if fast < TAKEN {
            self.top = self.top.max(fast);
        }
        if measure::ON && self.course.len() < LONG {
            let _ = write!(self.course, " {:.0} {fast:.1} {near:.2} {:.2}{}{};", dt * 1000.0, high % 100.0, if grapples { " g" } else { "" }, if limp { " r" } else { "" });
        }
    }

    /// Ends the tracking of the opponent.
    fn rest(&mut self) {
        if measure::ON && self.top >= FAST && self.lines < LINES {
            self.lines += 1;
            tracing::info!("slam: opponent tracked, head up to {:.1} m/s; per frame ms, speed of the head (m/s), distance to the nearer hand (m), height (m), g: grapple, r: ragdoll:{}", self.top, self.course);
        }
        if self.who != [0; 2] || self.top > 0.0 {
            (self.who, self.parts, self.top) = ([0; 2], [Part::NEW; PARTS.len()], 0.0);
            self.course.clear();
        }
    }
}

/// Called by the script in each frame on foot in which the effect is needed. `striking`: the player performs a melee
/// action.
pub(crate) fn poll(api: &Api, player: [u64; 2], striking: bool) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    // Objects attached to a ped, such as a weapon in the hand, are ignored.
    let held = |of: [u64; 2]| of != [0; 2] && api.has(HELD) && api.ask(HELD, &of)[0] & 0xFF != 0;
    let ray = |from: Place, to: Place| crate::cover::met_entity(api, from, to, player).filter(|(_, of)| !held(*of)).map(|(met, _)| met);
    let Some(Contact { part, fast, after, ground }) = watch.look(api, player, striking, &ray) else { return };
    let (kind, _) = crate::ground::hit(crate::title::base(), ground, 0);
    let name = kind.map_or("unknown", |k| k.0);
    let met = crate::fists::met(kind, if name.starts_with("veh_") { Whose::Vehicle } else { Whose::Map });
    strikes(Arm::Opponent, met, crate::fists::is_sheet(name), STRONG * fast / USUAL * PARTS[part].2, after);
    if measure::ON {
        let what = ["the head", "the chest"][part];
        watch.course.push_str(&format!(" [{what} hits in {:.0} ms];", after * 1000.0));
        tracing::info!("slam: {what} of the opponent hits {name} ({met:?}) in {:.0} ms at {fast:.1} m/s, grapple state {}", after * 1000.0, api.ask(STATE, &player)[0] as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const PLAYER: [u64; 2] = [7, 1];
    const OPPONENT: [u64; 2] = [9, 1];
    /// Height of a bonnet (m), and its ground number.
    const BONNET: f32 = 0.90;
    const METAL: u32 = 5;

    /// State of the simulated title in one frame.
    #[derive(Clone, Copy)]
    struct Frame {
        dt: f32,
        head: Place,
        chest: Place,
        hand: Place,
        limp: bool,
        there: bool,
    }
    static FRAME: Mutex<Frame> = Mutex::new(Frame { dt: 0.0, head: [0.0; 3], chest: [0.0; 3], hand: [0.0; 3], limp: false, there: true });

    fn fresh() -> Watch {
        Watch::NEW
    }

    fn title() -> Api {
        crate::vh::fake::game(Box::new(|id, cells| {
            let frame = *FRAME.lock().unwrap();
            let place = |at: Place| Some([u64::from(at[0].to_bits()) | u64::from(at[1].to_bits()) << 32, u64::from(at[2].to_bits())]);
            match (id, cells) {
                (FRAME_TIME, []) => Some([frame.dt.to_bits().into(), 0]),
                (TARGET, [7, 1]) => Some(if frame.there { OPPONENT } else { [0; 2] }),
                (EXISTS, [9, 1]) => Some([0, 0]),
                (LIMP, [9, 1]) => Some([frame.limp.into(), 0]),
                (GRAPPLES, [7, 1]) => Some([0, 0]),
                (BONE_COORDS, [9, 1, 21030, 0, 0]) => place(frame.head),
                (BONE_COORDS, [9, 1, 14413, 0, 0]) => place(frame.chest),
                (BONE_COORDS, [7, 1, 34606, 0, 0]) => place([-0.4, -0.3, 1.0]),
                (BONE_COORDS, [7, 1, 22798, 0, 0]) => place(frame.hand),
                _ => panic!("{id:x} {cells:?}"),
            }
        }))
    }

    /// The bonnet in front of the player: a horizontal surface from y = 0.25 m on.
    fn bonnet(from: Place, to: Place) -> Option<Met> {
        let part = (from[2] - BONNET) / (from[2] - to[2]);
        let at = [0, 1, 2].map(|i| from[i] + part * (to[i] - from[i]));
        ((0.0..=1.0).contains(&part) && at[1] >= 0.25).then_some(Met { at, faces: [0.0, 0.0, 1.0], ground: METAL })
    }

    /// The head is held for 0.3 s and then moved to the bonnet with constant acceleration, within this time (s). It
    /// touches the bonnet at the end and stays there.
    const HELD: f64 = 0.3;
    fn smashed(t: f64, long: f64) -> Place {
        let part = ((t - HELD) / long).clamp(0.0, 1.0).powi(2) as f32;
        let (from, to) = ([0.0, 0.30, 1.50], [0.0, 0.62, BONNET + PARTS[0].1]);
        [0, 1, 2].map(|i| from[i] + part * (to[i] - from[i]))
    }
    /// The hand that holds the head.
    fn beside(head: Place) -> Place {
        [head[0] + 0.1, head[1] - 0.15, head[2] + 0.15]
    }

    /// Plays 1.2 s at this frame rate, beginning at `phase` of a frame. Returns the contacts with the time of the frame
    /// in which each was reported (s).
    fn play(watch: &mut Watch, fps: f64, phase: f64, ray: Ray, frame: impl Fn(f64) -> Frame) -> Vec<(f64, Contact)> {
        let api = title();
        let times = (0..(1.2 * fps) as usize).map(|n| (n as f64 + phase) / fps);
        times.filter_map(|t| {
            *FRAME.lock().unwrap() = Frame { dt: (1.0 / fps) as f32, ..frame(t) };
            watch.look(&api, PLAYER, true, ray).map(|contact| (t, contact))
        }).collect()
    }

    fn of(head: Place) -> Frame {
        Frame { dt: 0.0, head, chest: [0.0, 0.1, 1.2], hand: beside(head), limp: false, there: true }
    }

    /// The contact is reported once at every frame rate, at most 20 ms too early and one frame too late.
    #[test]
    fn a_head_on_a_bonnet_is_one_contact_in_time() {
        for long in [0.14, 0.20, 0.28] {
            let ends = HELD + long;
            let (mut early, mut late) = (0.0f64, 0.0f64);
            for fps in [24.0, 30.0, 45.0, 60.0, 90.0, 144.0, 240.0] {
                for phase in [0.0, 0.2, 0.4, 0.6, 0.8] {
                    let told = play(&mut fresh(), fps, phase, &bonnet, |t| of(smashed(t, long)));
                    assert_eq!(told.len(), 1, "{fps} fps, {phase}, {long} s: {told:?}");
                    let (t, Contact { part, fast, after, ground }) = told[0];
                    let off = t + f64::from(after) - ends;
                    (early, late) = (early.min(off), late.max(off * fps));
                    assert!((-0.020..1.0 / fps).contains(&off) && part == 0 && ground == METAL && fast > TOWARDS, "{fps} fps, {phase}, {long} s: {off:.3} s, {told:?}");
                }
            }
            println!("within {long} s: {:.0} ms too early at most, {late:.2} frames too late", -1000.0 * early);
        }
    }

    #[test]
    fn only_an_opponent_whom_the_player_rams_into_something_counts() {
        let smash = |t: f64| of(smashed(t, 0.2));
        let count = |ray: Ray, frame: &dyn Fn(f64) -> Frame| play(&mut fresh(), 60.0, 0.3, ray, frame).len();
        assert_eq!(count(&bonnet, &smash), 1);
        assert_eq!(count(&|_, _| None, &smash), 0, "nothing in the way");
        assert_eq!(count(&bonnet, &|t| of(smashed(t, 0.7))), 0, "the head is laid down slowly");
        let apart = |t: f64, limp: bool, far: f32| { let head = smashed(t, 0.2); Frame { limp, hand: [head[0] + far, head[1], head[2]], ..of(head) } };
        assert_eq!([(false, 0.7), (false, 0.8), (true, 0.4), (true, 0.5)].map(|(limp, far)| count(&bonnet, &|t| apart(t, limp, far))), [1, 0, 1, 0], "distance of the player's hand");
        assert_eq!(count(&bonnet, &|t| Frame { there: false, ..smash(t) }), 0, "no opponent");
        // Motion along a wall instead of into it.
        let wall = |from: Place, to: Place| Some(Met { at: [0, 1, 2].map(|i| 0.5 * (from[i] + to[i])), faces: [1.0, 0.0, 0.0], ground: METAL });
        assert_eq!(count(&wall, &smash), 0);
        // The chest counts as well.
        let chest = |t: f64| Frame { head: [0.0, 0.3, 1.5], chest: smashed(t, 0.2), hand: beside(smashed(t, 0.2)), ..of([0.0; 3]) };
        let told = play(&mut fresh(), 60.0, 0.0, &bonnet, chest);
        assert!(told.len() == 1 && told[0].1.part == 1, "{told:?}");
    }

    /// Two impacts in a row are two contacts. The opponent is tracked for a moment after the last strike, and not at
    /// all without one.
    #[test]
    fn it_can_happen_again_and_ends_with_the_fight() {
        let mut watch = Watch::NEW;
        let twice = |t: f64| of(if t < 0.75 { smashed(t, 0.15) } else { smashed(t - 0.45, 0.15) });
        assert_eq!(play(&mut watch, 60.0, 0.0, &bonnet, twice).len(), 2);
        let api = title();
        let frames = |watch: &mut Watch| (0..240).take_while(|_| { watch.look(&api, PLAYER, false, &bonnet); watch.who != [0; 2] }).count();
        *FRAME.lock().unwrap() = Frame { dt: 1.0 / 60.0, ..of([0.0, 0.3, 1.5]) };
        assert!((80..95).contains(&frames(&mut watch)));
        assert_eq!((frames(&mut watch), watch.course.is_empty(), watch.top), (0, true, 0.0));
    }
}
