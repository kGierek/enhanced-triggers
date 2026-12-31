//! Detects when the player feeds or pets an animal, from the script, once per frame. The haptic effects are in
//! haptics/animals.rs.
//!
//! Everything is read from the title's memory (build 1.0.2.1). An animal near the player is found in the title's list of
//! nearby peds; its species comes from its model. The skeletons of the animal and of the player give the position of each
//! hand relative to the animal: contact with the body, movement along it, and the distance of the palm to its head. The
//! title also runs an interaction task with a named state. While that state is feeding or petting this animal, the
//! distance limits are wider. Without it, contact counts only if the player bends down, both are nearly still and the
//! player is unarmed and not fighting, so that standing next to a dog or being attacked by one has no effect.

use std::sync::Mutex;

use crate::falls::{One, PEOPLE, named, nearby, one};
use crate::ground::{both, clock, ped_part, player_component, player_ped, skeleton};
use crate::haptics::animals::{Action, Contact, Motion, Species, push, set};
use crate::haptics::{measure, probe};
use crate::loader::peek;
use crate::passing::pool;
use crate::vh::Api;

type Pos = [f32; 3];

fn sub(a: Pos, b: Pos) -> Pos {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: Pos, b: Pos) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: Pos) -> f32 {
    dot(a, a).sqrt()
}
fn distance(a: Pos, b: Pos) -> f32 {
    norm(sub(a, b))
}

// ---- Animals near the player -----------------------------------------------

/// The component that only animals have (GET_IS_ANIMAL checks for it).
const ANIMAL: usize = 0x05;
/// In the model info: the species as a name hash.
const SPECIES: usize = 0x23C;
const CAT: u32 = 0x4503_A9A9;
const DOG: u32 = 0x8B09_733B;
/// Fish: a landed one is a ped in the player's hands, with the same states of the interaction as a cat that is fed.
const FISH: u32 = 0x6129_20B7;
/// One byte per ped with its life state, indexed by the low 17 bits of the handle; the states of a dead or dying ped.
const LIFE: usize = 0x7C3_31D8;
const DEAD: [u8; 2] = [5, 6];
/// An animal of any other species that is shorter than this from head to pelvis (m) is treated as a cat.
const SMALL: f32 = 0.50;
/// Largest distance between the player and the animal (m).
const RANGE: f32 = 2.4;

fn alive(base: usize, handle: u32) -> bool {
    peek::<usize>(base + LIFE).and_then(|all| peek::<u8>(all.wrapping_add((handle & 0x1_FFFF) as usize))).is_some_and(|state| !DEAD.contains(&state))
}

/// The species hash of a living animal; None for people, dead animals and fish.
fn species(base: usize, ped: &One) -> Option<u32> {
    ped_part(base, ped.of, ANIMAL)?;
    alive(base, ped.of).then(|| peek::<u32>(ped.made.wrapping_add(SPECIES)).unwrap_or(0)).filter(|species| *species != FISH)
}

/// Whether the ped with this handle is a fish.
pub(crate) fn is_fish(base: usize, handle: u32) -> bool {
    let ped = || one(pool(base, PEOPLE)?.find(handle)?, PEOPLE);
    ped().is_some_and(|ped| ped_part(base, handle, ANIMAL).is_some() && peek::<u32>(ped.made.wrapping_add(SPECIES)) == Some(FISH))
}

/// The nearest living animal within [`RANGE`] and its species. `all`: search the whole ped pool if the list of nearby peds has none.
fn nearest(base: usize, player: &One, all: bool) -> Option<(One, u32)> {
    let peds = pool(base, PEOPLE)?;
    let near = |at: usize| one(at, PEOPLE).filter(|ped| ped.of != player.of && distance(ped.place, player.place) < RANGE);
    let first = |found: Vec<One>| {
        let animals = found.into_iter().filter_map(|ped| Some((ped, species(base, &ped)?)));
        animals.min_by(|a, b| distance(a.0.place, player.place).total_cmp(&distance(b.0.place, player.place)))
    };
    let listed = nearby(base).unwrap_or_default().into_iter().filter_map(|n| near(peds.find(n)?)).collect();
    first(listed).or_else(|| if all { first(peds.all().into_iter().filter_map(near).collect()) } else { None })
}

// ---- Skeletons -------------------------------------------------------------

/// The title's bone number for a bone name.
const fn bone(name: &str) -> u32 {
    let (name, mut n, mut i) = (name.as_bytes(), 0u32, 0);
    while i < name.len() {
        n = (n << 4).wrapping_add(name[i].to_ascii_uppercase() as u32);
        let high = n & 0xF000_0000;
        n = (n ^ high >> 24) & !high;
        i += 1;
    }
    n % 0xFE8F + 0x170
}

const HEAD: u32 = bone("SKEL_Head");
const PELVIS: u32 = bone("SKEL_Pelvis");
const FEET: [u32; 2] = [bone("SKEL_L_Foot"), bone("SKEL_R_Foot")];
/// Per hand: wrist, base and tip of the middle finger.
const HANDS: [[u32; 3]; 2] = [[bone("SKEL_L_Hand"), bone("SKEL_L_Finger20"), bone("SKEL_L_Finger22")], [bone("SKEL_R_Hand"), bone("SKEL_R_Finger20"), bone("SKEL_R_Finger22")]];

/// Skeleton instance: +0 transforms, +8 root matrix; number of bone tables and the first table; bone count, followed by the
/// count of animated parts.
const TABLES: usize = 0x14;
const TABLE: usize = 0x18;
const COUNTS: usize = 0x1D4;
/// Bone table: hash table size (a power of two), followed by whether it exists and its address; number of bones it covers.
const HASH_SIZE: usize = 0x18;
const COVERS: usize = 0x6C;
/// One transform: rotation, position and scale, four floats each. The array holds all parts relative to their parents, one
/// extra entry, all parts in model space, then the part index of each bone (i16).
type Transform = [f32; 12];
const SIZE: usize = size_of::<Transform>();
const EXTRA: usize = 0x30;
/// Transforms copied per read.
const CHUNK: usize = 16;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Skeleton {
    at: usize,
    parts: usize,
    bones: usize,
}

/// The root transform of a skeleton at one point in time, and the address of its model-space transforms.
struct Pose {
    transforms: usize,
    axes: [Pos; 3],
    origin: Pos,
}

impl Skeleton {
    fn new(base: usize, ped: usize) -> Option<Self> {
        let at = skeleton(base, ped)?;
        let [bones, parts] = peek::<[u32; 2]>(at.wrapping_add(COUNTS))?.map(|n| n as usize);
        ((1..=1024).contains(&parts) && (1..=4096).contains(&bones)).then_some(Self { at, parts, bones })
    }

    /// The part that is moved by the bone with this number.
    fn part(&self, number: u32) -> Option<usize> {
        let tables = peek::<u32>(self.at.wrapping_add(TABLES))?.min(8) as usize;
        let mut first = 0;
        for i in 0..tables {
            let table = peek::<usize>(self.at.wrapping_add(TABLE + 8 * i)).filter(|t| *t != 0)?;
            if let Some(bone) = lookup(table, number).map(|b| first + b) {
                let index = peek::<usize>(self.at)?.wrapping_add(2 * self.parts * SIZE + EXTRA + 2 * bone);
                return peek::<i16>(index).filter(|_| bone < self.bones).and_then(|p| usize::try_from(p).ok()).filter(|p| *p < self.parts);
            }
            first += usize::from(peek::<u16>(table.wrapping_add(COVERS))?);
        }
        None
    }

    /// The current pose. Positions are relative to the map sector `sector` (sectors are 32 m wide), which keeps millimetre
    /// precision everywhere on the map.
    fn pose(&self, sector: [i32; 2]) -> Option<Pose> {
        let [transforms, matrix] = peek::<[usize; 2]>(self.at)?;
        let m = peek::<[f32; 16]>(matrix)?;
        // The fourth component of the second and third row: scale minus one, horizontal and vertical.
        let scale = [1.0 + m[7], 1.0 + m[7], 1.0 + m[11]];
        let axes: [Pos; 3] = std::array::from_fn(|r| std::array::from_fn(|i| m[4 * r + i] * scale[r]));
        let sectors = m[15].to_bits();
        let offset = |i: usize| (i32::from((sectors >> (16 * i)) as u16 as i16) - sector[i]) as f32 * 32.0;
        let origin = [m[12] + offset(0), m[13] + offset(1), m[14]];
        let valid = axes.iter().all(|a| (0.4..2.5).contains(&norm(*a))) && origin.iter().all(|x| x.abs() < 5_000.0);
        valid.then(|| Pose { transforms: transforms.wrapping_add(self.parts * SIZE + EXTRA), axes, origin })
    }

    /// The positions of all parts.
    fn positions(&self, pose: &Pose) -> Option<Vec<Pos>> {
        let mut all = Vec::with_capacity(self.parts + CHUNK);
        while all.len() < self.parts {
            let at = pose.transforms.wrapping_add(all.len() * SIZE);
            match peek::<[Transform; CHUNK]>(at) {
                Some(some) => all.extend(some.iter().map(|t| pose.position(t))),
                // The array ends within this chunk.
                None => all.push(pose.position(&peek::<Transform>(at)?)),
            }
        }
        all.truncate(self.parts);
        Some(all)
    }
}

/// The index of a bone number in one bone table.
fn lookup(table: usize, number: u32) -> Option<usize> {
    let [size, exists, low, high] = peek::<[u32; 4]>(table.wrapping_add(HASH_SIZE))?;
    if exists == 0 {
        // Without a hash table the number is the index.
        return (number < u32::from(peek::<u16>(table.wrapping_add(COVERS))?)).then_some(number as usize);
    }
    if !size.is_power_of_two() || size > 4096 {
        return None;
    }
    // Open addressing with linear probing.
    for i in 0..size {
        let [key, index] = peek::<[u32; 2]>(both(low, high).wrapping_add(8 * (number.wrapping_add(i) & (size - 1)) as usize))?;
        if key == number {
            return Some(index as usize);
        } else if key == u32::MAX {
            return None;
        }
    }
    None
}

impl Pose {
    fn position(&self, t: &Transform) -> Pos {
        std::array::from_fn(|i| self.origin[i] + (0..3).map(|r| t[4 + r] * self.axes[r][i]).sum::<f32>())
    }

    fn part(&self, part: usize) -> Option<Pos> {
        Some(self.position(&peek::<Transform>(self.transforms.wrapping_add(part * SIZE))?))
    }
}

// ---- The title's interaction task ------------------------------------------

/// The player's task component and the two task lists in it. In a list: index of the active root task (-1: none) and the root
/// tasks.
const TASKS: usize = 0x46;
const LISTS: [usize; 2] = [0x650, 0x658];
const ACTIVE: usize = 0x10;
const CHILDREN: usize = 0x20;
/// In a task: child tasks at the same offset as above and their count, type (low 11 bits), target handle, and the handle of
/// the interaction's shared data, with a flag that marks it as unused.
const CHILD_COUNT: usize = 0x68;
const TYPE: usize = 0xD0;
const TARGET: usize = 0x198;
const UNUSED: (usize, u8) = (0x158, 0x20);
const SHARED: usize = 0x3A4;
/// The type of SCRIPT_TASK_ENTITY_INTERACTION.
const INTERACTION: u32 = 0x0D;
/// Pool of the shared data; in an entry the current state, and in the state the hash of its name.
const SHARED_POOL: usize = 0x99A_9FE0;
const STATE: usize = 0x2298;
const NAME: usize = 0x08;
/// State names of the animal interactions. Feeding a cat has two variants, each with a state in which the hand approaches its mouth
/// and one in which it stays there. The last two of petting are the ones used for a cat: strokes along its back, and its head.
const FEED: [u32; 5] = [0x09EF_25C4, 0x88AA_CDF0, 0xF010_4E12, 0x412B_3019, 0x7CAC_BDDA];
const PET: [u32; 3] = [0x253F_E02C, 0x42A1_333C, 0x117E_6D89];
/// States without contact effects: scolding, and the end of the two variants of feeding, in which the hand is withdrawn past the
/// animal's body.
const SCOLD: [u32; 2] = [0x8FA1_6065, 0xA2DA_2F20];
pub(crate) const WITHDRAW: [u32; 2] = [0x3D44_73E0, 0xB90A_29BF];

/// The player's running interaction: target handle and state name (0: unknown).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Interaction {
    pub target: u32,
    pub state: u32,
}

/// The interaction task in this list, searched depth first.
fn task(list: usize) -> Option<usize> {
    let active = peek::<u32>(list.wrapping_add(ACTIVE)).filter(|n| *n < 16)?;
    let mut open = vec![peek::<usize>(list.wrapping_add(CHILDREN + 8 * active as usize))?];
    for _ in 0..48 {
        let task = open.pop()?;
        let Some(kind) = peek::<u32>(task.wrapping_add(TYPE)).filter(|_| task != 0) else { continue };
        if kind & 0x7FF == INTERACTION {
            return Some(task);
        }
        let count = peek::<u32>(task.wrapping_add(CHILD_COUNT)).filter(|n| (1..=9).contains(n)).unwrap_or(0) as usize;
        let children = peek::<[usize; 9]>(task.wrapping_add(CHILDREN)).unwrap_or_default();
        open.extend(children[..count].iter().rev());
    }
    None
}

pub(crate) fn interaction(base: usize) -> Option<Interaction> {
    let tasks = player_component(base, TASKS)?;
    let task = LISTS.iter().find_map(|l| task(peek::<usize>(tasks.wrapping_add(*l)).filter(|l| *l != 0)?))?;
    let (target, shared) = (peek::<u32>(task.wrapping_add(TARGET))?, peek::<u32>(task.wrapping_add(SHARED))?);
    let state = || {
        let [first, size, _, _, _, marks, must] = peek::<[usize; 7]>(peek::<usize>(base + SHARED_POOL)?)?;
        let index = (shared & 0x1_FFFF) as usize;
        let mark = peek::<u32>(marks.wrapping_add(4 * index))?;
        let valid = mark ^ shared <= 0x1_FFFF && mark & must as u32 == must as u32 && peek::<u8>(task.wrapping_add(UNUSED.0))? & UNUSED.1 == 0;
        peek::<u32>(peek::<usize>(first.wrapping_add(index * (size & 0xFFFF_FFFF) + STATE)).filter(|_| valid)?.wrapping_add(NAME))
    };
    Some(Interaction { target, state: state().unwrap_or(0) })
}

// ---- Detection -------------------------------------------------------------

/// One hand of the player relative to the animal.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Hand {
    /// Position of the palm relative to the animal's root, which removes the animal's own movement (m).
    pos: Pos,
    /// Distance between the nearest point of the hand and the nearest bone (m), and the unit vector from the body axis to the palm.
    gap: f32,
    normal: Pos,
    /// Position along the body: 0 at the head, 1 at the pelvis.
    along: f32,
    /// Distance of the palm to the head bone, and its height above that (m).
    mouth: f32,
    height: f32,
}

/// `points`: wrist, base and tip of the middle finger, as far as available. `bones`: all of the animal's bones.
fn hand(points: &[Pos], bones: &[Pos], [head, pelvis, root]: [Pos; 3]) -> Option<Hand> {
    let palm = match points {
        [] => return None,
        [wrist] => *wrist,
        [wrist, finger, ..] => std::array::from_fn(|i| 0.5 * (wrist[i] + finger[i])),
    };
    let gap = points.iter().flat_map(|p| bones.iter().map(|b| distance(*p, *b))).min_by(f32::total_cmp)?;
    let back = sub(pelvis, head);
    let along = (dot(sub(palm, head), back) / dot(back, back).max(1e-4)).clamp(0.0, 1.0);
    let axis: Pos = std::array::from_fn(|i| head[i] + along * back[i]);
    let normal = sub(palm, axis).map(|x| x / distance(palm, axis).max(1e-3));
    Some(Hand { pos: sub(palm, root), gap, normal, along, mouth: distance(palm, head), height: palm[2] - head[2] })
}

/// The state of the title's interaction task with the animal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GameState {
    Feeding,
    Petting,
    /// No contact effects: scolding, or the end of a feeding.
    NoContact,
    Other,
}

impl GameState {
    fn of(state: u32) -> Self {
        match state {
            _ if FEED.contains(&state) => Self::Feeding,
            _ if PET.contains(&state) => Self::Petting,
            _ if SCOLD.contains(&state) || WITHDRAW.contains(&state) => Self::NoContact,
            _ => Self::Other,
        }
    }
}

/// All measurements of one frame.
struct Sample {
    /// Game time (s).
    at: f64,
    species: Species,
    /// Distance between head and pelvis (m).
    length: f32,
    /// Left and right hand; None: the skeletons are not readable. Whether finger positions are available.
    hands: Option<[Hand; 2]>,
    fingers: bool,
    /// Speed of the player and of the animal (m/s).
    speeds: [f32; 2],
    /// The player bends down, is unarmed and not fighting.
    ready: bool,
    game: Option<GameState>,
}

/// Limits as a constant plus a part of the animal's length (m): gap that counts as contact, additional gap if only the wrist is
/// known, and distance of the palm to the head bone while feeding.
const CONTACT: [f32; 2] = [0.05, 0.19];
const WRIST: f32 = 0.06;
const MOUTH: [f32; 2] = [0.12, 0.10];
/// Factor for these limits while the title reports an interaction with the animal, and the hysteresis for an existing contact.
const CONFIRMED: f32 = 1.15;
const HYSTERESIS: f32 = 1.25;
/// The first contact is found before the hand has reached the body. For this time (s) its path still belongs to the approach.
const SETTLES: f64 = 0.12;
/// Without a reported interaction: largest speed of the player and of the animal (m/s), and largest animal (m).
const STILL: [f32; 2] = [0.35, 0.50];
const LARGE: f32 = 1.2;
/// Feeding without a reported state: largest speed of the hand (m/s) and height of the palm above the head bone (m).
const HAND_STILL: f32 = 0.16;
const BELOW_HEAD: f32 = 0.03;
/// Time until a new action is accepted (s), with and without a reported interaction; time after the last contact until it ends (s).
const ACCEPT: [f64; 2] = [0.0, 0.40];
const RELEASE: f64 = 1.1;
/// If the skeletons are not readable, the reported state alone is used after this time (s).
const STATE_ONLY: f64 = 0.8;
/// Smoothing time constant of the hand speed (s), and the largest speed taken from a single frame (m/s).
const SMOOTHING: f32 = 0.10;
const FASTEST: f32 = 3.0;

/// Splits the path of a hand into motions between turning points and stops.
#[derive(Clone, Copy)]
struct Path {
    from: Pos,
    since: f64,
    /// The point furthest from `from` so far, the time it was reached and its distance.
    peak: Pos,
    peak_at: f64,
    reach: f32,
    last: Pos,
    /// Time without movement (s).
    rest: f32,
    /// The current motion has been reported while it was still going on.
    reported: bool,
}
/// A motion ends when the hand has come back by this distance or by this part of the motion (m); shorter motions are ignored (m).
/// It also ends when the hand is slower than this (m/s) for this long (s).
const RETURN: (f32, f32) = (0.008, 0.15);
const SHORTEST: f32 = 0.022;
const REST: (f32, f32) = (0.05, 0.09);
/// A motion that reaches this distance (m) is reported at once and not only at its end.
const LONG: f32 = 0.10;
/// Smallest part of the motion towards the body that makes it an inward one.
const INWARD: f32 = 0.55;

impl Path {
    const NEW: Self = Self { from: [0.0; 3], since: 0.0, peak: [0.0; 3], peak_at: 0.0, reach: 0.0, last: [0.0; 3], rest: 0.0, reported: false };

    fn restart(&mut self, at: f64, pos: Pos) {
        *self = Self { from: pos, since: at, peak: pos, peak_at: at, reach: 0.0, last: pos, rest: 0.0, reported: false };
    }

    /// Adds the position after another `dt` seconds. If a motion has ended or has become a long one: its distance, its speed, whether
    /// it was directed against `normal`, and how long ago it ended (s).
    fn step(&mut self, at: f64, dt: f32, pos: Pos, normal: Pos) -> Option<(f32, f32, bool, f32)> {
        let reach = distance(pos, self.from);
        if reach > self.reach {
            (self.peak, self.peak_at, self.reach) = (pos, at, reach);
        }
        self.rest = if distance(pos, self.last) < REST.0 * dt { self.rest + dt } else { 0.0 };
        self.last = pos;
        let direction = sub(self.peak, self.from).map(|x| x / self.reach.max(1e-4));
        let returned = self.reach - dot(sub(pos, self.from), direction);
        if self.reach < SHORTEST {
            if self.rest > REST.1 {
                self.restart(at, pos);
            }
            return None;
        }
        let ended = returned >= RETURN.0.max(RETURN.1 * self.reach) || self.rest >= REST.1;
        if !ended && (self.reported || self.reach < LONG) {
            return None;
        }
        let motion = (self.reach, self.reach / ((self.peak_at - self.since) as f32).max(dt), -dot(direction, normal) > INWARD, (at - self.peak_at) as f32);
        let known = std::mem::replace(&mut self.reported, true);
        if ended {
            let (peak, peak_at) = (self.peak, self.peak_at);
            self.restart(peak_at, peak);
            (self.peak, self.peak_at, self.reach, self.last) = (pos, at, distance(pos, peak), pos);
        }
        (!known).then_some(motion)
    }
}

/// Decides per frame whether an animal is being fed or petted.
struct Detector {
    at: f64,
    /// The accepted action, the candidate and the time since when it applies, and the time of the last contact.
    action: Option<Action>,
    candidate: (Option<Action>, f64),
    contact_at: f64,
    /// The active hand, and per hand: speed (m/s), contact with the body, and path.
    active: usize,
    speeds: [f32; 2],
    touching: [bool; 2],
    paths: [Path; 2],
    /// Start of the latest contact of each hand.
    touched: [f64; 2],
    /// The reported state and since when it applies.
    game: (Option<GameState>, f64),
}

impl Detector {
    const NEW: Self = Self { at: 0.0, action: None, candidate: (None, 0.0), contact_at: 0.0, active: 1, speeds: [0.0; 2], touching: [false; 2], paths: [Path::NEW; 2], touched: [0.0; 2], game: (None, 0.0) };

    /// The state of the interaction after this frame, and the motions that ended, with the time since then (s).
    fn step(&mut self, s: &Sample) -> (Option<Contact>, Vec<(Motion, f32)>) {
        let dt = (s.at - self.at) as f32;
        let first = !(0.0..0.5).contains(&dt);
        self.at = s.at;
        if s.game != self.game.0 || first {
            self.game = (s.game, s.at);
        }
        let confirmed = s.game.is_some_and(|g| g != GameState::NoContact);
        let still = s.speeds[0] < STILL[0] && s.speeds[1] < STILL[1];
        let possible = confirmed || s.game.is_none() && s.ready && still && s.length < LARGE;
        let limit = |[constant, part]: [f32; 2], held: bool| (constant + part * s.length) * if confirmed { CONFIRMED } else { 1.0 } * if held { HYSTERESIS } else { 1.0 };
        let (mut motions, mut feeding) = (Vec::new(), [false; 2]);
        for (i, h) in s.hands.iter().flatten().enumerate() {
            if first {
                (self.speeds[i], self.touching[i]) = (0.0, false);
                self.paths[i].restart(s.at, h.pos);
            } else if dt > 0.0 {
                self.speeds[i] += ((distance(h.pos, self.paths[i].last) / dt).min(FASTEST) - self.speeds[i]) * (dt / SMOOTHING).min(1.0);
            }
            let held = self.touching[i];
            self.touching[i] = possible && h.gap < limit(CONTACT, held) + if s.fingers { 0.0 } else { WRIST };
            let offered = s.game == Some(GameState::Feeding) || self.speeds[i] < HAND_STILL && h.height < BELOW_HEAD;
            feeding[i] = possible && s.game != Some(GameState::Petting) && offered && h.mouth < limit(MOUTH, self.action == Some(Action::Feeding));
            if self.touching[i] && !held && !first {
                // The approach ends with the contact, which is a pat as fast as the hand is.
                motions.push((Motion { right: i == 1, inward: true, distance: h.gap, speed: self.speeds[i] }, 0.0));
                self.touched[i] = s.at;
                self.paths[i].restart(s.at, h.pos);
            } else if (0.0..SETTLES).contains(&(s.at - self.touched[i])) {
                self.paths[i].restart(s.at, h.pos);
            } else if !first && let Some((length, speed, inward, ago)) = self.paths[i].step(s.at, dt, h.pos, h.normal).filter(|_| held || self.touching[i]) {
                motions.push((Motion { right: i == 1, inward, distance: length, speed }, ago));
            }
        }
        // The active hand changes only if the other one is clearly nearer.
        let nearer = |by: fn(&Hand) -> f32, which: [bool; 2]| match (s.hands, which) {
            (Some(h), [true, true]) => Some(if by(&h[1 - self.active]) < 0.7 * by(&h[self.active]) { 1 - self.active } else { self.active }),
            (Some(_), [left, right]) => if left { Some(0) } else { right.then_some(1) },
            (None, _) => None,
        };
        let state_only = s.hands.is_none() && s.at - self.game.1 > STATE_ONLY;
        let now = match (nearer(|h| h.mouth, feeding), s.game) {
            (Some(i), _) => Some((Action::Feeding, i)),
            (None, Some(GameState::Feeding)) => state_only.then_some((Action::Feeding, 1)),
            (None, game) => nearer(|h| h.gap, self.touching).map(|i| (Action::Petting, i)).or((state_only && game == Some(GameState::Petting)).then_some((Action::Petting, 1))),
        };
        if now.map(|n| n.0) != self.candidate.0 || first {
            self.candidate = (now.map(|n| n.0), s.at);
        }
        if let Some((action, i)) = now.filter(|n| self.action == Some(n.0) || s.at - self.candidate.1 >= ACCEPT[usize::from(!confirmed)]) {
            (self.action, self.contact_at, self.active) = (Some(action), s.at, i);
        }
        if !(0.0..=RELEASE).contains(&(s.at - self.contact_at)) || s.game == Some(GameState::NoContact) {
            self.action = None;
        }
        let contact = self.action.map(|action| {
            let along = s.hands.map_or(0.3, |h| h[self.active].along);
            Contact { species: s.species, action, right: self.active == 1, touching: now.is_some_and(|n| n.0 == action), speed: self.speeds[self.active], along }
        });
        motions.retain(|_| self.action == Some(Action::Petting));
        (contact, motions)
    }
}

// ---- Script side -----------------------------------------------------------

/// Interval of the search for an animal (s), and of the search through the whole ped pool (s).
const SEARCH: f64 = 0.25;
const SEARCH_ALL: f64 = 1.0;
/// No search while the player moves faster than this (m/s).
const FAST: f32 = 1.6;
/// The player bends down if the head bone is lower than this above the feet (m).
const BENT: f32 = 1.36;
/// Diagnostic builds: distance up to which measurements are logged (m), interval (s) and maximum number of lines.
const TRACE: (f32, f64, u32) = (1.6, 0.2, 700);

/// The animal near the player, and both skeletons.
struct Target {
    handle: u32,
    species: u32,
    animal: Skeleton,
    /// Parts of head and pelvis; largest distance between them so far (m).
    ends: [Option<usize>; 2],
    length: f32,
    /// The map sector that all positions are relative to.
    sector: [i32; 2],
    player: Skeleton,
    head: Option<usize>,
    feet: [Option<usize>; 2],
    hands: [[Option<usize>; 3]; 2],
}

impl Target {
    fn new(base: usize, player: usize, at: usize, ped: &One, species: u32) -> Option<Self> {
        let (animal, player) = (Skeleton::new(base, at)?, Skeleton::new(base, player)?);
        let sector = [0, 1].map(|i| (ped.place[i] / 32.0).round() as i32);
        Some(Self {
            handle: ped.of, species, animal, ends: [HEAD, PELVIS].map(|n| animal.part(n)), length: 0.0, sector,
            player, head: player.part(HEAD), feet: FEET.map(|n| player.part(n)), hands: HANDS.map(|h| h.map(|n| player.part(n))),
        })
    }

    /// Both hands relative to the animal, and the height of the player's head above the feet (m).
    fn measure(&mut self) -> Option<([Hand; 2], Option<f32>)> {
        let (animal, player) = (self.animal.pose(self.sector)?, self.player.pose(self.sector)?);
        let bones = self.animal.positions(&animal)?;
        let [head, pelvis] = self.ends.map(|p| p.and_then(|p| bones.get(p).copied()));
        // Without named bones: the two parts with the largest horizontal distance, the higher one as the head.
        let (head, pelvis) = head.zip(pelvis).or_else(|| {
            let flat = |a: Pos, b: Pos| (a[0] - b[0]).hypot(a[1] - b[1]);
            let furthest = |from: Pos| bones.iter().copied().max_by(|a, b| flat(*a, from).total_cmp(&flat(*b, from)));
            let a = furthest(animal.origin)?;
            let b = furthest(a)?;
            Some(if a[2] > b[2] { (a, b) } else { (b, a) })
        })?;
        self.length = self.length.max(distance(head, pelvis)).clamp(0.15, 3.0);
        let position = |p: Option<usize>| p.and_then(|p| player.part(p));
        let hands = self.hands.map(|h| {
            let points: Vec<Pos> = h.into_iter().filter_map(position).collect();
            hand(&points, &bones, [head, pelvis, animal.origin])
        });
        let [Some(left), Some(right)] = hands else { return None };
        let feet = self.feet.iter().filter_map(|f| position(*f)).map(|f| f[2]).reduce(f32::min);
        Some(([left, right], position(self.head).zip(feet).map(|(head, feet)| head[2] - feet)))
    }

    fn effect(&self) -> Species {
        match self.species {
            DOG => Species::Dog,
            _ if self.species == CAT || (0.01..SMALL).contains(&self.length) => Species::Cat,
            _ => Species::Other,
        }
    }
}

/// Values that come from natives.
trait Natives {
    /// World position of a bone of the player.
    fn bone(&self, number: u32) -> Option<Pos>;
    /// The player holds a weapon, fights or is in ragdoll.
    fn busy(&self) -> bool;
}

struct Tracker {
    /// Game time of the next search, and of the next search through the whole pool (s).
    due: [f64; 2],
    target: Option<Target>,
    detector: Detector,
    /// Positions of player and animal in the last frame with its time (s), and their speeds (m/s).
    last: Option<([Pos; 2], f64)>,
    speeds: [f32; 2],
    /// For the log: the running action, its start (s) and what it was detected by.
    running: Option<(Action, Species, f64, String)>,
    /// Diagnostic builds: name hash of the title's state, time of the next line (s) and number of lines.
    state: u32,
    next_line: f64,
    lines: u32,
}

impl Tracker {
    const fn new() -> Self {
        Self { due: [0.0; 2], target: None, detector: Detector::NEW, last: None, speeds: [0.0; 2], running: None, state: 0, next_line: 0.0, lines: 0 }
    }

    /// No animal is near.
    fn reset(&mut self) {
        if self.target.take().is_some() {
            set(None);
            self.log(None);
        }
        (self.detector, self.state) = (Detector::NEW, 0);
    }

    /// Logs the action that has ended and remembers the new one.
    fn log(&mut self, running: Option<(Action, Species, f64, String)>) {
        if let Some((action, species, since, source)) = std::mem::replace(&mut self.running, running) {
            tracing::info!("animals: {action:?}, {species:?}, {:.1} s, detected by {source}", self.detector.at - since);
        }
    }

    /// Processes one frame at game time `at`. None: the title's data is not readable.
    fn frame(&mut self, base: usize, at: f64, natives: &impl Natives) -> Option<()> {
        let ped = player_ped(base)?;
        let (player, peds) = (one(ped, PEOPLE)?, pool(base, PEOPLE)?);
        // Game time stands still while the game is paused.
        let dt = self.last.map_or(0.0, |(_, then)| (at - then) as f32);
        if self.last.is_some() && dt == 0.0 {
            return Some(());
        }
        let speed = |was: f32, now: Pos, then: Pos| if (0.001..0.5).contains(&dt) { was + (distance(now, then) / dt - was) * (dt / 0.15).min(1.0) } else { 0.0 };
        let last = self.last.map_or([player.place; 2], |l| l.0);
        self.speeds[0] = speed(self.speeds[0], player.place, last[0]);
        let mut animal = self.target.as_ref().and_then(|t| one(peds.find(t.handle)?, PEOPLE)).filter(|a| distance(a.place, player.place) < 1.2 * RANGE && alive(base, a.of));
        if animal.is_none() {
            self.reset();
        }
        // Game time restarts when a save is loaded.
        self.due = self.due.map(|due| if due > at + 2.0 { at } else { due });
        if at >= self.due[0] && self.speeds[0] < FAST {
            let all = at >= self.due[1];
            self.due = [at + SEARCH, if all { at + SEARCH_ALL } else { self.due[1] }];
            // During an interaction the target is kept.
            let found = match animal.filter(|_| self.detector.action.is_some()) {
                Some(animal) => self.target.as_ref().map(|t| (animal, t.species)),
                None => nearest(base, &player, all),
            };
            let new = found.and_then(|(of, species)| Target::new(base, ped, peds.find(of.of)?, &of, species));
            match (new, &mut self.target) {
                (Some(new), Some(target)) if new.handle == target.handle => {
                    // The title may replace a skeleton instance at any time.
                    if (new.animal, new.player) != (target.animal, target.player) {
                        *target = Target { length: target.length, ..new };
                    }
                }
                (Some(new), _) => {
                    self.reset();
                    (animal, self.target) = (found.map(|f| f.0), Some(new));
                    self.describe(base, &player, natives);
                }
                _ => {}
            }
        }
        let (Some(animal), Some(target)) = (animal, self.target.as_mut()) else {
            self.last = Some(([player.place; 2], at));
            return Some(());
        };
        // The speed of a new target is not known yet.
        self.speeds[1] = if self.detector.at > 0.0 { speed(self.speeds[1], animal.place, last[1]) } else { 0.0 };
        self.last = Some(([player.place, animal.place], at));
        let state = interaction(base).filter(|i| i.target == target.handle).map(|i| i.state);
        self.state = state.unwrap_or(0);
        let game = state.map(GameState::of);
        let measured = target.measure();
        let (hands, head) = (measured.map(|m| m.0), measured.and_then(|m| m.1));
        let ready = game.is_none() && head.is_some_and(|height| height < BENT) && !natives.busy();
        let sample = Sample { at, species: target.effect(), length: target.length, hands, fingers: target.hands[1][1].is_some(), speeds: self.speeds, ready, game };
        let (contact, motions) = self.detector.step(&sample);
        set(contact);
        motions.iter().for_each(|(motion, ago)| push(*motion, *ago));
        if contact.map(|c| c.action) != self.running.as_ref().map(|r| r.0) {
            let source = || game.map_or("hand position".to_owned(), |game| format!("game state {game:?}"));
            self.log(contact.map(|c| (c.action, c.species, at, source())));
        }
        if measure::ON {
            self.trace(&sample, contact, &motions, head, distance(animal.place, player.place));
        }
        Some(())
    }

    /// Diagnostic builds: logs what is known about a new target.
    fn describe(&mut self, base: usize, player: &One, natives: &impl Natives) {
        let Some(t) = self.target.as_mut().filter(|_| measure::ON && self.lines < TRACE.2) else { return };
        self.lines += 1;
        let (readable, sector) = (t.measure().is_some(), t.sector.map(|s| 32.0 * s as f32));
        let hand = t.player.pose(t.sector).and_then(|p| p.part(t.hands[1][0]?));
        let offset = hand.zip(natives.bone(HANDS[1][0])).map(|(a, b)| distance(a, [b[0] - sector[0], b[1] - sector[1], b[2]]));
        let animal = pool(base, PEOPLE).and_then(|peds| one(peds.find(t.handle)?, PEOPLE));
        tracing::info!(
            "animals: found at {:.1} m: model {:#x}, species {:08X}, length {:.2} m, {} bones, {} parts, head and pelvis parts {:?}, skeletons readable: {readable}; right hand {:?}, offset to the native position {offset:.3?} m",
            animal.map_or(0.0, |a| distance(a.place, player.place)), animal.and_then(|a| named(base, a.made)).unwrap_or(0), t.species, t.length, t.animal.bones, t.animal.parts, t.ends, t.hands[1],
        );
    }

    /// Diagnostic builds: logs the measurements near an animal.
    fn trace(&mut self, s: &Sample, contact: Option<Contact>, motions: &[(Motion, f32)], head: Option<f32>, away: f32) {
        let due = away < TRACE.0 && s.at >= self.next_line;
        if !(due || contact.is_some() && !motions.is_empty()) || self.lines >= TRACE.2 {
            return;
        }
        (self.next_line, self.lines) = (s.at + TRACE.1, self.lines + 1);
        let hands: Vec<String> = s.hands.iter().flatten().zip(["left", "right"]).enumerate().map(|(i, (h, name))| {
            format!("{name}: gap {:.2} m, along {:.2}, mouth {:.2} m, height {:+.2} m, {:.2} m/s{}", h.gap, h.along, h.mouth, h.height, self.detector.speeds[i], if self.detector.touching[i] { ", contact" } else { "" })
        }).collect();
        let motions: Vec<String> = motions.iter().map(|(m, ago)| format!("{} {} {:.3} m at {:.2} m/s, {:.0} ms ago", if m.right { "right" } else { "left" }, if m.inward { "inward" } else { "along" }, m.distance, m.speed, 1000.0 * ago)).collect();
        tracing::info!(
            "animals: t {:.2} s, {:?}, {away:.2} m away, length {:.2} m; {}; head height {head:.2?} m; speeds {:.2?} m/s; game state {:08X}; motions [{}]; {:?}",
            s.at % 1000.0, s.species, s.length, if hands.is_empty() { "hands not readable".to_owned() } else { hands.join("; ") }, s.speeds, self.state, motions.join("; "), contact.map(|c| (c.action, c.touching)),
        );
    }
}

/// GET_PED_BONE_COORDS (ped, bone number, x, y, z) -> vector; IS_PED_IN_MELEE_COMBAT and IS_PED_RAGDOLL (ped) -> bool.
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const IN_MELEE_COMBAT: u64 = 0xE152_AEA6_B1DF_64D3;
const IN_RAGDOLL: u64 = 0xA7E3_A4AA_B81B_1688;

struct Script<'a>(&'a Api, [u64; 2]);

impl Natives for Script<'_> {
    fn bone(&self, number: u32) -> Option<Pos> {
        let Script(api, ped) = self;
        // Vectors are returned in two cells: x and y in the first, z in the second.
        let ask = || api.ask(BONE_COORDS, &[ped[0], ped[1], number.into(), 0, 0]);
        api.has(BONE_COORDS).then(ask).map(|[xy, z]| [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits))
    }

    fn busy(&self) -> bool {
        let Script(api, ped) = self;
        crate::title::gun().0 != 0 || [IN_MELEE_COMBAT, IN_RAGDOLL].iter().any(|&id| api.has(id) && api.ask(id, ped)[0] & 0xFF != 0)
    }
}

/// Called from small.rs every frame while the effect is enabled.
pub(crate) fn poll(api: &Api, ped: [u64; 2]) {
    static TRACKER: Mutex<Tracker> = Mutex::new(Tracker::new());
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::title::base();
    let at = if base == 0 || crate::title::driving() { None } else { clock(base) };
    if at.and_then(|at| tracker.frame(base, f64::from(at) / 1000.0, &Script(api, ped))).is_none() {
        tracker.reset();
        (tracker.last, tracker.speeds) = (None, [0.0; 2]);
    }
    if measure::ON {
        probe::animals([tracker.state, tracker.running.as_ref().map_or(0, |r| r.0 as u32)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::{Title, WHO};
    use crate::haptics::animals::{lock, told};
    use Action::*;

    /// A standing cat that faces +y: named bones in model space with the feet at height 0 (m).
    const BONES: [(&str, Pos); 12] = [
        ("SKEL_Head", [0.0, 0.20, 0.27]), ("SKEL_Neck0", [0.0, 0.15, 0.25]), ("SKEL_Spine3", [0.0, 0.10, 0.24]), ("SKEL_Spine2", [0.0, 0.05, 0.24]), ("SKEL_Spine1", [0.0, 0.0, 0.24]), ("SKEL_Spine0", [0.0, -0.05, 0.24]),
        ("SKEL_Pelvis", [0.0, -0.11, 0.24]), ("SKEL_Tail0", [0.0, -0.18, 0.27]), ("SKEL_L_Hand", [-0.04, 0.10, 0.02]), ("SKEL_R_Hand", [0.04, 0.10, 0.02]), ("SKEL_L_Foot", [-0.04, -0.10, 0.02]), ("SKEL_R_Foot", [0.04, -0.10, 0.02]),
    ];
    fn animal(size: f32) -> Vec<Pos> {
        BONES.iter().map(|b| b.1.map(|x| size * x)).collect()
    }

    #[test]
    fn bone_numbers_are_derived_from_names() {
        assert_eq!(([HEAD, PELVIS], FEET, HANDS.map(|h| h[0])), ([21030, 56200], [45454, 33646], [34606, 22798]));
        assert_eq!(bone("skel_spine1"), 14411);
    }

    /// Hand points `height` metres above the fur, at `along` (0 head, 1 pelvis), for an animal `size` times as large as the cat.
    fn above(size: f32, along: f32, height: f32) -> [Pos; 3] {
        let (y, z) = (size * (0.20 - 0.31 * along), size * 0.285 + height);
        [[0.07, y, z + 0.03], [0.0, y, z], [-0.07, y, z - 0.01]]
    }

    /// The left hand is half a metre away.
    fn hands(size: f32, right: [Pos; 3]) -> Option<[Hand; 2]> {
        let bones = animal(size);
        let ends = [bones[0], bones[6], [0.0, 0.0, 0.2]];
        Some([hand(&[[0.9, 0.0, 0.5]], &bones, ends)?, hand(&right, &bones, ends)?])
    }

    fn sample(at: f64, species: Species, size: f32, right: [Pos; 3], game: Option<GameState>) -> Sample {
        Sample { at, species, length: 0.31 * size, hands: hands(size, right), fingers: true, speeds: [0.0; 2], ready: true, game }
    }

    type Run = (Vec<(f64, Option<Contact>)>, Vec<(f64, Motion)>);

    /// The result of each frame at `fps`, with the right hand and the reported state given by `input`.
    fn detect(fps: f64, until: f64, species: Species, size: f32, input: impl Fn(f64) -> ([Pos; 3], Option<GameState>)) -> Run {
        let (mut detector, mut contacts, mut motions) = (Detector::NEW, vec![], vec![]);
        for n in 0..(until * fps) as u32 {
            let t = f64::from(n) / fps;
            let (right, game) = input(t);
            let (contact, ended) = detector.step(&sample(100.0 + t, species, size, right, game));
            contacts.push((t, contact));
            motions.extend(ended.into_iter().map(|(m, ago)| (t - f64::from(ago), m)));
        }
        (contacts, motions)
    }

    /// Four strokes from head to pelvis between 1.0 and 6.6 s: 0.9 s on the fur, 0.5 s back through the air.
    fn strokes(size: f32) -> impl Fn(f64) -> [Pos; 3] {
        move |t| {
            if !(1.0..6.6).contains(&t) {
                return above(size, 0.0, 0.6);
            }
            let phase = (t - 1.0) % 1.4;
            let back = (phase - 0.9) / 0.5;
            if back < 0.0 { above(size, (phase / 0.9) as f32, 0.0) } else { above(size, 1.0 - back as f32, 0.10 + 0.10 * (std::f64::consts::PI * back).sin() as f32) }
        }
    }

    #[test]
    fn strokes_along_a_cat_are_detected() {
        for fps in [22.0, 28.0, 60.0, 120.0] {
            let right = strokes(1.0);
            let (contacts, motions) = detect(fps, 9.0, Species::Cat, 1.0, |t| (right(t), None));
            let at = |t: f64| contacts.iter().find(|c| c.0 >= t).unwrap().1;
            assert!(contacts.iter().all(|(t, c)| c.is_none_or(|c| c.action == Petting && c.right && (1.3..7.7).contains(t))), "{fps}");
            assert!(at(1.6).is_some_and(|c| c.touching && (0.25..0.8).contains(&c.along) && (0.2..0.5).contains(&c.speed)), "{fps}: {:?}", at(1.6));
            assert!([3.2, 4.6, 5.9].iter().all(|t| at(*t).unwrap().touching), "{fps}: contact during the strokes");
            assert!([2.2, 3.6, 5.0].iter().all(|t| at(*t).is_some_and(|c| !c.touching)), "{fps}: no contact between them");
            assert!(at(7.0).is_some_and(|c| !c.touching) && at(8.0).is_none(), "ends about a second after the last contact");
            // Each stroke is reported while it is going on, and each contact as a pat. The first contact is not yet accepted as petting.
            let along: Vec<f64> = motions.iter().filter(|m| !m.1.inward && m.1.distance > 0.09).map(|m| (m.0 - 1.0) % 1.4).collect();
            assert!((3..=4).contains(&along.len()) && along.iter().all(|t| (0.3..0.7).contains(t)), "{fps}: {motions:.2?}");
            assert_eq!(motions.iter().filter(|m| m.1.inward).count(), 3, "{fps}: {motions:.2?}");
            // With the reported state, the first ones count, too.
            let (_, motions) = detect(fps, 9.0, Species::Cat, 1.0, |t| (right(t), Some(GameState::Petting)));
            let count = |inward: bool| motions.iter().filter(|m| m.0 < 6.5 && m.1.inward == inward && (inward || m.1.distance > 0.09)).count();
            assert_eq!((count(true), count(false)), (4, 4), "{fps}: {motions:.2?}");
        }
    }

    #[test]
    fn feeding_needs_a_still_palm_below_the_head() {
        let palm = |t: f64| if (1.0..5.0).contains(&t) { [[0.10, 0.27, 0.16], [0.03, 0.26, 0.17], [-0.05, 0.25, 0.18]] } else { [[0.5, 0.5, 0.5]; 3] };
        let (contacts, motions) = detect(28.0, 8.0, Species::Cat, 1.0, |t| (palm(t), None));
        let at = |t: f64| contacts.iter().find(|c| c.0 >= t).unwrap().1;
        assert!(at(1.35).is_none() && at(2.0).is_some_and(|c| c.action == Feeding && c.touching && c.right) && at(4.9).is_some());
        assert!(at(5.3).is_some_and(|c| !c.touching) && at(6.5).is_none() && motions.is_empty());
        // With the reported state: accepted sooner and at a larger distance, and never taken for petting.
        let further = |t: f64| palm(t).map(|p| [p[0], p[1] + 0.04, p[2]]);
        let (contacts, _) = detect(28.0, 8.0, Species::Cat, 1.0, |t| (further(t), Some(GameState::Feeding)));
        assert!(contacts.iter().all(|(t, c)| c.is_some_and(|c| c.touching) == (1.0..5.0).contains(t)));
        assert!(contacts.iter().all(|c| c.1.is_none_or(|c| c.action == Feeding)));
    }

    /// The two variants of feeding a cat: the hand comes near its body before it reaches the mouth, and passes it again as it is
    /// withdrawn. Neither is petting, and the contact ends with the state in which the hand is withdrawn.
    #[test]
    fn feeding_a_cat_is_not_petting_before_or_after() {
        for [approach, stays, withdraws] in [[0x88AA_CDF0, 0xF010_4E12, 0x3D44_73E0], [0x412B_3019, 0x7CAC_BDDA, 0xB90A_29BF]] {
            let palm = |t: f64| {
                let away = ((1.2 - t).max(t - 6.4).max(0.0) * 0.25) as f32;
                [[0.10, 0.27, 0.16 + away], [0.03, 0.26, 0.17 + away], [-0.05, 0.25, 0.18 + away]]
            };
            let state = |t: f64| GameState::of(if t < 3.0 { approach } else if t < 6.0 { stays } else { withdraws });
            let (contacts, _) = detect(28.0, 8.0, Species::Cat, 1.0, |t| (palm(t), Some(state(t))));
            assert!(contacts.iter().all(|c| c.1.is_none_or(|c| c.action == Feeding)), "{contacts:?}");
            let felt: Vec<f64> = contacts.iter().filter(|c| c.1.is_some()).map(|c| c.0).collect();
            assert!((0.1..1.2).contains(&felt[0]) && (5.9..6.1).contains(felt.last().unwrap()), "{} to {}", felt[0], felt.last().unwrap());
        }
        assert_eq!([PET[1], SCOLD[0], 0x4BF0_981C].map(GameState::of), [GameState::Petting, GameState::NoContact, GameState::Other]);
    }

    #[test]
    fn a_hand_near_an_animal_is_not_enough() {
        let detected = |change: fn(&mut Sample)| {
            let mut detector = Detector::NEW;
            (0..90).map(|n| { let mut s = sample(50.0 + f64::from(n) / 30.0, Species::Dog, 2.5, above(2.5, 0.4, 0.0), None); change(&mut s); detector.step(&s).0 }).any(|c| c.is_some())
        };
        assert!(detected(|_| {}));
        assert!(!detected(|s| s.ready = false) && !detected(|s| s.speeds = [1.0, 1.0]) && !detected(|s| s.speeds = [0.0, 2.0]) && !detected(|s| s.length = 1.9));
        // The reported state replaces these conditions, except for scolding.
        assert!(detected(|s| (s.ready, s.length, s.game) = (false, 1.9, Some(GameState::Petting))) && detected(|s| s.game = Some(GameState::Other)));
        assert!(!detected(|s| s.game = Some(GameState::NoContact)));
        // At 5 cm above the fur there is contact only with the wider limit.
        let hovering = |game| detect(30.0, 3.0, Species::Dog, 2.5, |_| (above(2.5, 0.4, 0.09), game)).0.iter().any(|c| c.1.is_some());
        assert_eq!([None, Some(GameState::Petting)].map(hovering), [false, true]);
    }

    #[test]
    fn the_reported_state_is_used_alone_without_skeletons() {
        let mut detector = Detector::NEW;
        let mut run = |from: f64, game: Option<GameState>| -> Vec<Option<Contact>> {
            (0..60).map(|n| detector.step(&Sample { hands: None, ..sample(from + f64::from(n) / 30.0, Species::Cat, 1.0, above(1.0, 0.0, 9.0), game) }).0).collect()
        };
        assert!(run(10.0, None).iter().all(Option::is_none));
        let petting = run(12.0, Some(GameState::Petting));
        assert!(petting[..24].iter().all(Option::is_none) && petting[30..].iter().all(|c| c.is_some_and(|c| c.action == Petting && c.touching)));
        assert!(run(14.0, Some(GameState::Feeding))[36..].iter().all(|c| c.is_some_and(|c| c.action == Feeding)));
        assert!(run(16.0, Some(GameState::NoContact)).iter().all(Option::is_none));
    }

    /// Pats every 0.36 s, then rubs of 7 cm along the back every 0.22 s: each is reported once, at the right time and with its type.
    #[test]
    fn pats_and_rubs_are_distinguished() {
        for fps in [24.0, 28.0, 45.0, 90.0] {
            let wave = |t: f64, period: f64| (std::f64::consts::TAU * t / period).cos() as f32;
            let right = |t: f64| if t < 3.0 { above(2.5, 0.4, 0.05 + 0.05 * wave(t, 0.36)) } else { above(2.5, 0.10 + 0.045 * wave(t, 0.44), 0.0) };
            let (_, motions) = detect(fps, 5.5, Species::Dog, 2.5, |t| (right(t), Some(GameState::Petting)));
            let pats: Vec<(f64, Motion)> = motions.iter().filter(|m| m.1.inward && m.0 < 2.95).copied().collect();
            assert!((6..=8).contains(&pats.len()), "{fps}: {pats:.2?}");
            for (t, m) in pats {
                let late = (t - 0.18 + 0.18).rem_euclid(0.36) - 0.18;
                assert!(late.abs() < 0.6 / fps + 0.02 && (0.07..0.11).contains(&m.distance) && (0.3..0.8).contains(&m.speed) && m.right, "{fps}: {late:.3} {m:?}");
            }
            let rubs: Vec<_> = motions.iter().filter(|m| m.0 > 3.4).collect();
            assert!((8..=11).contains(&rubs.len()) && rubs.iter().all(|m| !m.1.inward && (0.05..0.08).contains(&m.1.distance)), "{fps}: {rubs:.2?}");
        }
    }

    /// The title's memory with the player and one animal beside the player.
    struct Memory {
        title: Title,
        animal: usize,
        /// Root matrix and model-space transforms of the player and of the animal.
        matrices: [usize; 2],
        transforms: [usize; 2],
        life: usize,
        task: usize,
        state: usize,
    }
    const INDEX: u32 = 5;
    const HANDLE: u32 = INDEX | PEOPLE << 17 | 3 << 22;
    const PARTS: usize = 21;

    impl Memory {
        /// `structure`: the animal's skeleton is reached through its physical structure instead of its drawable.
        fn new(species: u32, structure: bool) -> Self {
            let mut t = Title::new();
            let components = t.sorts((0x6_0000, 0xABB_EECC), WHO, &[(0x0B, 0x500), (TASKS, 0x800), (ANIMAL, 0x20)]);
            // The animal component belongs to the animal only.
            let places = peek::<usize>(t.base() + 0xABB_EECC + 0xC).unwrap();
            (t.put(places + 2 * (WHO as usize * 128 + ANIMAL), u16::MAX), t.put(places + 2 * (INDEX as usize * 128 + ANIMAL), 4u16));
            t.put(components[0] + 0x380, t.base() + 0x634_D300);
            let (pool, entries, marks) = (t.lump(0x40), t.lump(16 * 0x200), t.lump(4 * 64));
            t.at(crate::passing::POOLS + 8 * PEOPLE as usize, pool);
            t.put(pool, [entries, 0x200 | 16 << 32, 0, 0, 0, marks, 1]);
            t.put(marks + 4 * INDEX as usize, 3 << 17 | 1u32);
            let (animal, model, life) = (entries + 0x200 * INDEX as usize, t.lump(0x300), t.lump(64));
            (t.at(LIFE, life), t.put(model + SPECIES, species));
            for (at, handle) in [(t.player, 0x6_0000 | WHO), (animal, HANDLE)] {
                (t.put(at + 0x20, model), t.put(at + 0x30, 3u8), t.put(at + 0x9C, handle));
            }
            let (mut matrices, mut transforms) = ([0; 2], [0; 2]);
            let numbers: Vec<u32> = BONES.iter().map(|b| bone(b.0)).chain(HANDS.iter().flat_map(|h| h[1..].to_vec())).collect();
            for (i, at) in [t.player, animal].into_iter().enumerate() {
                let (skeleton, all, table, hash, drawable) = (t.lump(0x200), t.lump(2 * PARTS * SIZE + EXTRA + 2 * 40), t.lump(0x80), t.lump(8 * 64), t.lump(0x20));
                matrices[i] = t.lump(64);
                (t.put(skeleton, [all, matrices[i]]), t.put(skeleton + TABLES, 1u32), t.put(skeleton + TABLE, table), t.put(skeleton + COUNTS, [40u32, PARTS as u32]));
                (t.put(table + HASH_SIZE, [64u32, 1]), t.put(table + 0x20, hash), t.put(table + COVERS, 40u16));
                (0..64).for_each(|n| t.put(hash + 8 * n, [u32::MAX, 0]));
                // Name n is bone n + 3 and moves part n + 2.
                for (n, number) in numbers.iter().enumerate() {
                    let free = (0..64).map(|k| hash + 8 * ((*number as usize + k) % 64)).find(|at| peek::<u32>(*at) == Some(u32::MAX)).unwrap();
                    (t.put(free, [*number, n as u32 + 3]), t.put(all + 2 * PARTS * SIZE + EXTRA + 2 * (n + 3), n as i16 + 2));
                }
                transforms[i] = all + PARTS * SIZE + EXTRA;
                (t.put(drawable + 0x10, skeleton), t.put(at + 0xF0, drawable));
                if i == 1 && structure {
                    let table = crate::ground::HANGS + 0x238;
                    let (component, whole) = (t.sorts((0x6_0000, table + 0x14), INDEX, &[(9, 0x20)])[0], t.lump(0x200));
                    (t.at(table + 0x61, 9u8), t.put(component + 0x18, whole), t.put(whole + 0x1A0, skeleton), t.put(drawable + 0x10, 0usize));
                }
            }
            // A root task of another type with the interaction task as its child.
            let (list, root, task) = (t.lump(0x60), t.lump(0x100), t.lump(0x400));
            (t.put(components[1] + LISTS[0], list), t.put(list + ACTIVE, 2u32), t.put(list + CHILDREN + 16, root));
            (t.put(root + TYPE, 0x40_0007u32), t.put(root + CHILD_COUNT, 1u32), t.put(root + CHILDREN, task));
            (t.put(task + TYPE, 0x18_000Eu32), t.put(task + TARGET, HANDLE), t.put(task + SHARED, 9u32 << 17 | 1));
            let (pool, entries, marks, state) = (t.lump(0x40), t.lump(2 * 0x2300), t.lump(8), t.lump(0x10));
            (t.at(SHARED_POOL, pool), t.put(pool, [entries, 0x2300, 0, 0, 0, marks, 2]), t.put(marks + 4, 9u32 << 17 | 2), t.put(entries + 0x2300 + STATE, state));
            let memory = Self { title: t, animal, matrices, transforms, life, task, state };
            memory.place(0, [0.0, 0.5, 1.0]);
            memory.place(1, [0.0, 0.0, 0.2]);
            memory.list(true);
            memory
        }

        /// Whether the animal is in the list of nearby peds.
        fn list(&self, listed: bool) {
            let component = player_component(self.title.base(), 0x0B).unwrap();
            (self.title.put(component + 0x380 + 0x68, u32::from(listed)), self.title.put(component + 0x388, HANDLE));
        }

        /// Places the player (0) or the animal (1) relative to (3000, -900, 12), facing west.
        fn place(&self, who: usize, [x, y, z]: Pos) {
            let [x, y] = [3000.0 + x, -900.0 + y];
            let [a, b] = [(x / 32.0).round(), (y / 32.0).round()];
            let place = [x - 32.0 * a, y - 32.0 * b, 12.0 + z, f32::from_bits(u32::from(a as i16 as u16) | u32::from(b as i16 as u16) << 16)];
            (self.title.put([self.title.player, self.animal][who] + 0x70, place), self.title.put(self.matrices[who], [[0.0f32, 1.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], place]));
        }

        /// The animal with the given size, and the bent player with the right hand at these points of the animal's space.
        fn arrange(&self, size: f32, right: [Pos; 3]) {
            let put = |who: usize, name: usize, [x, y, z]: Pos| self.title.put(self.transforms[who] + SIZE * (name + 2) + 16, [x, y, z]);
            animal(size).into_iter().enumerate().for_each(|(n, p)| put(1, n, [p[0], p[1], p[2] - 0.2]));
            // The player's root is 1 m high and 0.5 m beside the animal.
            let own = |p: Pos| [p[0] - 0.5, p[1], p[2] - 1.0];
            for (name, p) in [(0, [0.35, 0.1, 1.15]), (10, [0.5, 0.1, 0.1]), (11, [0.5, -0.1, 0.1]), (8, [0.6, -0.8, 0.5]), (12, [0.6, -0.8, 0.45]), (13, [0.6, -0.8, 0.4]), (9, right[0]), (14, right[1]), (15, right[2])] {
                put(0, name, own(p));
            }
        }
    }

    struct Busy(bool);
    impl Natives for Busy {
        fn bone(&self, _: u32) -> Option<Pos> {
            None
        }
        fn busy(&self) -> bool {
            self.0
        }
    }

    /// Runs the tracker from `from` to `to` (s) at 28 frames per second; returns the last reported contact.
    fn run(memory: &Memory, tracker: &mut Tracker, size: f32, [from, to]: [f64; 2], right: impl Fn(f64) -> [Pos; 3]) -> Option<Contact> {
        let mut last = None;
        set(None);
        for n in 0..((to - from) * 28.0) as u32 {
            let t = from + f64::from(n) / 28.0;
            memory.arrange(size, right(t));
            assert!(tracker.frame(memory.title.base(), 500.0 + t, &Busy(false)).is_some());
            last = told().0;
        }
        last
    }

    #[test]
    fn skeletons_and_animals_are_read_from_memory() {
        let _lock = lock();
        for structure in [false, true] {
            let memory = Memory::new(CAT, structure);
            let (base, right) = (memory.title.base(), strokes(1.0));
            memory.arrange(1.0, above(1.0, 0.0, 0.5));
            let s = Skeleton::new(base, memory.animal).unwrap();
            assert_eq!((s.parts, s.bones, s.part(HEAD), s.part(PELVIS), s.part(77)), (PARTS, 40, Some(2), Some(8), None));
            let mut tracker = Tracker::new();
            assert_eq!(run(&memory, &mut tracker, 1.0, [0.0, 1.0], &right), None);
            let target = tracker.target.as_ref().unwrap();
            assert!(target.handle == HANDLE && target.species == CAT && target.effect() == Species::Cat && (target.length - 0.31).abs() < 0.02, "{}", target.length);
            let c = run(&memory, &mut tracker, 1.0, [1.0, 1.7], &right).unwrap();
            assert!(c.species == Species::Cat && c.action == Petting && c.right && c.touching && (0.4..0.9).contains(&c.along), "{c:?}");
            // The effect ends as soon as the animal is dead.
            memory.title.put(memory.life + INDEX as usize, 5u8);
            assert_eq!(run(&memory, &mut tracker, 1.0, [1.7, 1.75], &right), None);
            memory.title.put(memory.life + INDEX as usize, 0u8);
            assert!(run(&memory, &mut tracker, 1.0, [1.75, 3.3], &right).is_some());
            assert_eq!(run(&memory, &mut tracker, 1.0, [3.3, 9.0], &right), None);
        }
    }

    #[test]
    fn the_effect_depends_on_the_species() {
        let _lock = lock();
        let (dog, other, small) = (Memory::new(DOG, true), Memory::new(0x1111, true), Memory::new(0x1111, true));
        for (memory, size, expected) in [(&dog, 1.2, Species::Dog), (&other, 2.5, Species::Other), (&small, 1.1, Species::Cat)] {
            let right = above(size, 0.4, 0.0);
            assert_eq!(run(memory, &mut Tracker::new(), size, [0.0, 1.0], |_| right).map(|c| c.species), Some(expected));
            // Not in the list of nearby peds: found through the pool.
            memory.list(false);
            assert_eq!(run(memory, &mut Tracker::new(), size, [0.0, 1.5], |_| right).map(|c| c.species), Some(expected));
            // Out of range; and during a fight.
            memory.place(1, [3.0, 0.0, 0.2]);
            assert_eq!(run(memory, &mut Tracker::new(), size, [0.0, 1.5], |_| right), None);
            memory.place(1, [0.0, 0.0, 0.2]);
            let mut tracker = Tracker::new();
            assert!((0..40).all(|n| { tracker.frame(memory.title.base(), 1.0 + f64::from(n) / 28.0, &Busy(true)); told().0.is_none() }));
        }
        // A fish in the hands of the player.
        let fish = Memory::new(FISH, true);
        let is = |of: &Memory, handle: u32| is_fish(of.title.base(), handle);
        assert_eq!(run(&fish, &mut Tracker::new(), 0.5, [0.0, 1.5], |_| above(0.5, 0.0, 0.0)), None);
        assert_eq!([is(&fish, HANDLE), is(&fish, HANDLE + 1), is(&dog, HANDLE)], [true, false, false]);
        // A person instead of an animal.
        let places = peek::<usize>(dog.title.base() + 0xABB_EECC + 0xC).unwrap();
        dog.title.put(places + 2 * (INDEX as usize * 128 + ANIMAL), u16::MAX);
        assert_eq!(run(&dog, &mut Tracker::new(), 1.2, [0.0, 1.5], |_| above(1.2, 0.4, 0.0)), None);
    }

    #[test]
    fn the_interaction_state_is_read_from_the_task() {
        let _lock = lock();
        let memory = Memory::new(DOG, false);
        let base = memory.title.base();
        assert_eq!(interaction(base), None, "another task type");
        memory.title.put(memory.task + TYPE, 0x18_000Du32);
        memory.title.put(memory.state + NAME, PET[0]);
        assert_eq!(interaction(base), Some(Interaction { target: HANDLE, state: PET[0] }));
        let hovering = above(2.5, 0.4, 0.09);
        assert!(run(&memory, &mut Tracker::new(), 2.5, [0.0, 1.0], |_| hovering).is_some_and(|c| c.action == Petting));
        memory.title.put(memory.state + NAME, SCOLD[1]);
        assert_eq!(run(&memory, &mut Tracker::new(), 2.5, [0.0, 1.0], |_| above(2.5, 0.4, 0.0)), None);
        // Another target; an outdated handle of the shared data; no pool.
        memory.title.put(memory.task + TARGET, HANDLE + 1);
        assert_eq!(run(&memory, &mut Tracker::new(), 2.5, [0.0, 1.0], |_| hovering), None);
        memory.title.put(memory.task + SHARED, 8u32 << 17 | 1);
        assert_eq!(interaction(base).map(|i| i.state), Some(0));
        memory.title.at(SHARED_POOL, 0usize);
        assert_eq!(interaction(base).map(|i| i.state), Some(0));
    }

    #[test]
    fn the_number_of_memory_reads_is_limited() {
        use std::sync::atomic::Ordering::Relaxed;
        let _lock = lock();
        let memory = Memory::new(CAT, true);
        let reads_per_frame = |tracker: &mut Tracker, from: f64| {
            let before = crate::cost::CHECKS.load(Relaxed);
            (0..28).for_each(|n| { tracker.frame(memory.title.base(), from + f64::from(n) / 28.0, &Busy(false)); });
            (crate::cost::CHECKS.load(Relaxed) - before) / 28
        };
        memory.arrange(1.0, above(1.0, 0.4, 0.0));
        let near = reads_per_frame(&mut Tracker::new(), 10.0);
        memory.place(1, [30.0, 0.0, 0.2]);
        let away = reads_per_frame(&mut Tracker::new(), 20.0);
        assert!(near < 90 && away < 16, "{near}, {away}");
    }
}
