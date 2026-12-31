//! Detects hits that the player takes, for haptics/hurt.rs. The title does not report them to scripts: a hit is a loss
//! of health or armour between two frames. Its cause is taken from the title's damage history of the player's ped
//! (damage.rs): who caused the latest damage, and with which weapon. The type of the damage is known only if the natives
//! name the same weapon, as they return the entity that has caused the most damage in total. The side is the direction of
//! the attacker as seen through the camera.
//!
//! Damage by a fall, fire or drowning is no hit; neither is being run over, whose impacts are rendered by
//! haptics/body.rs. In a vehicle only bullets count, and nothing in a cutscene. The title's scripts can clear the damage
//! history: without a recent damage in it, a loss counts as a hit if a ped nearby attacks the player and nothing else
//! explains it ([`unnamed`]).
//!
//! A light blow can also be a cigarette that a ped flicks at the player (falls.rs).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::damage::Record;
use crate::fittings::name;
use crate::haptics::heard::{Begun, Reader};
use crate::haptics::hurt::{Cause, Hit, Part, Weight, hits, stuns};
use crate::haptics::measure::ON;
use crate::trigger::group;
use crate::vh::Api;

/// GET_ENTITY_HEALTH (entity) -> int, GET_ENTITY_MAX_HEALTH (entity, 0) -> int, and the sum of the armour of all body
/// parts (ped) -> float, 0 without armour.
const HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const MOST_HEALTH: u64 = 0x92E8_F3C3_EA28_A89F;
const ARMOUR: u64 = 0x6FC6_758E_4241_EB7C;
/// IS_PED_BEING_STUNNED (ped, weapon; 0: any) -> bool. Also true after a flashbang.
const STUNNED: u64 = 0x4BEC_7117_B045_331C;
/// Natives for the title's damage history of an entity: the entity that caused the last damage (entity) -> entity;
/// whether a certain entity has caused damage within the last ms (entity, attacker, ms, minimum amount (float)) ->
/// bool, and the same for one type of damage (entity, attacker, type, ms, 0, 0) -> bool; and the amount of the last
/// damage by an entity (entity, attacker, output location of the weapon's hash) -> float.
const DAMAGER: u64 = 0xE956_E867_1642_9496;
const DAMAGED: u64 = 0xA82B_4234_B92E_EF97;
const DAMAGED_BY_TYPE: u64 = 0x887F_389D_DD2C_D743;
const AMOUNT: u64 = 0x0B9C_D471_4F59_6CF2;
/// GET_WEAPONTYPE_GROUP (weapon) -> hash of the group; whether a weapon is a knife (weapon) -> bool.
const GROUP: u64 = 0xAE66_00DA_1235_EB35;
const KNIFE: u64 = 0x936E_E6A6_86D1_C108;
/// DOES_ENTITY_EXIST (entity) -> bool; GET_ENTITY_COORDS (entity, 1) -> position.
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

/// Natives for a loss without a known attacker: IS_PED_FALLING and IS_ENTITY_IN_AIR (ped) -> bool; whether an entity is
/// being damaged by fire (entity) -> bool; IS_PED_IN_MELEE_COMBAT (ped) -> bool; GET_MELEE_TARGET_FOR_PED (ped) -> ped;
/// COUNT_PEDS_IN_COMBAT_WITH_TARGET_WITHIN_RADIUS (target, position, radius (m), 0: any type of ped) -> int; and
/// IS_ENTITY_A_PED (entity) -> bool.
const FALLS: [u64; 2] = [0x0E3B_205C_046D_5EFD, 0xB68D_FF49_7791_C813];
const BURNS: u64 = 0x2308_366D_5BBA_BA6D;
const IN_MELEE: u64 = 0xE152_AEA6_B1DF_64D3;
const OPPONENT: u64 = 0xED68_02C6_E75C_1611;
const ATTACKERS: u64 = 0xF54F_F834_CC94_C2DF;
const IS_PED: u64 = 0xD225_B15A_307E_896E;

/// Types of damage, from the title's enum eDamageType.
const MELEE: u64 = 2;
const MELEE_THROWN: u64 = 3;
const BULLET: u64 = 4;
const BULLET_RUBBER: u64 = 5;
const ARROW: u64 = 6;
const EXPLOSIVE: u64 = 7;
const ELECTRIC: u64 = 12;
const RUN_OVER: u64 = 17;
/// Any other one, which is no hit.
const OTHER: u64 = 0;
/// All of them in the order in which they are queried: those of hits first, then the others, such as fire (8), falls
/// (10) and gas (15, 18), so that they are recognized as no hit.
const TYPES: [u64; 17] = [BULLET, MELEE, EXPLOSIVE, BULLET_RUBBER, ARROW, MELEE_THROWN, ELECTRIC, RUN_OVER, 8, 9, 10, 11, 13, 14, 15, 16, 18];
/// Maximum age of the damage that is attributed to a loss (ms of the title's clock).
const RECENT: u64 = 250;
/// After an interruption of more than this, the last readings are no longer compared with the new ones (ms).
const PAUSE: u64 = 400;
/// Minimum interval between two stuns that are detected by electric damage alone (ms), longer than the effect.
const SHOCK: u64 = 2500;
/// Damage as a share of the maximum health: up to the first value a hit counts as light, from the second one on as
/// heavy.
const DAMAGE: [f32; 2] = [0.03, 0.25];
/// Time after a fall within which damage without a known attacker is attributed to it (ms).
const FELL: u64 = 700;
/// Radius within which a ped can be the unknown attacker (m), and the maximum distance of one that strikes with a fist
/// or a weapon in hand.
const NEAR: f32 = 80.0;
const REACHES: f32 = 3.0;
/// Maximum damage by a cigarette, as a share of the maximum health (measured: 0.033, the same as by a light punch); and
/// the time after a blow of the player within which a ped drops one because of it (ms).
const FLICKS: f32 = 0.05;
const KNOCKED: u64 = 700;
type Ped = [u64; 2];
type Place = [f32; 3];

/// Readings of one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Reading {
    who: Ped,
    health: i32,
    armour: f32,
}

/// Health and armour lost between two frames.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Loss {
    was: Reading,
    now: Reading,
}

impl Loss {
    fn health(&self) -> f32 {
        (self.was.health - self.now.health.max(0)).max(0) as f32
    }

    fn armour(&self) -> f32 {
        (self.was.armour - self.now.armour).max(0.0)
    }
}

struct Watch {
    /// The last readings, and their time (ms).
    was: Option<(Reading, u64)>,
    /// Whether the player was being stunned in the last frame, and whether that counts as a stun gun.
    stunned: [bool; 2],
    /// Time of the last electric damage that was used as the beginning of a stun (ms).
    shocked: Option<u64>,
    /// Time at which the player was last falling or in the air (ms), and which native of [`FALLS`] is queried next.
    falls: Option<u64>,
    turn: usize,
}

impl Watch {
    const NEW: Self = Self { was: None, stunned: [false; 2], shocked: None, falls: None, turn: 0 };

    /// Compares the readings at the time `at` (ms) with the last ones of the same ped. None: no loss, or the player was
    /// dead already.
    fn step(&mut self, at: u64, now: Reading) -> Option<Loss> {
        let (was, then) = self.was.replace((now, at))?;
        let loss = Loss { was, now };
        let sound = now.armour.is_finite() && was.armour.is_finite();
        (was.who == now.who && was.health > 0 && at.saturating_sub(then) < PAUSE && sound && loss.health() + loss.armour() >= 0.5).then_some(loss)
    }

    /// Whether the player is being stunned at this moment; `flashbang`: one has just gone off near the player. Returns
    /// the beginning (true) or the end (false) of a stun by a stun gun.
    fn stuns(&mut self, stunned: bool, flashbang: impl FnOnce() -> bool) -> Option<bool> {
        let [was, counts] = self.stunned;
        self.stunned = [stunned, if stunned && !was { !flashbang() } else { counts && stunned }];
        (self.stunned[1] != counts).then_some(self.stunned[1])
    }
}

impl Watch {
    /// Whether the player was falling shortly before `at` (ms). One of the natives is queried per frame; `yes`: its
    /// result, which counts from the next frame on.
    fn fell(&mut self, at: u64, yes: impl FnOnce(u64) -> bool) -> bool {
        let fell = self.falls.is_some_and(|then| at.saturating_sub(then) < FELL);
        self.turn = (self.turn + 1) % FALLS.len();
        if yes(FALLS[self.turn]) {
            self.falls = Some(at);
        }
        fell
    }

    /// Electric damage at the time `at` (ms). Returns whether it begins a stun: only if the title does not report the
    /// player as stunned, and once per [`SHOCK`].
    fn shocks(&mut self, at: u64) -> bool {
        let new = !self.stunned[0] && self.shocked.is_none_or(|then| at.saturating_sub(then) >= SHOCK);
        if new {
            self.shocked = Some(at);
        }
        new
    }
}

/// Cause of a damage of this type by a weapon of this group (0: not known). `kind`: None if the type is not known;
/// `far`: distance of the attacker (m), None if it is no ped. None: no hit.
fn cause(kind: Option<u64>, group: u32, knife: bool, far: Option<f32>) -> Option<Cause> {
    let melee = if knife { Cause::Blade } else { Cause::Blow };
    match kind {
        Some(BULLET | BULLET_RUBBER) => Some(Cause::Bullet),
        Some(ARROW | MELEE_THROWN) => Some(Cause::Blade),
        Some(MELEE) => Some(melee),
        Some(EXPLOSIVE) => Some(Cause::Blast),
        Some(_) => None,
        // By the weapon alone. Thrown weapons include fire and gas, which cause damage continuously. If the weapon is not
        // known either, or is none of these, such as a fist, a ped at a distance has fired, and a near one has struck.
        None => match group {
            group::UNARMED => Some(Cause::Blow),
            group::PISTOL | group::REVOLVER | group::SMG | group::RIFLE | group::REPEATER | group::MG | group::SHOTGUN | group::SNIPER | group::HEAVY => Some(Cause::Bullet),
            group::MELEE => Some(melee),
            group::LAUNCHER => Some(Cause::Blast),
            group::THROWN => None,
            _ => far.map(|far| if far > REACHES { Cause::Bullet } else { melee }),
        },
    }
}

/// The weight of the weapon behind a hit, by its group.
fn weight(cause: Cause, group: u32) -> Weight {
    match (cause, group) {
        (Cause::Bullet, group::SMG) => Weight::Light,
        (Cause::Bullet, group::RIFLE | group::REPEATER | group::MG | group::HEAVY) => Weight::Heavy,
        (Cause::Bullet, group::REVOLVER | group::SHOTGUN | group::SNIPER) => Weight::Heaviest,
        // Fists and feet have a group of their own.
        (Cause::Blow, group::MELEE) => Weight::Heavy,
        _ => Weight::Medium,
    }
}

/// GET_PED_LAST_DAMAGE_BONE (ped, result) -> bool: the hash of the name of the bone that was hit last.
const LAST_BONE: u64 = 0x4261_5B63_28A6_9F09;
const HEAD: [u32; 5] = [name("SKEL_Head"), name("SKEL_Neck_1"), name("SKEL_Neck_2"), name("SKEL_Neck0"), name("SKEL_Neck1")];
const ARMS: [u32; 6] =
    [name("SKEL_L_UpperArm"), name("SKEL_R_UpperArm"), name("SKEL_L_Forearm"), name("SKEL_R_Forearm"), name("SKEL_L_Hand"), name("SKEL_R_Hand")];
const LEGS: [u32; 8] = [
    name("SKEL_L_Thigh"), name("SKEL_R_Thigh"), name("SKEL_L_Calf"), name("SKEL_R_Calf"), name("SKEL_L_Foot"), name("SKEL_R_Foot"), name("SKEL_L_Toe0"), name("SKEL_R_Toe0"),
];

/// The part of the body to which a bone belongs. Every other one, such as the spine, counts as the torso.
fn part_of(bone: u32) -> Part {
    if HEAD.contains(&bone) {
        Part::Head
    } else if ARMS.contains(&bone) {
        Part::Arm
    } else if LEGS.contains(&bone) {
        Part::Leg
    } else {
        Part::Torso
    }
}

/// The bone of the player that was hit last. None: the title does not name one.
fn last_bone(api: &Api, player: Ped) -> Option<u32> {
    let mut put = Put([0; 4]);
    let to = &raw mut put.0;
    // SAFETY: a buffer of this function, just above; written by the game.
    yes(api, LAST_BONE, &[player[0], player[1], to as u64]).then(|| unsafe { to.read_volatile() }[0] as u32).filter(|bone| *bone != 0)
}

/// Direction from the player to the attacker relative to the camera, whose heading is `turned` (degrees from north,
/// counterclockwise): to the right, and forward, each from -1 to 1. Both are 0 without a distance.
fn direction(player: Place, other: Place, turned: f32) -> [f32; 2] {
    let way = [other[0] - player[0], other[1] - player[1]];
    let far = way[0].hypot(way[1]);
    let (sin, cos) = turned.to_radians().sin_cos();
    if far.is_finite() && far > 0.05 && turned.is_finite() { [(way[0] * cos + way[1] * sin) / far, (way[1] * cos - way[0] * sin) / far] } else { [0.0; 2] }
}

/// The cause of a damage of this share of the maximum health by an attacker at this distance (m; None: not known). The
/// title reports a cigarette that a ped flicks at the player as a light blow. It is one if the attacker is out of reach,
/// or if `flicked`: one has just left the hand of the attacker.
fn light(cause: Cause, part: f32, far: Option<f32>, flicked: impl FnOnce() -> bool) -> Cause {
    if cause == Cause::Blow && part < FLICKS && (far.is_some_and(|far| far > REACHES) || flicked()) { Cause::Cigarette } else { cause }
}

/// Where the title writes a result, with room to spare.
#[repr(align(16))]
struct Put([u64; 4]);

/// The attacker that the natives name, the one with the most damage in total.
struct Attacker {
    who: Ped,
    weapon: u32,
    group: u32,
    knife: bool,
    /// Whether its last damage is recent; and the type of that damage, if it is one of [`TYPES`].
    recent: bool,
    kind: Option<u64>,
}

/// Group of a weapon, and whether it is a knife.
fn sort_of(api: &Api, weapon: u32) -> (u32, bool) {
    let of = [u64::from(weapon)];
    (if weapon != 0 && api.has(GROUP) { api.ask(GROUP, &of)[0] as u32 } else { 0 }, weapon != 0 && yes(api, KNIFE, &of))
}

/// Type of a damage as far as its weapon shows it. A weapon without a group is none that somebody holds: a vehicle, an
/// electric fence, a fall.
fn kind_of(weapon: u32, group: u32) -> Option<u64> {
    match (weapon, group) {
        (_, group::STUN_GUN) => Some(ELECTRIC),
        (1.., 0) => Some(OTHER),
        _ => None,
    }
}

fn attacker(api: &Api, player: Ped) -> Option<Attacker> {
    let who = if api.has(DAMAGER) { api.ask(DAMAGER, &player) } else { [0; 2] };
    if who == [0; 2] {
        return None;
    }
    let kind = TYPES.into_iter().find(|&kind| yes(api, DAMAGED_BY_TYPE, &[player[0], player[1], who[0], who[1], kind, RECENT, 0, 0]));
    let recent = kind.is_some() || yes(api, DAMAGED, &[player[0], player[1], who[0], who[1], RECENT, 0]);
    let mut put = Put([0; 4]);
    let to = &raw mut put.0;
    if api.has(AMOUNT) {
        api.ask(AMOUNT, &[player[0], player[1], who[0], who[1], to as u64]);
    }
    // SAFETY: a buffer of this function, just above; written by the game.
    let weapon = unsafe { to.read_volatile() }[0] as u32;
    let (group, knife) = sort_of(api, weapon);
    Some(Attacker { who, weapon, group, knife, recent, kind })
}

fn place(api: &Api, of: Ped) -> Place {
    // A vector has x and y in the first cell and z in the second.
    let [xy, z] = if api.has(COORDS) { api.ask(COORDS, &[of[0], of[1], 1]) } else { [u64::MAX; 2] };
    [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits)
}

fn yes(api: &Api, id: u64, cells: &[u64]) -> bool {
    api.has(id) && api.ask(id, cells)[0] & 0xFF != 0
}

/// Cause of a loss for which the title names no attacker, and the opponent if the player is in melee combat. None: no
/// hit. Armour is lost only by hits. Health is also lost otherwise, so that a ped nearby has to attack the player.
fn unnamed(api: &Api, loss: &Loss) -> Option<(Cause, Ped)> {
    let player = loss.now.who;
    if yes(api, BURNS, &player) {
        return None;
    }
    if yes(api, IN_MELEE, &player) {
        return Some((Cause::Blow, if api.has(OPPONENT) { api.ask(OPPONENT, &player) } else { [0; 2] }));
    }
    let attackers = || {
        let [x, y, z] = place(api, player).map(|x| u64::from(x.to_bits()));
        api.has(ATTACKERS) && api.ask(ATTACKERS, &[player[0], player[1], x | y << 32, z, NEAR.to_bits().into(), 0])[0] as i32 > 0
    };
    (loss.armour() >= 0.5 || attackers()).then_some((Cause::Bullet, [0; 2]))
}

/// Direction of another entity relative to the camera ([`direction`]), and its distance (m). None: there is no such
/// entity, or it is the player.
fn toward(api: &Api, player: Ped, other: Ped) -> Option<([f32; 2], f32)> {
    if other == [0; 2] || other == player || !yes(api, EXISTS, &other) {
        return None;
    }
    let (at, from) = (place(api, player), place(api, other));
    Some((direction(at, from, crate::camera::heading(api)), (from[0] - at[0]).hypot(from[1] - at[1])))
}

/// Time after a bullet of a known attacker within which a further loss of health counts as one, too (ms).
const BURST: u64 = 4000;
/// When the last bullet of a known attacker was reported (ms; 0: never), and the group of the gun.
static SHOT: AtomicU64 = AtomicU64::new(0);
static FROM: AtomicU32 = AtomicU32::new(0);

/// The hit behind a loss (None: damage that is no hit), the type of the damage, and a description for the log. `told`: the
/// recent records of the title's damage history, the newest one first; `fell`: the player was falling shortly before.
fn hit(api: &Api, loss: &Loss, told: &[Record], driving: bool, fell: bool) -> (Option<Hit>, Option<u64>, String) {
    let player = loss.now.who;
    let most = if api.has(MOST_HEALTH) { api.ask(MOST_HEALTH, &[player[0], player[1], 0])[0] as i32 } else { 0 };
    let part = (loss.health() + loss.armour()) / if most > 0 { most as f32 } else { 150.0 };
    let named = attacker(api, player).filter(|by| by.recent);
    // The newest record of another ped, or else the newest one.
    let is_other = |r: &&Record| r.by.is_some_and(|by| by.ped && !by.mine);
    let record = told.iter().find(is_other).or(told.first());
    let toward_place = |other: Place| {
        let at = place(api, player);
        (direction(at, other, crate::camera::heading(api)), (other[0] - at[0]).hypot(other[1] - at[1]))
    };
    // The natives describe the same damage if the weapon is the same.
    let same = named.as_ref().filter(|by| record.is_none_or(|r| r.weapon == by.weapon || r.weapon == 0 || by.weapon == 0));
    let (weapon, group, knife, kind) = match (same, record) {
        (Some(by), _) => (by.weapon, by.group, by.knife, by.kind),
        (None, Some(r)) => {
            let (group, knife) = sort_of(api, r.weapon);
            (r.weapon, group, knife, kind_of(r.weapon, group))
        }
        (None, None) => (0, 0, false, None),
    };
    let from = record.and_then(|r| r.by).filter(|by| !by.mine);
    let is_ped = |by: &&Attacker| yes(api, IS_PED, &by.who);
    // Direction and distance, and whether they are those of a ped.
    let (mut way, ped) = match (from, same) {
        (Some(by), _) => (Some(toward_place(by.place)), by.ped),
        (None, Some(by)) => (toward(api, player, by.who), is_ped(&by)),
        (None, None) => (None, false),
    };
    let known = same.is_some() || record.is_some();
    let cause = if known {
        cause(kind, group, knife, way.filter(|_| ped).map(|w| w.1))
    } else if driving || fell || part < DAMAGE[0] {
        None
    } else {
        unnamed(api, loss).map(|(cause, opponent)| {
            way = toward(api, player, opponent);
            cause
        })
    };
    // During a burst, the title may no longer name an attacker after a few hits.
    let now = ticks();
    let shot = SHOT.load(Relaxed);
    let bursts = shot != 0 && now.saturating_sub(shot) < BURST;
    let cause = cause.or_else(|| (!known && bursts && !driving && !fell && part >= DAMAGE[0] && !yes(api, BURNS, &player)).then_some(Cause::Bullet));
    if cause == Some(Cause::Bullet) && known {
        SHOT.store(now, Relaxed);
        FROM.store(group, Relaxed);
    }
    let cause = cause.filter(|c| !driving || *c == Cause::Bullet);
    let flicked = || {
        let by = same.filter(|_| way.is_some()).map(|by| by.who);
        let struck = by.is_some_and(|who| yes(api, DAMAGED, &[who[0], who[1], player[0], player[1], KNOCKED, 0]));
        !struck && crate::falls::flicked(by.map(|who| place(api, who)))
    };
    let cause = cause.map(|cause| light(cause, part, way.filter(|_| known).map(|w| w.1), flicked));
    let [side, ahead] = way.map_or([0.0; 2], |w| w.0);
    let hard = ((part - DAMAGE[0]) / (DAMAGE[1] - DAMAGE[0])).clamp(0.0, 1.0).powf(0.7);
    let weight = weight(cause.unwrap_or(Cause::Bullet), if known || !bursts { group } else { FROM.load(Relaxed) });
    let bone = last_bone(api, player);
    let place = part_of(bone.unwrap_or(0));
    let by = match (same, record) {
        (_, Some(r)) => format!("the record of {:.0} damage {} ms ago, one of {}{}", r.amount, r.ago, told.len(), if same.is_some() { ", as the natives" } else { "" }),
        (Some(_), None) => "the natives".into(),
        (None, None) => "no named attacker".into(),
    };
    let line = format!(
        "{cause:?} ({weight:?}) on the bone {bone:#010x?} ({place:?}) by {weapon:#010x} of group {group:#010x}{} (type {kind:?}, recent {known}); health {} -> {} of {most}, armour {:.0} -> {:.0}; {:.1?} m away, {side:+.2} to the right, {ahead:+.2} ahead, fell {fell}, hardness {hard:.2}; from {by}",
        if knife { ", a knife" } else { "" }, loss.was.health, loss.now.health, loss.was.armour, loss.now.armour, way.map(|w| w.1)
    );
    (cause.map(|cause| Hit { cause, weight, part: place, armour: loss.armour() > loss.health(), hard, side, ahead }), kind, line)
}

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

/// Diagnostic builds: the title's haptic sounds around a hit, logged together with it.
struct Around {
    heard: Reader,
    recent: VecDeque<Begun>,
    /// The hit that waits for its sounds: its description, and its time (ms).
    hit: Option<(String, u64)>,
}
/// Times before and after a hit within which sounds are logged (s and ms), and the maximum number of lines.
const SINCE: f32 = 0.5;
const WAITS: u64 = 350;
const LINES: u32 = 400;

fn around(at: u64, new: Option<String>) {
    static AROUND: Mutex<Option<Around>> = Mutex::new(None);
    static WRITTEN: AtomicU32 = AtomicU32::new(0);
    if !ON {
        return;
    }
    let mut around = AROUND.lock().unwrap_or_else(|e| e.into_inner());
    let around = around.get_or_insert_with(|| Around { heard: Reader::new(), recent: VecDeque::new(), hit: None });
    around.recent.extend(around.heard.by_ref());
    around.recent.retain(|b| b.ago() < SINCE);
    // A new hit ends the wait of the previous one.
    if let Some((line, then)) = around.hit.take_if(|h| new.is_some() || at.saturating_sub(h.1) >= WAITS)
        && WRITTEN.fetch_add(1, Relaxed) < LINES
    {
        let since = at.saturating_sub(then) as f32;
        let sounds: Vec<String> = around.recent.iter().map(|b| format!("{:?} ({:?}) {:.3?} at {:+.0} ms", b.what, b.kind, b.loud(), since - 1000.0 * b.ago())).collect();
        tracing::info!("TEST hits taken: {line}; the title's own: {}", if sounds.is_empty() { "none".into() } else { sounds.join(", ") });
    }
    if let Some(new) = new {
        around.hit = Some((new, at));
    }
}

/// The last stun by a stun gun, for the light bar: its number, when it began, and when it ended (ms; None: it has not).
#[derive(Clone, Copy)]
struct Shock {
    n: u8,
    from: u64,
    to: Option<u64>,
}

static SHOCK_NOW: Mutex<Option<Shock>> = Mutex::new(None);

impl Shock {
    /// Longest time for which the light bar shows a stun (ms), as long as the cramps in the grips; and its fade-out.
    const LONGEST: u64 = 2000;
    const FADES: u64 = 300;

    fn next(last: Option<Shock>, at: u64, on: bool) -> Option<Shock> {
        match last {
            _ if on => Some(Shock { n: last.map_or(0, |s| s.n.wrapping_add(1)), from: at, to: None }),
            Some(s) if s.to.is_none() => Some(Shock { to: Some(at), ..s }),
            _ => last,
        }
    }

    /// The number of the stun, the time since it began (ms), and the progress of the fade-out in tenths. None: it is over.
    fn shown(self, at: u64) -> Option<(u8, u64, u8)> {
        let to = self.to.unwrap_or(u64::MAX).min(self.from + Self::LONGEST);
        let over = at.saturating_sub(to);
        (over < Self::FADES).then(|| (self.n, at.saturating_sub(self.from), (10 * over / Self::FADES) as u8))
    }
}

/// The stun that the light bar shows now, see [`Shock::shown`]. The pause menu ends it.
pub(crate) fn shock() -> Option<(u8, u64, u8)> {
    SHOCK_NOW.lock().unwrap_or_else(|e| e.into_inner()).filter(|_| !crate::paused())?.shown(ticks())
}

/// Called by the script every frame while the effect is enabled, in the grips or on the light bar. `player`: the player's ped.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    if !api.has(HEALTH) {
        return;
    }
    let (at, scene, driving) = (ticks(), crate::haptics::scenes::plays(), crate::title::driving());
    let armour = if api.has(ARMOUR) { f32::from_bits(api.ask(ARMOUR, &player)[0] as u32) } else { 0.0 };
    let now = Reading { who: player, health: api.ask(HEALTH, &player)[0] as i32, armour };
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let loss = watch.step(at, now).filter(|_| !scene);
    let stunned = !scene && now.health > 0 && yes(api, STUNNED, &[player[0], player[1], 0]);
    let mut stun = watch.stuns(stunned, || crate::dazed::weak(at) > 0.0);
    let fell = watch.fell(at, |id| yes(api, id, &player));
    let mut line = None;
    if let Some(loss) = loss {
        let told = crate::damage::lately(crate::title::base(), RECENT as u32);
        let (hit, kind, about) = hit(api, &loss, &told, driving, fell);
        if hit.is_some_and(|hit| hit.cause != Cause::Cigarette) {
            crate::barrel::struck();
        }
        if let Some(hit) = hit.filter(|_| crate::haptics::hurt::wanted()) {
            hits(hit);
        }
        if kind == Some(ELECTRIC) && now.health > 0 && watch.shocks(at) {
            stun = Some(true);
        }
        line = Some(about);
    }
    if let Some(on) = stun {
        if crate::haptics::hurt::wanted() {
            stuns(on);
        }
        let mut shock = SHOCK_NOW.lock().unwrap_or_else(|e| e.into_inner());
        *shock = Shock::next(*shock, at, on);
        drop(shock);
        if ON {
            tracing::info!("TEST hits taken: stun gun {}, reported as stunned: {stunned}", if on { "begins" } else { "ends" });
        }
    }
    around(at, line);
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: Ped = [7, 1];
    const OTHER: Ped = [9, 1];

    fn has(health: i32, armour: f32) -> Reading {
        Reading { who: PLAYER, health, armour }
    }

    #[test]
    fn a_loss_of_health_or_armour_is_reported_once() {
        let mut watch = Watch::NEW;
        let mut go = |at: u64, now: Reading| watch.step(at, now).map(|l| (l.health(), l.armour()));
        assert_eq!([go(0, has(150, 0.0)), go(40, has(150, 0.0)), go(80, has(132, 0.0)), go(120, has(132, 0.0))], [None, None, Some((18.0, 0.0)), None]);
        // Armour is put on and is hit; then both are lost at once; health regenerates.
        assert_eq!([go(160, has(132, 150.0)), go(200, has(132, 128.0)), go(240, has(120, 100.0)), go(280, has(124, 100.0))], [None, Some((0.0, 22.0)), Some((12.0, 28.0)), None]);
        // The last hit counts, and nothing after the death or for another ped.
        assert_eq!([go(320, has(0, 100.0)), go(360, has(0, 40.0)), go(400, has(150, 0.0)), go(440, Reading { who: OTHER, ..has(75, 0.0) })], [Some((124.0, 0.0)), None, None, None]);
        // After an interruption, and with an invalid reading of the armour.
        assert_eq!([go(480, has(150, 0.0)), go(480 + PAUSE, has(90, 0.0)), go(900, has(90, f32::NAN))], [None, None, None]);
    }

    #[test]
    fn a_stun_after_a_flashbang_is_no_stun_gun() {
        let mut watch = Watch::NEW;
        assert_eq!([(false, false), (true, false), (true, true), (true, false), (false, false)].map(|(stunned, bang)| watch.stuns(stunned, || bang)), [None, Some(true), None, None, Some(false)]);
        assert_eq!([(true, true), (true, false), (false, false), (true, false), (false, false)].map(|(stunned, bang)| watch.stuns(stunned, || bang)), [None, None, None, Some(true), Some(false)]);
        // Electric damage begins a stun only while the title does not report one.
        assert_eq!([1000, 1200, 1000 + SHOCK, 1100 + SHOCK].map(|at| watch.shocks(at)), [true, false, true, false]);
        watch.stuns(true, || false);
        assert!(!watch.shocks(90_000));
    }

    #[test]
    fn a_stun_is_shown_until_it_ends_but_not_for_long() {
        assert!(Shock::next(None, 900, false).is_none());
        let one = Shock::next(None, 1000, true);
        let shown = |of: Option<Shock>, at: u64| of.unwrap().shown(at);
        assert_eq!([1000, 1500, 2999, 3150, 3300].map(|at| shown(one, at)), [Some((0, 0, 0)), Some((0, 500, 0)), Some((0, 1999, 0)), Some((0, 2150, 5)), None], "at most two seconds");
        let ended = Shock::next(one, 1600, false);
        assert_eq!([1600, 1700, 1900].map(|at| shown(ended, at)), [Some((0, 600, 0)), Some((0, 700, 3)), None]);
        // An end that is reported twice, and the next stun.
        assert_eq!(shown(Shock::next(ended, 1800, false), 1900), None);
        assert_eq!(shown(Shock::next(ended, 5000, true), 5100), Some((1, 100, 0)));
    }

    #[test]
    fn the_cause_is_the_type_of_the_damage_or_else_the_weapon() {
        use Cause::*;
        let by_type = |kind| cause(Some(kind), group::MELEE, false, Some(9.0));
        assert_eq!([BULLET, BULLET_RUBBER, ARROW, MELEE_THROWN, MELEE, EXPLOSIVE].map(by_type), [Bullet, Bullet, Blade, Blade, Blow, Blast].map(Some));
        // No hits: stun gun, run over, fire, fall, collision, drowning, poison. And every type is queried once.
        assert_eq!([ELECTRIC, RUN_OVER, 8, 10, 9, 11, 18].map(by_type), [None; 7]);
        assert!((2..=18).all(|kind| TYPES.iter().filter(|of| **of == kind).count() == 1));
        assert_eq!(cause(Some(MELEE), group::MELEE, true, None), Some(Blade));
        let by_weapon = |group| cause(None, group, false, Some(9.0));
        assert_eq!([group::PISTOL, group::SNIPER, group::MELEE, group::LAUNCHER, group::THROWN, 0].map(by_weapon), [Some(Bullet), Some(Bullet), Some(Blow), Some(Blast), None, Some(Bullet)]);
        assert_eq!([Some(20.0), Some(1.2), None].map(|far| cause(None, 0, false, far)), [Some(Bullet), Some(Blow), None]);
    }

    #[test]
    fn the_weapon_and_the_part_of_the_body_are_known() {
        use Cause::*;
        let of = |cause, groups: &[u32]| groups.iter().map(|g| weight(cause, *g)).collect::<Vec<_>>();
        assert_eq!(of(Bullet, &[group::SMG, group::PISTOL, 0, group::RIFLE, group::MG]), [Weight::Light, Weight::Medium, Weight::Medium, Weight::Heavy, Weight::Heavy]);
        assert_eq!(of(Bullet, &[group::REVOLVER, group::SHOTGUN, group::SNIPER]), [Weight::Heaviest; 3]);
        // A fist, a blunt weapon.
        assert_eq!(of(Blow, &[0xA00F_C1E4, group::MELEE]), [Weight::Medium, Weight::Heavy]);
        // Values that the title has returned for peds.
        assert_eq!([0x34C5_3E77, 0xF242_374F, 0x8133_DE19, 0xA49B_BD43, 0x3314_F242, 0].map(part_of), [Part::Head, Part::Torso, Part::Torso, Part::Arm, Part::Leg, Part::Torso]);
    }

    /// Heading 0 is north (y), counterclockwise.
    #[test]
    fn the_direction_is_relative_to_the_camera() {
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        let player = [100.0, 50.0, 3.0];
        let (north, east) = ([100.0, 60.0, 9.0], [112.0, 50.0, 3.0]);
        for (turned, other, is) in [(0.0, north, [0.0, 1.0]), (0.0, east, [1.0, 0.0]), (90.0, north, [1.0, 0.0]), (90.0, east, [0.0, -1.0]), (-90.0, north, [-1.0, 0.0]), (180.0, north, [0.0, -1.0]), (-90.0, east, [0.0, 1.0])] {
            assert!(near(direction(player, other, turned), is), "{turned} {other:?}: {:?}", direction(player, other, turned));
        }
        assert!([direction(player, player, 0.0), direction(player, [f32::NAN; 3], 0.0), direction(player, north, f32::NAN)].iter().all(|d| *d == [0.0; 2]));
    }

    /// The natives and their arguments: a shot from the right by an SMG into the player's armour.
    #[test]
    fn the_attacker_is_read_from_the_damage_history() {
        const SMG: u32 = 0x5EA6_E528;
        // `kind`: type of the recent damage, 0: an unknown one; None: the last damage is old.
        let game = |kind: Option<u64>, damager: Ped, weapon: u32| {
            crate::vh::fake::game(Box::new(move |id, cells| match (id, cells) {
                (MOST_HEALTH, [7, 1, 0]) => Some([150, 0]),
                (DAMAGER, [7, 1]) => Some(damager),
                (DAMAGED_BY_TYPE, [7, 1, 9, 1, of, RECENT, 0, 0]) => Some([u64::from(Some(*of) == kind), 0]),
                (DAMAGED, [7, 1, 9, 1, RECENT, 0]) => Some([u64::from(kind.is_some()), 0]),
                (EXISTS | IS_PED, [9, 1]) => Some([1, 0]),
                (AMOUNT, [7, 1, 9, 1, to]) => {
                    // SAFETY: the location that the function under test has passed.
                    unsafe { (*to as *mut u32).write(weapon) };
                    Some([0, 0])
                }
                (GROUP, [of]) => Some([if *of == u64::from(SMG) { group::SMG.into() } else { group::MELEE.into() }, 0]),
                (KNIFE, [of]) => Some([u64::from(*of == 77), 0]),
                (BURNS | IN_MELEE, [7, 1]) => Some([0, 0]),
                (ATTACKERS, _) => Some([0, 0]),
                (LAST_BONE, [7, 1, to]) => {
                    // SAFETY: as above.
                    unsafe { (*to as *mut u32).write(name("SKEL_L_Forearm")) };
                    Some([1, 0])
                }
                (COORDS, [who, 1, 1]) => Some([u64::from((if *who == 9 { 20.0f32 } else { 10.0 }).to_bits()) | u64::from(5.0f32.to_bits()) << 32, u64::from(1.0f32.to_bits())]),
                (crate::camera::TURNED, [2]) => Some([0, 0]),
                _ => panic!("{id:x} {cells:?}"),
            }))
        };
        let loss = Loss { was: has(150, 100.0), now: has(147, 82.0) };
        let (is, _, line) = hit(&game(Some(BULLET), OTHER, SMG), &loss, &[], false, false);
        assert_eq!(is.map(|h| (h.weight, h.part)), Some((Weight::Light, Part::Arm)), "{line}");
        assert!(is.is_some_and(|h| h.cause == Cause::Bullet && h.armour && (h.side, h.ahead) == (1.0, 0.0) && (0.4..0.8).contains(&h.hard)), "{is:?} {line}");
        assert!(hit(&game(Some(BULLET), OTHER, SMG), &loss, &[], true, false).0.is_some(), "also in a vehicle");
        let knife = Loss { was: has(150, 0.0), now: has(110, 0.0) };
        let (is, _, line) = hit(&game(Some(MELEE), OTHER, 77), &knife, &[], false, false);
        assert!(is.is_some_and(|h| h.cause == Cause::Blade && !h.armour && h.hard == 1.0), "{is:?} {line}");
        assert!(hit(&game(Some(MELEE), OTHER, 77), &knife, &[], true, false).0.is_none(), "a blow at the vehicle");
        // An unknown type: by the weapon. A fall some time after the shot.
        assert_eq!(hit(&game(Some(0), OTHER, SMG), &loss, &[], false, false).0.map(|h| h.cause), Some(Cause::Bullet));
        // Shortly after a bullet, a loss without recent damage is another one, unless the player fell; later it is none.
        assert_eq!([false, true].map(|fell| hit(&game(None, OTHER, SMG), &loss, &[], false, fell).0.map(|h| (h.cause, h.weight))), [Some((Cause::Bullet, Weight::Light)), None]);
        // Not so in a vehicle, whose collisions cost health as well, and if the title names another type: run over, fire.
        assert_eq!(hit(&game(None, OTHER, SMG), &loss, &[], true, false).0, None);
        assert_eq!([RUN_OVER, 8, 10].map(|kind| hit(&game(Some(kind), OTHER, 5), &loss, &[], false, false).0), [None; 3]);
        SHOT.store(0, Relaxed);
        // Long after it, health alone is no sign of a hit, but armour is.
        assert_eq!([&knife, &loss].map(|loss| hit(&game(None, OTHER, SMG), loss, &[], false, false).0.map(|h| h.cause)), [None, Some(Cause::Bullet)]);
        assert_eq!(hit(&game(Some(ELECTRIC), OTHER, 5), &loss, &[], false, false).1, Some(ELECTRIC));
    }

    /// The natives keep naming the ped with the most damage in total: the newest record decides then.
    #[test]
    fn the_newest_record_names_the_attacker() {
        use crate::damage::By;
        const SMG: u32 = 0x5EA6_E528;
        const PISTOL: u32 = 0x5875_B5DC;
        const KNIVES: u32 = 77;
        const CAR: u32 = 0x2335_D2E1;
        const TASER: u32 = 0xF591_E1D5;
        // The natives name the ped 9 with an SMG, whose damage is old.
        let api = crate::vh::fake::game(Box::new(|id, cells| match (id, cells) {
            (MOST_HEALTH, [7, 1, 0]) => Some([150, 0]),
            (DAMAGER, [7, 1]) => Some(OTHER),
            (DAMAGED_BY_TYPE | DAMAGED, _) => Some([0, 0]),
            (AMOUNT, [7, 1, 9, 1, to]) => {
                // SAFETY: the location that the function under test has passed.
                unsafe { (*to as *mut u32).write(SMG) };
                Some([0, 0])
            }
            (GROUP, [of]) => Some([match *of as u32 { SMG => group::SMG, PISTOL => group::PISTOL, KNIVES => group::MELEE, TASER => group::STUN_GUN, 1 => group::UNARMED, _ => 0 }.into(), 0]),
            (KNIFE, [of]) => Some([u64::from(*of as u32 == KNIVES), 0]),
            (LAST_BONE, _) => Some([0, 0]),
            // The player is at (10, 5) and looks north.
            (COORDS, [7, 1, 1]) => Some([u64::from(10.0f32.to_bits()) | u64::from(5.0f32.to_bits()) << 32, u64::from(1.0f32.to_bits())]),
            (crate::camera::TURNED, [2]) => Some([0, 0]),
            _ => panic!("{id:x} {cells:?}"),
        }));
        let loss = Loss { was: has(150, 0.0), now: has(130, 0.0) };
        let record = |weapon: u32, by: Option<By>| Record { by, weapon, ago: 30, amount: 20.0 };
        let ped = |x: f32, y: f32| Some(By { place: [x, y, 1.0], ped: true, mine: false });
        let of = |told: &[Record], driving: bool| { let (is, kind, _) = hit(&api, &loss, told, driving, false); (is.map(|h| (h.cause, h.weight, h.side, h.ahead)), kind) };
        SHOT.store(0, Relaxed);
        assert_eq!(of(&[record(PISTOL, ped(30.0, 5.0))], false).0, Some((Cause::Bullet, Weight::Medium, 1.0, 0.0)));
        assert_eq!(of(&[record(SMG, ped(10.0, -15.0))], false).0, Some((Cause::Bullet, Weight::Light, 0.0, -1.0)));
        assert_eq!(of(&[record(SMG, ped(10.0, 9.0))], true).0.map(|h| h.0), Some(Cause::Bullet));
        assert_eq!([(1, 1.0), (KNIVES, 1.5)].map(|(weapon, far)| of(&[record(weapon, ped(10.0 - far, 5.0))], false).0.map(|h| (h.0, h.2))), [Some((Cause::Blow, -1.0)), Some((Cause::Blade, -1.0))]);
        // No hits: a vehicle, a fall after a fight, and damage by the player. A stun gun is one of its own.
        let vehicle = Some(By { place: [12.0, 5.0, 1.0], ped: false, mine: false });
        let mine = Some(By { place: [10.0, 5.0, 1.0], ped: true, mine: true });
        assert_eq!([(CAR, vehicle), (CAR, ped(12.0, 5.0)), (5, None), (5, mine)].map(|(weapon, by)| of(&[record(weapon, by)], false).0), [None; 4]);
        assert_eq!(of(&[record(TASER, ped(14.0, 5.0))], false), (None, Some(ELECTRIC)));
        // The attacker no longer exists: its weapon is sufficient. A record of the player does not hide the one of a ped.
        assert_eq!(of(&[record(PISTOL, None)], false).0, Some((Cause::Bullet, Weight::Medium, 0.0, 0.0)));
        assert_eq!(of(&[record(5, mine), record(PISTOL, ped(-10.0, 5.0))], false).0.map(|h| h.2), Some(-1.0));
        SHOT.store(0, Relaxed);
    }

    /// The damage history is empty: the circumstances of the loss decide.
    #[test]
    fn a_loss_without_an_attacker_is_explained_by_the_circumstances() {
        // `melee`, `burns`: state of the player; `attackers`: number of peds nearby that attack the player.
        let game = |melee: bool, burns: bool, attackers: u64| {
            crate::vh::fake::game(Box::new(move |id, cells| match (id, cells) {
                (MOST_HEALTH, [7, 1, 0]) => Some([150, 0]),
                (DAMAGER, [7, 1]) => Some([0; 2]),
                (BURNS, [7, 1]) => Some([burns.into(), 0]),
                (IN_MELEE, [7, 1]) => Some([melee.into(), 0]),
                (OPPONENT, [7, 1]) => Some(OTHER),
                (LAST_BONE, [7, 1, _]) => Some([0, 0]),
                (ATTACKERS, [7, 1, xy, z, near, 0]) => {
                    assert_eq!([*xy as u32, (*xy >> 32) as u32, *z as u32, *near as u32].map(f32::from_bits), [10.0, 5.0, 1.0, NEAR]);
                    Some([attackers, 0])
                }
                (EXISTS, [9, 1]) => Some([1, 0]),
                (COORDS, [who, 1, 1]) => Some([u64::from((if *who == 9 { 9.0f32 } else { 10.0 }).to_bits()) | u64::from(5.0f32.to_bits()) << 32, u64::from(1.0f32.to_bits())]),
                (crate::camera::TURNED, [2]) => Some([0, 0]),
                _ => panic!("{id:x} {cells:?}"),
            }))
        };
        let (flesh, vest) = (Loss { was: has(150, 0.0), now: has(130, 0.0) }, Loss { was: has(150, 100.0), now: has(150, 80.0) });
        let is = |api: &Api, loss: &Loss, driving: bool, fell: bool| hit(api, loss, &[], driving, fell).0.map(|h| (h.cause, h.side));
        let (shot, struck) = (Some((Cause::Bullet, 0.0)), Some((Cause::Blow, -1.0)));
        assert_eq!([is(&game(false, false, 2), &flesh, false, false), is(&game(false, false, 0), &flesh, false, false)], [shot, None]);
        assert_eq!([is(&game(false, false, 0), &vest, false, false), is(&game(true, false, 1), &flesh, false, false)], [shot, struck]);
        assert_eq!([is(&game(false, true, 2), &flesh, false, false), is(&game(false, false, 2), &flesh, true, false), is(&game(false, false, 2), &vest, false, true)], [None; 3]);
        assert_eq!(is(&game(false, false, 2), &Loss { was: has(150, 0.0), now: has(147, 0.0) }, false, false), None, "gas or a drain of health");
    }

    #[test]
    fn a_fall_counts_for_some_time() {
        let mut watch = Watch::NEW;
        // One native per frame, in turn: each result counts from the next frame on.
        let mut go = |at: u64, falls: u64| watch.fell(at, |id| id == falls);
        assert_eq!([go(0, FALLS[0]), go(33, FALLS[0]), go(66, 0), go(33 + FELL - 1, 0), go(33 + FELL, 0)], [false, false, true, true, false]);
        assert_eq!([go(2000, FALLS[1]), go(2033, FALLS[1]), go(2066, 0)], [false, false, true]);
    }

    /// A cigarette causes the damage of a light blow. Whether one was flicked is queried for such a blow only.
    #[test]
    fn a_light_blow_can_be_a_cigarette() {
        use Cause::*;
        for far in [None, Some(1.1)] {
            assert_eq!([true, false].map(|flicked| light(Blow, 5.0 / 150.0, far, || flicked)), [Cigarette, Blow]);
        }
        // No arm reaches that far.
        assert_eq!(light(Blow, 5.0 / 150.0, Some(4.0), || false), Cigarette);
        for (cause, part) in [(Blow, 10.0 / 150.0), (Blade, 0.02), (Bullet, 0.02), (Blast, 0.02)] {
            assert_eq!(light(cause, part, Some(4.0), || panic!("{cause:?}")), cause);
        }
    }
}
