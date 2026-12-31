//! Detects what the player's strikes hit: those of bare fists and feet for haptics/fists.rs, where a body, a wall and a
//! car door have different effects, and those with a weapon for haptics/melee.rs. The title determines this itself for
//! every strike of every ped. The hook is at the call that applies a strike to one of the objects hit: all of this is
//! known there, and the strikes of the player are selected. The script provides the limb, which is the hand or foot
//! closest to the point of impact, and the kind of weapon in the hand ([`kind`]).
//!
//! The hook is installed once, when the effect is first needed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ground::{Whose, self};
use crate::haptics::feet::Ground;
use crate::haptics::fists::{self, Blow, Met};
use crate::haptics::melee::{self, ARMS, Arm};
use crate::loader::peek;
use crate::small::{FLASHLIGHT, IN_HAND};
use crate::trigger::group;
use crate::vh::Api;

/// The only call of the title's function that applies a strike to an object hit, the code before that call, and the
/// function. Its arguments: the attacker; the object hit (0: the map); the hit; its direction; the move; and four more.
/// Build 1.0.2.1.
const CALL: usize = 0x37B_A565;
const BEFORE: [u8; 5] = [0x48, 0x89, 0x44, 0x24, 0x38];
const DOES: usize = 0x37B_7070;
type Does = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
/// The function that the hook forwards to; 0: not installed.
static GOES: AtomicUsize = AtomicUsize::new(0);
/// Offsets: in a hit, the number of the ground at the point of impact (the position is at the start of the hit); in a
/// move, its strength and its flags. With [`BY_LIMB`] the title applies the strike as an unarmed one, whatever weapon
/// is in the hand, as for a kick.
const GROUND: usize = 0x1C;
const HARD: usize = 0x2C;
const FLAGS: usize = 0x50;
const BY_LIMB: u32 = 8;

/// IS_PED_PERFORMING_MELEE_ACTION (ped, kind of action, 0) -> bool: the ped strikes, with or without a target. [`ANY`]
/// (the top bit) stands for every kind of action.
pub(crate) const STRIKES: u64 = 0x0667_F028_2335_E6E2;
pub(crate) const ANY: u64 = 0x8000;
/// GET_PED_BONE_INDEX and GET_PED_BONE_COORDS (as in steps.rs); and the bones of the hands and feet, left and right, by
/// their numbers in RDR2.
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const LIMBS: [u64; 4] = [34606, 22798, 45454, 33646];
/// Index in [`LIMBS`] of the hand that holds the weapon.
const RIGHT_HAND: usize = 1;
/// _GET_WEAPON_TYPE_FROM_OBJECT (entity) -> weapon; _IS_WEAPON_KNIFE (weapon) -> bool; GET_ENTITY_MODEL (entity) ->
/// model; GET_MODEL_DIMENSIONS (model, lowest corner, highest corner).
const WEAPON_OF: u64 = 0xCBF8_B37F_BB89_EB79;
const IS_KNIFE: u64 = 0x936E_E6A6_86D1_C108;
const MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const DIMENSIONS: u64 = 0x2FAB_5818_2347_222A;

/// How the player's strikes are evaluated now: not at all, as those of the bare hands and feet, or as those of a weapon
/// ([`ARMED`] + its index in [`ARMS`]).
const NOTHING: u8 = 0;
const BARE: u8 = 1;
const ARMED: u8 = 2;
static LOOKS: AtomicU8 = AtomicU8::new(NOTHING);
/// Positions of the player's hands and feet in the last frame of a strike (`f32` bits, NaN: unknown), and when (ms).
static PLACES: [[AtomicU32; 3]; 4] = [const { [const { AtomicU32::new(f32::NAN.to_bits()) }; 3] }; 4];
static PLACED: AtomicU64 = AtomicU64::new(0);
/// The highest speed of each of them during the present strike (m/s, `f32` bits), which fades with this time constant (s); and the
/// range of the time between two frames in which it is measured (s).
static FASTEST: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
const FADES: f32 = 0.12;
const APART: std::ops::Range<f32> = 0.004..0.120;
/// Maximum age of these positions (ms), and maximum distance of the nearest one from the point of impact (m).
const HOLDS: u64 = 150;
const FAR: f32 = 0.8;

type Place = [f32; 3];

/// Type of the object hit, from the name of its surface type, the haptic type of that surface for footsteps, and the
/// kind of object. `kind` is None for an unknown surface.
pub(crate) fn met(kind: Option<(&str, Ground)>, whose: Whose) -> Met {
    let Some((name, feels)) = kind else {
        return match whose {
            Whose::Person => Met::Body,
            Whose::Vehicle => Met::Metal,
            Whose::Thing => Met::Wood,
            Whose::Map => Met::Wall,
        };
    };
    match name {
        "ped_head" | "bone" => Met::Head,
        "pelt_fur" | "meat_dried" | "meat_fresh" => Met::Body,
        _ if whose == Whose::Person || name.starts_with("ped_") => Met::Body,
        "plastic_vinyl_cover" | "leather" if whose == Whose::Thing => Met::Bag,
        _ if name.contains("bulletproof") => Met::Wall,
        _ if name.contains("glass") && !name.contains("fibreglass") => Met::Glass,
        _ => match feels {
            Ground::Stone | Ground::Ice => Met::Wall,
            Ground::Metal => Met::Metal,
            Ground::Wood => Met::Wood,
            _ => Met::Soft,
        },
    }
}

/// Whether a surface of this kind is hollow sheet metal, as the body of a vehicle. The generic kind "metal" is not: it
/// also stands for posts and railings.
pub(crate) fn is_sheet(name: &str) -> bool {
    name != "metal" && ground::is_sheet(name)
}

/// The limb nearest to this position, and its distance (m); None: none within reach.
fn nearest(at: Place, limbs: [Place; 4]) -> Option<(usize, f32)> {
    let far = limbs.map(|l| (l[0] - at[0]).hypot(l[1] - at[1]).hypot(l[2] - at[2]));
    (0..4).zip(far).filter(|(_, far)| *far < FAR).min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Strength of a blow to a punching bag by the speed of the hand or foot (m/s; 0: not known). The title's moves have the same
/// strength for each punch in this exercise, whether it is a jab or a hook.
fn swing(fast: f32) -> f32 {
    const USUAL: f32 = 45.0;
    if fast > 0.5 { (40.0 * (fast / 6.0).powf(1.5)).clamp(34.0, 120.0) } else { USUAL }
}

fn ticks() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// A strike of the player hits `what`. Returns the type of the object, the limb (index in [`LIMBS`]; None: unknown) and
/// its distance (m), the name of the surface, and the kind of object.
fn seen(base: usize, what: usize, hit: usize) -> Option<(Met, Option<(usize, f32)>, &'static str, Whose)> {
    let (at, number) = (peek::<Place>(hit)?, peek::<u32>(hit.wrapping_add(GROUND))?);
    let (kind, whose) = ground::hit(base, number, what);
    let near = if ticks().saturating_sub(PLACED.load(Relaxed)) < HOLDS {
        nearest(at, PLACES.each_ref().map(|l| l.each_ref().map(|x| f32::from_bits(x.load(Relaxed)))))
    } else {
        None
    };
    Some((met(kind, whose), near, kind.map_or("unknown", |k| k.0), whose))
}

/// The hook, with the arguments that the title passes to its function.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn does(who: usize, what: usize, hit: usize, way: usize, how: usize, a: usize, b: usize, c: usize, d: usize) -> usize {
    let _inside = crate::unload::Inside::enter();
    let looks = LOOKS.load(Relaxed);
    if looks != NOTHING && !crate::unload::gone() {
        let base = crate::title::base();
        if ground::is_player(base, who)
            && let Some((met, near, name, whose)) = seen(base, what, hit)
        {
            let (hard, flags) = (peek::<f32>(how.wrapping_add(HARD)).unwrap_or(0.0), peek::<u32>(how.wrapping_add(FLAGS)).unwrap_or(0));
            let arm = armed(looks, flags, near.map(|n| n.0));
            let with = if let Some(arm) = arm {
                melee::strikes(arm, met, is_sheet(name), hard, 0.0);
                "the weapon"
            } else {
                // Unknown limb: the hands alternate.
                static RIGHT: AtomicBool = AtomicBool::new(false);
                let limb = near.map_or_else(|| usize::from(!RIGHT.fetch_xor(true, Relaxed)), |n| n.0);
                let hard = if met == Met::Bag { swing(f32::from_bits(FASTEST[limb].load(Relaxed))) } else { hard };
                fists::hits(Blow { met, sheet: is_sheet(name), foot: limb >= 2, right: limb % 2 == 1, hard: hard as u8 });
                ["the left hand", "the right hand", "the left foot", "the right foot"][limb]
            };
            if crate::haptics::measure::ON {
                let more = peek::<f32>(how.wrapping_add(HARD + 8)).unwrap_or(f32::NAN);
                let near = near.map_or("no limb near".into(), |(limb, far)| format!("limb {limb} at {far:.2} m, {:.1} m/s", f32::from_bits(FASTEST[limb].load(Relaxed))));
                note(looks, arm.is_some(), format!("{met:?}, {name} of a {whose:?}, with {with}, {near}, a move of [{hard:.1}, {more:.1}] with the flags {flags:#010x}"));
            }
        }
    }
    // SAFETY: the original target of the call, with the title's arguments.
    unsafe { std::mem::transmute::<usize, Does>(GOES.load(Acquire))(who, what, hit, way, how, a, b, c, d) }
}

/// The weapon with which a strike is made. `flags`: those of the move; `limb`: the one nearest to the point of impact.
/// None: a hand or a foot without the weapon. A strike that the title applies as an unarmed one still counts as one
/// with the weapon if the hand that holds it is the nearest limb.
fn armed(looks: u8, flags: u32, limb: Option<usize>) -> Option<Arm> {
    ARMS.get(usize::from(looks.checked_sub(ARMED)?)).copied().filter(|_| flags & BY_LIMB == 0 || limb == Some(RIGHT_HAND))
}

/// Redirects that call to [`does`]. Returns whether it still led to the title's own function.
///
/// # Safety
///
/// `base` must be the mapped title of build 1.0.2.1, and this module must stay loaded while the call leads here
/// (unload.rs).
unsafe fn hook(base: usize) -> Result<bool, String> {
    let at = base + CALL;
    if peek::<[u8; 5]>(at - BEFORE.len()) != Some(BEFORE) {
        return Err("other code before it".into());
    }
    // SAFETY: by the contract of this function; the last two bytes of the call lie in one aligned 8-byte word.
    Ok(unsafe { crate::title::divert(at, does as *const () as usize, &GOES) }? == base + DOES)
}

/// Diagnostic builds: the last strike, for a log line that also contains the title's haptic sounds after it.
struct Noted {
    line: String,
    at: u64,
    heard: crate::haptics::heard::Reader,
    /// The weapon in hand (0: none), and whether the strike was made with it.
    weapon: u32,
    armed: bool,
}
static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

fn note(looks: u8, armed: bool, line: String) {
    let weapon = if looks == BARE { 0 } else { crate::title::gun().0 };
    if let Ok(mut noted) = NOTED.try_lock() {
        noted.get_or_insert_with(|| Noted { line, at: ticks(), heard: crate::haptics::heard::Reader::new(), weapon, armed });
    }
}

/// Time after a strike within which the title's sounds are attributed to it (ms).
const AFTER: u64 = 250;

fn say() {
    static LINES: AtomicU32 = AtomicU32::new(0);
    let Ok(mut noted) = NOTED.try_lock() else { return };
    let Some(of) = noted.take_if(|n| ticks().saturating_sub(n.at) >= AFTER) else { return };
    if LINES.fetch_add(1, Relaxed) < 200 {
        let hit = if of.armed { melee::last() } else { fists::last() };
        let after: Vec<String> = of.heard.take(8).map(|b| format!("{:?} {:.3?} at {:.0} ms", b.what, b.loud(), (b.at as f32 - hit as f32) / 48.0)).collect();
        let weapon = if of.weapon == 0 { String::new() } else { format!("; {:#010x} in the hand", of.weapon) };
        let given = if of.armed { melee::given() } else { fists::given() };
        tracing::info!("fists: {}{weapon}; {given}; then {}", of.line, if after.is_empty() { "nothing".into() } else { after.join(", ") });
    }
}

/// Called while the effect is not needed.
pub(crate) fn rest() {
    LOOKS.store(NOTHING, Relaxed);
}

/// Called by the script in each frame in which the effect is needed. Strikes are only evaluated while the player is on
/// foot.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    let driving = crate::title::driving();
    let looks = match crate::title::gun() {
        _ if driving => NOTHING,
        (0, _) => BARE,
        (weapon, gun) => kind(api, player, weapon, gun).map_or(NOTHING, |arm| ARMED + arm as u8),
    };
    LOOKS.store(looks, Relaxed);
    if crate::haptics::measure::ON {
        say();
    }
    if driving {
        return;
    }
    static LED: AtomicBool = AtomicBool::new(false);
    if !LED.swap(true, Relaxed) {
        // SAFETY: the build has been checked (lib.rs), and the script only runs while the mod is loaded.
        match unsafe { hook(crate::title::base()) } {
            Ok(own) => tracing::info!("fists: what they hit is known{}", if own { "" } else { ", beside another mod there" }),
            Err(e) => tracing::warn!("fists: what they hit is not known, {e}"),
        }
    }
    let strikes = places(api, player);
    crate::slam::poll(api, player, strikes);
}

/// Kind of the weapon in hand. None: strikes with it are not evaluated, as for thrown weapons and binoculars.
fn kind(api: &Api, player: [u64; 2], weapon: u32, gun: bool) -> Option<Arm> {
    /// The last melee weapon, its kind, and the number of frames in which its size is still queried: the object is only
    /// in the hand some frames after the weapon has been selected.
    static KNOWN: Mutex<(u32, Arm, u32)> = Mutex::new((0, Arm::Bar, 0));
    const TRIES: u32 = 300;
    if gun || weapon == FLASHLIGHT {
        return Some(Arm::Butt);
    }
    if crate::title::group() != group::MELEE {
        return None;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.0 != weapon {
        *known = (weapon, Arm::Bar, TRIES);
    }
    if known.2 > 0 {
        known.2 -= 1;
        let size = size(api, player, weapon);
        if size.is_some() || known.2 == TRIES - 1 || known.2 == 0 {
            let knife = api.has(IS_KNIFE) && api.ask(IS_KNIFE, &[weapon.into()])[0] & 0xFF != 0;
            known.1 = arm_of(weapon, knife, size);
            if size.is_some() || known.2 == 0 {
                known.2 = 0;
                tracing::info!("fists: the weapon {weapon:#010x} counts as {:?}: knife {knife}, size {size:.3?} m", known.1);
            }
        }
    }
    Some(known.1)
}

/// Size of this weapon as an object in the player's hand (m, longest side first). None: it is not there yet, or the
/// size is not available.
fn size(api: &Api, [a, b]: [u64; 2], weapon: u32) -> Option<[f32; 3]> {
    /// The title writes a corner with an aligned 16-byte move.
    #[repr(C, align(16))]
    #[derive(Default)]
    struct Corner([f32; 4]);
    if ![IN_HAND, WEAPON_OF, MODEL, DIMENSIONS].iter().all(|&id| api.has(id)) {
        return None;
    }
    let object = api.ask(IN_HAND, &[a, b, 0]);
    if object == [0; 2] || api.ask(WEAPON_OF, &object)[0] as u32 != weapon {
        return None;
    }
    let mut corners: [Corner; 2] = Default::default();
    let [low, high] = corners.each_mut().map(|c| c.0.as_mut_ptr() as u64);
    api.ask(DIMENSIONS, &[api.ask(MODEL, &object)[0], low, high]);
    // SAFETY: both are local; the title has written to them, which the compiler does not know.
    let [low, high] = [0, 1].map(|i| unsafe { std::ptr::read_volatile(&corners[i].0) });
    let mut size = [0, 1, 2].map(|i| high[i] - low[i]);
    size.sort_by(|a, b| b.total_cmp(a));
    size.iter().all(|x| (0.001..4.0).contains(x)).then_some(size)
}

/// Melee weapons that cannot be told from others by their size: the steel pipe of the title, as thick as a stick of wood.
const PIPE: u32 = 0x3043_58ED;

/// Kind of a melee weapon, from the title's flag for knives and from its size (m, longest side first).
fn arm_of(weapon: u32, knife: bool, size: Option<[f32; 3]>) -> Arm {
    match size {
        _ if weapon == PIPE => Arm::Pipe,
        // A long, wide and thin blade; the title does not count it as a knife.
        Some([long, wide, thin]) if long >= 0.40 && (knife || wide >= 0.06 && thin < 0.03) => Arm::Machete,
        _ if knife => Arm::Blade,
        Some([long, ..]) if long < 0.17 => Arm::Knuckles,
        // Bottles.
        Some([long, ..]) if long < 0.33 => Arm::Butt,
        // Axes and hammers have a head across the handle. The hook of a crowbar and the head of a golf club are
        // narrower.
        Some([long, wide, _]) if wide >= if long < 0.55 { 0.11 } else { 0.17 } => Arm::Axe,
        // Baseball bats are long, thick and round.
        Some([long, wide, thin]) if long >= 0.6 && wide < 0.10 && thin >= 0.05 => Arm::Bat,
        _ => Arm::Bar,
    }
}

/// Stores the positions of the player's hands and feet during a strike. Returns whether the player strikes.
fn places(api: &Api, player: [u64; 2]) -> bool {
    /// The ped, and which of its limbs are known; queried once per ped.
    static KNOWN: Mutex<([u64; 2], [bool; 4])> = Mutex::new(([0; 2], [false; 4]));
    let [a, b] = player;
    if ![STRIKES, BONE_INDEX, BONE_COORDS].iter().all(|&id| api.has(id)) || api.ask(STRIKES, &[a, b, ANY, 0])[0] & 0xFF == 0 {
        return false;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.0 != player {
        *known = (player, LIMBS.map(|l| api.ask(BONE_INDEX, &[a, b, l])[0] as i32 > 0));
        tracing::info!("fists: the hands {:?}, the feet {:?}", &known.1[..2], &known.1[2..]);
    }
    // The positions of the last frame and its time; None: no strike then.
    static LAST: Mutex<Option<(Instant, [Place; 4])>> = Mutex::new(None);
    let (now, mut all) = (Instant::now(), [[f32::NAN; 3]; 4]);
    for (((to, limb), known), at_all) in PLACES.iter().zip(LIMBS).zip(known.1).zip(&mut all) {
        // A vector has x and y in the first cell and z in the second.
        let at = if known {
            let [xy, z] = api.ask(BONE_COORDS, &[a, b, limb, 0, 0]);
            [xy as u32, (xy >> 32) as u32, z as u32]
        } else {
            [f32::NAN.to_bits(); 3]
        };
        to.iter().zip(at).for_each(|(to, x)| to.store(x, Relaxed));
        *at_all = at.map(f32::from_bits);
    }
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, all));
    let last = last.map(|(then, all)| (now.duration_since(then).as_secs_f32(), all)).filter(|(dt, _)| APART.contains(dt));
    for (i, fastest) in FASTEST.iter().enumerate() {
        let is = last.map_or(0.0, |(dt, was)| {
            let [x, y, z] = [0, 1, 2].map(|k| all[i][k] - was[i][k]);
            let fast = x.hypot(y).hypot(z) / dt;
            (if fast.is_finite() { fast } else { 0.0 }).max(f32::from_bits(fastest.load(Relaxed)) * (-dt / FADES).exp())
        });
        fastest.store(is.to_bits(), Relaxed);
    }
    PLACED.store(ticks(), Relaxed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    #[test]
    fn each_kind_of_ground_has_a_material_for_strikes() {
        use Whose::*;
        let is = |kind: u32, whose| met(Some(ground::known(kind)), whose);
        let of = |name: &str, whose| (0..178).find(|k| ground::known(*k).0 == name).map(|k| is(k, whose)).unwrap_or_else(|| panic!("{name}"));
        let all = [
            ("ped_head", Person, Met::Head), ("ped_torso", Person, Met::Body), ("ped_limb", Person, Met::Body), ("ped_armour_heavy", Person, Met::Body), ("leather", Person, Met::Body),
            ("pelt_fur", Person, Met::Body), ("concrete", Map, Met::Wall), ("brick", Map, Met::Wall), ("tile_ceramic", Map, Met::Wall), ("plaster_board", Map, Met::Wood), ("wood", Map, Met::Wood),
            ("tree_bark", Map, Met::Wood), ("plastic_hollow", Thing, Met::Wood), ("metal", Thing, Met::Metal), ("veh_body_metal", Vehicle, Met::Metal), ("veh_body_fibreglass", Vehicle, Met::Wood),
            ("fibreglass", Thing, Met::Wood), ("veh_glass", Vehicle, Met::Glass), ("glass", Map, Met::Glass), ("glass_bulletproof", Map, Met::Wall), ("veh_glass_bulletproof", Vehicle, Met::Wall),
            ("bushes", Map, Met::Soft), ("sand_loose", Map, Met::Soft), ("upholstery", Thing, Met::Soft), ("veh_rubber", Vehicle, Met::Soft), ("cardboard", Thing, Met::Soft),
            ("plastic_vinyl_cover", Thing, Met::Bag), ("plastic_vinyl_cover", Vehicle, Met::Soft), ("leather", Thing, Met::Bag),
        ];
        for (name, whose, meant) in all {
            assert_eq!(of(name, whose), meant, "{name}");
        }
        assert_eq!([Person, Vehicle, Thing, Map].map(|w| met(None, w)), [Met::Body, Met::Metal, Met::Wood, Met::Wall], "one that is not known");
    }

    #[test]
    fn the_nearest_hand_or_foot_is_the_one_that_hits() {
        let player = [[10.0, 5.0, 1.4], [10.3, 5.6, 1.5], [10.0, 5.0, 0.1], [f32::NAN; 3]];
        let near = |at| nearest(at, player).map(|n| n.0);
        assert_eq!([[10.3, 5.7, 1.5], [10.1, 5.1, 1.2], [10.1, 5.3, 0.3], [10.0, 7.0, 1.4], [f32::NAN; 3]].map(near), [Some(1), Some(0), Some(2), None, None]);
        assert_eq!(nearest([0.0; 3], [[f32::NAN; 3]; 4]), None);
    }

    /// The positions are only queried during a strike, and only for the limbs that the title knows.
    #[test]
    fn object_hit_and_limb_of_a_strike() {
        use std::sync::atomic::AtomicU64;
        static STRIKING: AtomicU64 = AtomicU64::new(0);
        let api = crate::vh::fake::game(Box::new(|id, cells| match (id, cells) {
            (STRIKES, [7, 1, ANY, 0]) => Some([STRIKING.load(Relaxed), 0]),
            _ if STRIKING.load(Relaxed) == 0 => panic!("{id:x} {cells:?}"),
            // The left foot is unknown.
            (BONE_INDEX, [7, 1, limb]) => Some([if *limb == LIMBS[2] { u64::from(u32::MAX) } else { 40 }, 0]),
            (BONE_COORDS, [7, 1, limb, 0, 0]) => {
                let at = LIMBS.iter().position(|l| l == limb).unwrap() as f32;
                Some([u64::from((100.0 + at).to_bits()) | u64::from((-7.0f32).to_bits()) << 32, u64::from(1.0f32.to_bits())])
            }
            _ => panic!("{id:x} {cells:?}"),
        }));
        PLACED.store(0, Relaxed);
        assert!(!places(&api, [7, 1]));
        assert_eq!(PLACED.load(Relaxed), 0);
        STRIKING.store(1, Relaxed);
        assert!(places(&api, [7, 1]));
        let of = |i: usize| PLACES[i].each_ref().map(|x| f32::from_bits(x.load(Relaxed)));
        assert_eq!([of(0), of(1), of(3)], [[100.0, -7.0, 1.0], [101.0, -7.0, 1.0], [103.0, -7.0, 1.0]]);
        assert!(of(2)[0].is_nan());
        // Without an earlier frame of the same strike the speed is not known.
        assert_eq!(FASTEST.each_ref().map(|x| f32::from_bits(x.load(Relaxed))), [0.0; 4]);
        // A hit as laid out by the title, on a car. Without an image of the title its ground number stays unresolved.
        let mut car = [0u8; 0x40];
        car[0x30] = 2;
        let mut hit = [0u32; 16];
        hit[..3].copy_from_slice(&[101.1f32, -7.1, 1.0].map(f32::to_bits));
        let (what, at) = (car.as_ptr() as usize, hit.as_ptr() as usize);
        let (met, near, name, whose) = seen(0, what, at).unwrap();
        assert!((met, name, whose) == (Met::Metal, "unknown", Whose::Vehicle) && near.is_some_and(|(limb, far)| limb == 1 && (0.1..0.2).contains(&far)), "{near:?}");
        // Long after a strike the limb is unknown; and a hit that cannot be read is ignored.
        PLACED.store(1, Relaxed);
        assert_eq!(seen(0, 0, at).map(|s| (s.0, s.1)), Some((Met::Wall, None)));
        assert!(seen(0, what, 0x1_0000).is_none());
    }

    #[test]
    fn a_fast_hand_is_a_strong_blow_to_a_bag() {
        let all = [3.0, 5.0, 7.0, 10.0, 14.0, 30.0].map(swing);
        assert!(all[0] == 34.0 && all[5] == 120.0 && all.windows(2).all(|w| w[1] >= w[0]) && (45.0..55.0).contains(&all[2]), "{all:?}");
        assert_eq!(swing(0.0), 45.0);
    }

    #[test]
    fn the_kind_of_a_melee_weapon_follows_from_its_size() {
        for (name, knife, size, meant) in [
            ("hunting knife", true, [0.31, 0.06, 0.03], Arm::Blade),
            ("long knife", true, [0.62, 0.09, 0.04], Arm::Machete),
            ("machete", false, [0.459, 0.090, 0.020], Arm::Machete),
            ("knuckleduster", false, [0.117, 0.065, 0.040], Arm::Knuckles),
            ("bottle", false, [0.30, 0.08, 0.08], Arm::Butt),
            ("hammer", false, [0.34, 0.14, 0.04], Arm::Axe),
            ("hatchet", false, [0.40, 0.17, 0.04], Arm::Axe),
            ("fire axe", false, [0.90, 0.28, 0.05], Arm::Axe),
            ("wrench", false, [0.45, 0.10, 0.04], Arm::Bar),
            ("crowbar", false, [0.75, 0.14, 0.05], Arm::Bar),
            ("golf club", false, [1.05, 0.12, 0.09], Arm::Bar),
            ("nightstick", false, [0.60, 0.04, 0.04], Arm::Bar),
            ("pool cue", false, [1.45, 0.03, 0.03], Arm::Bar),
            ("baseball bat", false, [0.86, 0.07, 0.07], Arm::Bat),
        ] {
            assert_eq!(arm_of(1, knife, Some(size)), meant, "{name}");
        }
        assert_eq!([true, false].map(|knife| arm_of(1, knife, None)), [Arm::Blade, Arm::Bar], "unknown size");
        assert_eq!([None, Some([0.533, 0.032, 0.032])].map(|size| arm_of(PIPE, false, size)), [Arm::Pipe; 2]);
    }

    /// A move with the flag for unarmed strikes is a kick or a punch, except for the hand that holds the weapon.
    #[test]
    fn a_kick_is_no_strike_with_the_weapon() {
        for arm in ARMS {
            let with = |flags, limb| armed(ARMED + arm as u8, flags, limb);
            assert!([None, Some(0), Some(RIGHT_HAND), Some(3)].iter().all(|limb| with(0, *limb) == Some(arm) && with(0x8_0004, *limb) == Some(arm)));
            assert_eq!([None, Some(0), Some(RIGHT_HAND), Some(3)].map(|limb| with(BY_LIMB | 0x100, limb)), [None, None, Some(arm), None]);
        }
        assert!([NOTHING, BARE, ARMED + ARMS.len() as u8].iter().all(|looks| armed(*looks, 0, Some(RIGHT_HAND)).is_none()));
    }

    /// The size of a melee weapon is queried until the weapon is in the hand, and only once more after a change of
    /// weapons. The other kinds need no query.
    #[test]
    fn the_weapon_in_the_hand() {
        static FRAMES: AtomicU32 = AtomicU32::new(0);
        const BAT: u32 = 0x1234_5678;
        const AXE: u32 = 0x9234_5678;
        let api = crate::vh::fake::game(Box::new(|id, cells| match (id, cells) {
            // The object is that of the previous weapon in the first two frames.
            (IN_HAND, [7, 1, 0]) => Some([8, u64::from(FRAMES.fetch_add(1, Relaxed))]),
            (WEAPON_OF, [8, frame]) => Some([match frame { 0 | 1 => 5, 2 => BAT.into(), _ => i64::from(AXE as i32) as u64 }, 0]),
            (IS_KNIFE, [weapon]) if [BAT, AXE].map(u64::from).contains(weapon) => Some([0, 0]),
            (MODEL, [8, frame]) => Some([1 << 40 | frame, 0]),
            (DIMENSIONS, [model, low, high]) => {
                let size = if *model == 1 << 40 | 2 { [0.07, 0.86, 0.07] } else { [0.05, 0.17, 0.40] };
                // SAFETY: the two corners, as the title is given them.
                unsafe {
                    *(*low as *mut [f32; 4]) = [-0.02, -0.1, -0.03, 0.0];
                    *(*high as *mut [f32; 4]) = [size[0] - 0.02, size[1] - 0.1, size[2] - 0.03, 0.0];
                }
                assert!(low % 16 == 0 && high % 16 == 0, "the title requires aligned corners");
                None
            }
            _ => panic!("{id:x} {cells:x?}"),
        }));
        let of = |weapon: u32, gun: bool| kind(&api, [7, 1], weapon, gun);
        crate::title::as_if(false, (BAT, group::MELEE), [None; 2]);
        assert_eq!([(); 5].map(|()| of(BAT, false)), [Arm::Bar, Arm::Bar, Arm::Bat, Arm::Bat, Arm::Bat].map(Some));
        assert_eq!(FRAMES.load(Relaxed), 3, "no more queries once the size is known");
        assert_eq!([(); 2].map(|()| of(AXE, false)), [Some(Arm::Axe); 2]);
        assert_eq!(FRAMES.load(Relaxed), 4);
        crate::title::as_if(false, (5, group::THROWN), [None; 2]);
        assert_eq!([of(5, true), of(FLASHLIGHT, false), of(5, false)], [Some(Arm::Butt), Some(Arm::Butt), None]);
        crate::title::as_if(false, (0, 0), [None; 2]);
    }

    /// The call in an otherwise empty image, with all nine arguments, across two aligned 8-byte words as in the title.
    #[test]
    fn the_call_of_the_title_is_passed_on_unchanged() {
        // SAFETY: newly allocated memory, laid out like that part of the title, and never released, as the call keeps
        // leading here.
        unsafe {
            let room = VirtualAlloc(std::ptr::null(), 0x1_0000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
            assert!(room != 0);
            let base = room.wrapping_sub(DOES & !0xFFFF);
            // sub rsp, 58h; the five arguments on the stack; the call; add rsp, 58h; ret
            let mut code = vec![0x48, 0x83, 0xEC, 0x58];
            for (from, to) in [(0x80u32, 0x20u8), (0x88, 0x28), (0x90, 0x30), (0xA0, 0x40), (0x98, 0x38)] {
                code.extend([0x48, 0x8B, 0x84, 0x24]);
                code.extend(from.to_le_bytes());
                code.extend([0x48, 0x89, 0x44, 0x24, to]);
            }
            let start = base + CALL - code.len();
            code.push(0xE8);
            code.extend(((base + DOES) as i32).wrapping_sub((base + CALL + 5) as i32).to_le_bytes());
            code.extend([0x48, 0x83, 0xC4, 0x58, 0xC3]);
            std::ptr::copy_nonoverlapping(code.as_ptr(), start as *mut u8, code.len());
            // Combines all nine arguments into one number: rax = rcx, then rax = 2 rax + argument for the other eight.
            let mut sum = vec![0x48, 0x89, 0xC8];
            for more in [&[0x48u8, 0x01, 0xD0][..], &[0x4C, 0x01, 0xC0], &[0x4C, 0x01, 0xC8], &[0x48, 0x03, 0x44, 0x24, 0x28], &[0x48, 0x03, 0x44, 0x24, 0x30], &[0x48, 0x03, 0x44, 0x24, 0x38], &[0x48, 0x03, 0x44, 0x24, 0x40], &[0x48, 0x03, 0x44, 0x24, 0x48]] {
                sum.extend([0x48, 0x01, 0xC0]);
                sum.extend(more);
            }
            sum.push(0xC3);
            std::ptr::copy_nonoverlapping(sum.as_ptr(), (base + DOES) as *mut u8, sum.len());
            let blow = std::mem::transmute::<usize, Does>(start);
            let all = || blow(1, 2, 3, 4, 5, 6, 7, 8, 9);
            let meant = (1..=9).fold(0, |sum, x| 2 * sum + x);
            assert_eq!(all(), meant);
            assert_eq!(hook(base), Ok(true));
            assert_eq!((all(), GOES.load(Relaxed)), (meant, base + DOES));
            // Strikes are evaluated now: this one is not by the player, and the result does not change.
            LOOKS.store(BARE, Relaxed);
            assert_eq!(all(), meant);
            rest();
            assert_eq!(LOOKS.load(Relaxed), NOTHING);
            // Other code at this place: it is left unchanged.
            assert!(hook(base + 1).is_err());
        }
    }
}
