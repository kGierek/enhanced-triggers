//! Ground under the player's feet and under the wheels of a vehicle: its kind, and whether it is water. The title
//! determines both for each leg and each wheel, for its sounds and marks. This data is only read here; a separate ray
//! is cast only where the title has no result. Puddles come from the map that the title keeps of them around the player
//! for its rendering.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::haptics::feet::Ground::{self, *};
use crate::loader::peek;
use crate::vh::Api;

/// Map of the puddles: its centre, whether it is valid, and its width; and its cells, 64 by 64 bytes (255: completely
/// covered).
const MIDDLE: usize = 0x84D_B910;
const PUDDLES: usize = 0x84D_B920;
const WIDE: usize = 0x84D_B930;
const CELLS: usize = 0x84D_B974;
const SIDE: usize = 64;
/// Coverage from which the title plays a splash for a foot.
const PUDDLE: f32 = 0.6;

/// List of the grounds by number, each with its kind; and the title's flags for each kind: bit 9 is water.
const GROUNDS: usize = 0xA9B_33C0;
/// In the record of a ground: pointer to its name, and the maximum length that is read.
const CALLED: usize = 0x18;
const LONGEST: usize = 48;
const SAID_OF: usize = 0x9DC_3C98;
const SAID_OF_MANY: usize = 0x9DC_3CA0;
const IS_WATER: u32 = 1 << 9;

/// Pointer to the player's ped; and offset of the number by which the components of a ped or a vehicle are found.
const PLAYER: usize = 0xAB5_6E38;
pub(crate) const NUMBER: usize = 0x9C;
/// Type bits in the number of a ped and of a vehicle, and the table with the locations of their components, one list
/// for each type of component.
const PEOPLE: (u32, usize) = (0x6_0000, 0xABB_EECC);
pub(crate) const VEHICLES: (u32, usize) = (0x4_0000, 0xABB_DFE4);
/// Two components of a ped: its support on the ground, and its legs.
const STANDS: usize = 0x32;
const STEPS: usize = 0x1E;
/// In the first one: whether anything supports the ped, and the number of that ground, followed by the body that it
/// belongs to.
const ANYTHING: usize = 0x698;
const UNDER_FEET: usize = 0x680;
/// In the second one: when the title last processed the feet (in one of two places); the entity under the left foot,
/// followed by the number of that ground; and the offset of the same data for the right foot.
const WENT: usize = 0x648;
const UNDER_LEFT: usize = 0x3A8;
const RIGHT: usize = 0x50;
/// Also there: when the left foot last came down according to the title (title clock, ms); and the offset for the right
/// foot.
const CAME_DOWN: usize = 0x174;
const RIGHT_CAME: usize = 0x90;
/// Also there: Z component of the ground normal under the left foot (1: level); [`RIGHT`] further on for the right
/// foot.
const NORMAL_LEFT: usize = 0x388;
/// Flag in a ground number, above the 16 bits of its index: the polygon belongs to a staircase.
const STAIRS: u32 = 1 << 24;
/// The title's clock (ms), and how long its results remain valid (ms).
const CLOCK: usize = 0xABB_EF40;
const HOLDS: u32 = 500;
/// List of all bodies on which a ped can stand.
const BODIES: usize = 0xABB_F348;

/// Component of a vehicle: its wheels. It contains their number, followed by the pointer to the list of them (as in
/// abs.rs).
const WHEELS: usize = 0x32;
const COUNT: usize = 0x94;
const MOST: u32 = 12;
/// In a wheel: its position; its contact; its slip; the depth to which it sinks in; and the pointer to its constant
/// data, which contain the travel of its spring.
const SITS: usize = 0x990;
const TOUCHES: usize = 0x80;
const SLIDES: usize = 0xB60;
const IN_DEEP: usize = 0x137C;
const MADE: usize = 0x1180;
const STOP: usize = 0x30;
/// Also there: the slip at which the tyre has its best grip, sideways and longitudinal; the forces of the last
/// simulation step, in the same directions; the grip factors of this ground (by kind and wetness, longitudinal only,
/// and other influences); the load on the wheel; the height of its centre above the ground; and the pointer to its
/// drive data. In those: the torque of the engine and the maximum torque of all brakes (Nm), and whether the title
/// reduces the brake by itself (0: no).
const BEST: usize = SLIDES + 0x10;
const PUSHES: usize = 0xB40;
const GRIPS: [usize; 3] = [0xB00, 0xB08, 0xBE0];
const WEIGHT: usize = 0xBBC;
const HIGH: usize = 0x1290;
const TURNING: usize = 0x1188;
const DRIVEN: usize = 0x0C;
const EASED: usize = 0x60;
/// Also there: the angle by which it is steered (rad, positive: to the left), which the title sets in each simulation step;
/// and its direction ahead in the coordinates of the vehicle, which the title derives from that angle.
const STEERED: usize = 0x12BC;
const HEADS: usize = 0x11E0;
/// Largest plausible angle of steering (rad).
const TURNS_BY: f32 = 1.6;
/// From [`TOUCHES`] on, and [`BEFORE`] further on for the previous simulation step: compression of the spring, type of
/// the contact (0: none), and number of the ground.
const IN_BY: usize = 0x04;
const TOUCH: usize = 0x20;
const WHICH: usize = 0xA8;
const BEFORE: usize = 0x180;
/// Also there: pointer to the data of its tyre type, with the best grip and the longitudinal factor; and to an
/// individual value that replaces the best grip, if there is one.
const TYRE: usize = 0xAE8;
const BETTER: usize = TYRE + 8;
const STICKS: usize = 0x10;
/// Part of a wheel that is read, from the contact on (bytes).
const LONG: usize = IN_DEEP + 24 * 4 - TOUCHES;
type Block = [u32; LONG / 4];

/// Depth to which the player is submerged in water, 0 to 1: (entity) -> float.
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;

/// The title's kinds of ground in the order of their numbers: name, and haptic class under a foot. Kinds that only wet
/// the ground count as stone. `?`: the name is not known, and the class is that of the neighbouring kinds.
const KINDS: [(&str, Ground); 178] = [
    ("invalid", Stone), ("generic", Stone), ("concrete", Stone), ("tarmac", Stone), ("stone", Stone), ("stone_boulder", Stone), ("stone_dirt", Stone),
    ("brick", Stone), ("marble", Stone), ("paving", Stone), ("sandstone", Stone), ("sandstone_brittle", Stone), ("sand_compact", Earth),
    ("sand_deep", Sand), ("sand_loose", Sand), ("sand_wet", Earth), ("sand_wet_deep", Mud), ("sand_dirt", Sand), ("sand_grass", Sand),
    ("sand_gravel", Gravel), ("sand_shells", Gravel), ("quicksand", Mud), ("tar_pit", Mud), ("ice", Ice), ("snow_loose", Sand),
    ("snow_compact", Earth), ("slush", Mud), ("gravel", Gravel), ("gravel_large", Gravel), ("gravel_deep", Gravel), ("gravel_large_deep", Gravel),
    ("gravel_dirt", Gravel), ("gravel_grass", Gravel), ("gravel_muddy", Gravel), ("gravel_muddy_deep", Mud), ("gravel_small", Gravel),
    ("gravel_trap", Gravel), ("gravel_trap_deep", Gravel), ("dirt_dry", Earth), ("dirt_dry_deep", Earth), ("dirt_grass", Earth),
    ("dirt_loose", Earth), ("dirt_soil", Earth), ("dirt_soil_deep", Earth), ("mud_hard", Earth), ("mud_soft", Mud), ("mud_deep", Mud),
    ("mud_underwater", Mud), ("clay", Earth), ("clay_hard", Earth), ("manure", Mud), ("marsh", Mud), ("marsh_deep", Mud), ("ash", Sand),
    ("coal", Gravel), ("grass", Grass), ("grass_short", Grass), ("grass_lush", Grass), ("grass_dead", Grass), ("grass_golf", Grass), ("hay", Grass),
    ("bushes", Grass), ("bushes_sparse", Grass), ("bushes_dense", Grass), ("bushes_flowers", Grass), ("bushes_?", Grass), ("tree_bark", Wood),
    ("tree_pine", Wood), ("tree_pine_snow", Wood), ("tree_palm", Wood), ("leaves", Grass), ("leaves_dead", Grass), ("leaves_poison", Grass),
    ("leaves_caladium", Grass), ("leaves_maple", Grass), ("leaves_oak", Grass), ("leaves_ficus", Grass), ("leaves_palm", Grass),
    ("leaves_tobacco", Grass), ("leaves_tropical", Grass), ("leaves_tropical_poison", Grass), ("leaves_tropical_red", Grass), ("crop_husk", Grass),
    ("moss", Grass), ("pine_needles", Grass), ("twigs", Gravel), ("cactus", Grass), ("fruit", Mud), ("coral", Stone), ("metal", Metal),
    ("metal_thin", Metal), ("metal_solid_small", Metal), ("metal_canister", Metal), ("wood", Wood), ("wood_dusty", Wood), ("wood_polished", Wood),
    ("wood_splinter", Wood), ("wood_burning", Wood), ("wood_burnt", Wood), ("wood_?", Wood), ("wood_rotten", Wood), ("wood_solid_small", Wood),
    ("wood_laminated", Wood), ("woodchips", Grass), ("ceramic", Stone), ("terracotta", Stone), ("cloth", Cloth), ("cloth_?", Cloth),
    ("cloth_awning", Cloth), ("carpet_fabric", Cloth), ("carpet_fabric_dusty", Cloth), ("plastic", Wood), ("plastic_hollow", Wood), ("rubber", Cloth),
    ("plaster_board", Wood), ("plaster_stucco", Stone), ("paper", Cloth), ("feathers", Cloth), ("wicker", Wood), ("hemp_sack", Cloth),
    ("leather", Cloth), ("cardboard", Cloth), ("fibreglass", Wood), ("linoleum", Stone), ("tarpaulin", Cloth), ("upholstery", Cloth),
    ("tile_ceiling", Wood), ("tile_ceramic", Stone), ("plastic_perspex", Wood), ("plastic_solid_small", Wood), ("plastic_?", Wood),
    ("plastic_vinyl_cover", Cloth), ("waste_pile", Grass), ("glass", Metal), ("glass_bulletproof", Metal), ("glass_?", Metal),
    ("veh_body_metal", Metal), ("veh_glass", Metal), ("veh_body_wood", Wood), ("veh_body_?", Metal), ("veh_body_fibreglass", Wood),
    ("veh_body_plastic", Wood), ("veh_body_vinyl", Cloth), ("veh_rubber", Cloth), ("veh_glass_bulletproof", Metal), ("veh_glass_laminated", Metal),
    ("veh_hub_metal", Metal), ("veh_hub_plastic", Wood), ("veh_hub_wood", Wood), ("puddle", Stone), ("liquid_water", Stone), ("liquid_blood", Stone),
    ("liquid_oil", Stone), ("liquid_petrol", Stone), ("liquid_mud", Mud), ("liquid_moonshine", Stone), ("liquid_gunpowder", Sand),
    ("liquid_grain", Sand), ("liquid_snow", Sand), ("liquid_sand", Sand), ("liquid_flour", Sand), ("liquid_sugar", Sand), ("liquid_kerosene", Stone),
    ("liquid_acid", Stone), ("liquid_paint", Stone), ("liquid_beer", Stone), ("pelt_fur", Cloth), ("meat_dried", Cloth), ("meat_fresh", Cloth),
    ("bone", Wood), ("electric_fence", Metal), ("ped_head", Cloth), ("ped_torso", Cloth), ("ped_limb", Cloth), ("ped_foot", Cloth),
    ("ped_capsule", Cloth), ("ped_armour_heavy", Cloth), ("ped_armour_medium", Cloth),
];

/// Name and haptic class of a kind; stone if the kind is not known.
pub(crate) fn known(kind: u32) -> (&'static str, Ground) {
    KINDS.get(kind as usize).copied().unwrap_or(("unknown", Stone))
}
/// Hollow sheet metal, such as the bonnet of a car or a metal roof: it resonates when the player lands on it.
const SHEETS: [&str; 7] = ["metal", "metal_thin", "metal_canister", "veh_body_metal", "veh_body_?", "veh_body_fibreglass", "veh_body_plastic"];

/// Kind of the ground with this number.
pub(crate) fn kind_of(ground: u32) -> Option<u32> {
    kind(crate::title::base(), ground)
}

/// Whether the ground with this number is hollow sheet metal; and the same for the name of a kind.
pub(crate) fn booms(ground: u32) -> bool {
    kind(crate::title::base(), ground).is_some_and(|kind| is_sheet(known(kind).0))
}
pub(crate) fn is_sheet(kind: &str) -> bool {
    SHEETS.contains(&kind)
}

/// Kinds that are water.
const WATER: [&str; 2] = ["puddle", "liquid_water"];

/// Type of the entity to which a ground belongs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Whose {
    Map,
    Vehicle,
    Person,
    Thing,
}
use Whose::*;

/// `of`: address of an entity of the title. Anything other than a vehicle, a ped or an object belongs to the map.
fn whose(of: usize) -> Whose {
    match peek::<u8>(of.wrapping_add(0x30)) {
        Some(2) => Vehicle,
        Some(3) => Person,
        Some(4) => Thing,
        _ => Map,
    }
}

/// Coverage by puddles at a position on a map, interpolated between the four nearest cells. None: the position is not
/// on the map.
fn on_map(at: [f32; 2], middle: [f32; 2], wide: [f32; 2], cell: impl Fn(usize) -> Option<u8>) -> Option<f32> {
    let part = |i: usize| (at[i] - middle[i]) / wide[i] + 0.5;
    // The first row is the northernmost one.
    let place = [part(0), 1.0 - part(1)];
    if !place.iter().all(|p| (0.0..1.0).contains(p)) {
        return None;
    }
    let place = place.map(|p| (p * SIDE as f32 - 0.5).max(0.0));
    let first = place.map(|p| p as usize);
    let [x, y] = [0, 1].map(|i| place[i] - first[i] as f32);
    let of = |dx: usize, dy: usize| Some(f32::from(cell((first[0] + dx).min(SIDE - 1) + SIDE * (first[1] + dy).min(SIDE - 1))?) / 255.0);
    let row = |dy: usize| Some(of(0, dy)? * (1.0 - x) + of(1, dy)? * x);
    Some(row(0)? * (1.0 - y) + row(1)? * y)
}

/// Copy of the map of the puddles.
struct Puddles([u8; CELLS - MIDDLE + SIDE * SIDE]);

impl Puddles {
    fn now(base: usize) -> Option<Self> {
        peek(base + MIDDLE).map(Self).filter(|p| p.0[PUDDLES - MIDDLE] == 1)
    }

    /// Coverage at this position.
    fn of(&self, at: [f32; 3]) -> Option<f32> {
        let two = |from: usize| [0, 4].map(|i| f32::from_le_bytes(std::array::from_fn(|b| self.0[from - MIDDLE + i + b])));
        on_map([at[0], at[1]], two(MIDDLE), two(WIDE), |i| self.0.get(CELLS - MIDDLE + i).copied())
    }
}

/// Address from its two halves.
pub(crate) fn both(low: u32, high: u32) -> usize {
    low as usize | (high as usize) << 32
}

/// Kind of the ground with this number.
fn kind(base: usize, ground: u32) -> Option<u32> {
    // Mask of the number, number of grounds, size of a record, address of the first one; and the number that the title
    // uses for unknown ground, also in the air.
    let [counts, _, many, long, low, high, none, _] = peek::<[u32; 8]>(peek::<usize>(base + GROUNDS)?.wrapping_add(0x10))?;
    let which = ground & counts & 0xFFFF;
    if which >= many || which == none {
        return None;
    }
    peek::<u32>(both(low, high).wrapping_add(which as usize * long as usize + 0x40)).filter(|k| (*k as usize) < KINDS.len())
}

/// The title's name for the ground with this number, by which it looks some of them up ("METAL_CHAINLINK"). It
/// distinguishes a fence, a rail and a grating, which are all of the kind "metal". None: there is no readable name.
pub(crate) fn called(base: usize, ground: u32) -> Option<String> {
    let [counts, _, many, long, low, high] = peek::<[u32; 6]>(peek::<usize>(base + GROUNDS)?.wrapping_add(0x10))?;
    let which = ground & counts & 0xFFFF;
    let text = (which < many).then(|| peek::<usize>(both(low, high).wrapping_add(which as usize * long as usize + CALLED))).flatten()?;
    // In a single read. The memory directly behind the text may not be readable; in that case it is read byte by byte.
    let letters = peek::<[u8; LONGEST]>(text).map_or_else(|| (0..LONGEST).map_while(|i| peek::<u8>(text.wrapping_add(i))).collect(), Vec::from);
    let name: String = letters.into_iter().take_while(|b| *b != 0).map(|b| char::from(b.to_ascii_uppercase())).collect();
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')).then_some(name)
}

/// Record of the title's list of grounds (0x90 bytes or more), and the lists that two of its numbers refer to: place of the
/// number in the record; address and length of the list beside [`GROUNDS`]; and size of an entry. The first list contains
/// the effects for controllers without haptics, the second one the properties for a tyre.
const ON_PADS: [usize; 4] = [0x5C, 0x3A8, 0x3B0, 0x24];
const ON_TYRES: [usize; 4] = [0x60, 0x3C0, 0x3BC, 0x5C];
/// The effect of a rumble strip in the first list, by its last words: interval (ms), range of its duration (ms), and the
/// levels of the motors. It is certain at any speed from 2 to 50 m/s, and no other ground but a joint in a road has it.
const RIDGES: [u32; 4] = [100, 30 | 30 << 16, 0x6432_1E50, 0xFA];

/// Number and address of the entry that the ground with this number has in one of these lists.
fn entry(base: usize, ground: u32, [at, list, count, long]: [usize; 4]) -> Option<(usize, usize)> {
    let all = peek::<usize>(base + GROUNDS)?;
    let [counts, _, many, record, low, high] = peek::<[u32; 6]>(all.wrapping_add(0x10))?;
    let which = ground & counts & 0xFFFF;
    let n = (which < many).then(|| peek::<u16>(both(low, high).wrapping_add(which as usize * record as usize + at))).flatten()?;
    let (list, many) = (peek::<usize>(all.wrapping_add(list))?, peek::<u16>(all.wrapping_add(count))?);
    (n < many).then(|| (usize::from(n), list.wrapping_add(usize::from(n) * long)))
}

/// Whether the ground with this number has the title's controller effect for the ridges of a rumble strip. None: the list
/// is not there yet.
pub(crate) fn ridged(base: usize, ground: u32) -> Option<bool> {
    peek::<usize>(base + GROUNDS).filter(|all| *all != 0)?;
    let is = entry(base, ground, ON_PADS).and_then(|(_, at)| peek::<[u32; 9]>(at));
    Some(is.is_some_and(|is| is[5..] == RIDGES))
}

/// The title's numbers of the grounds that are rails of a railway: how many, and address of the first one (64 bits each).
/// The title compares the ground under each wheel with them, for its sounds.
const RAILS: [usize; 2] = [0x9E5_4234, 0x9E5_4238];

/// The numbers in that list.
fn rails(base: usize) -> impl Iterator<Item = u32> {
    let list = || Some((peek::<u32>(base + RAILS[0])? as usize, peek::<usize>(base + RAILS[1])?));
    let (many, first) = list().unwrap_or_default();
    (0..many.min(8)).filter_map(move |n| peek::<u64>(first.wrapping_add(8 * n))).filter_map(|rail| u32::try_from(rail).ok())
}

/// Whether the ground with this number is a rail of a railway.
pub(crate) fn is_rail(base: usize, ground: u32) -> bool {
    rails(base).any(|rail| rail == ground & 0xFFFF)
}

/// Whether the ground with this number is the sleepers of a railway: it is made of wood and belongs to the group of the
/// rails. The title has them next to each other in its list of grounds, with the ballast, and the first word of a name is
/// that of its group.
pub(crate) fn is_sleeper(base: usize, ground: u32) -> bool {
    let ground = ground & 0xFFFF;
    let wood = || kind(base, ground).is_some_and(|kind| known(kind).1 == Wood);
    let group = |of: u32| called(base, of).and_then(|name| name.split_once('_').map(|(group, _)| group.to_owned()));
    rails(base).any(|rail| rail != ground && wood() && (rail.abs_diff(ground) <= 2 || group(rail).is_some_and(|its| group(ground) == Some(its))))
}

/// Whether the ground with this number is soil that the tyres deform: its group in the title's list, the first word of its name.
pub(crate) fn is_soil(base: usize, ground: u32) -> bool {
    called(base, ground & 0xFFFF).is_some_and(|name| name.starts_with("DEFORM_"))
}

/// Whether the ground with this number is an open metal grating, such as the deck of a bridge.
pub(crate) fn is_grating(base: usize, ground: u32) -> bool {
    called(base, ground & 0xFFFF).is_some_and(|name| name.starts_with("ROAD_METAL_HOLLOW") || name.contains("METAL_GRATING"))
}

/// For the log of a diagnostic build: the title's own controller haptics for the ground with this number (probability, range
/// of speeds in m/s, interval in ms, and duration), and its unevenness for a tyre.
pub(crate) fn on_pads(ground: u32) -> Option<String> {
    let base = crate::title::base();
    kind(base, ground)?;
    let pads = entry(base, ground, ON_PADS).and_then(|(n, at)| Some((n, peek::<[u32; 9]>(at)?))).map_or("none for a pad".into(), |(n, is)| {
        let [likely, from, to] = [2, 3, 4].map(|i| f32::from_bits(is[i]));
        format!("no. {n} for a pad: {likely:.2} likely from {from:.1} to {to:.1} m/s, each {} ms for {} to {}, {:08x} {:08x}", is[5], is[6] & 0xFFFF, is[6] >> 16, is[7], is[8])
    });
    let uneven = entry(base, ground, ON_TYRES).and_then(|(n, at)| Some((n, peek::<f32>(at.wrapping_add(0x54))?))).map_or(String::new(), |(n, is)| format!("; tyres no. {n}, {is:.3} uneven"));
    Some(format!("{pads}{uneven}"))
}

/// Name and haptic class of the ground of a hit, by the title's number, if it is known; and the type of the entity
/// `of`.
pub(crate) fn hit(base: usize, ground: u32, of: usize) -> (Option<(&'static str, Ground)>, Whose) {
    (kind(base, ground).map(known), whose(of))
}

/// Whether `who`, the address of a ped, is the player.
pub(crate) fn is_player(base: usize, who: usize) -> bool {
    who != 0 && peek::<usize>(base + PLAYER) == Some(who)
}

/// The title's flags for a kind; 0 if it has none.
fn said_of(base: usize, kind: u32) -> u32 {
    let find = || {
        let (list, mut of) = (peek::<usize>(base + SAID_OF)?, 0..usize::from(peek::<u16>(base + SAID_OF_MANY)?));
        // Binary search: the list is sorted by the numbers.
        while !of.is_empty() {
            let at = of.start + of.len() / 2;
            match peek::<u32>(list + 16 * at)?.cmp(&kind) {
                std::cmp::Ordering::Less => of.start = at + 1,
                std::cmp::Ordering::Greater => of.end = at,
                std::cmp::Ordering::Equal => return peek::<u32>(peek::<usize>(list + 16 * at + 8)?.wrapping_add(0x28)),
            }
        }
        None
    };
    find().unwrap_or(0)
}

/// Component of the type `sort` of the entity `who`, found in the same way as by the title. `like` and `told`: see
/// [`PEOPLE`].
fn part(base: usize, (like, told): (u32, usize), who: u32, sort: usize) -> Option<usize> {
    if who & 0x3E_0000 != like {
        return None;
    }
    let told = peek::<[u32; 9]>(base + told)?;
    let [places, lists] = [3, 7].map(|i| both(told[i], told[i + 1]));
    // Index of the entity in the list of each type of component, if it has one.
    let place = (who & 0x1_FFFF).wrapping_mul(told[0]).wrapping_add(sort as u32) as usize;
    let place = peek::<u16>(places.wrapping_add(2 * place)).filter(|p| *p != u16::MAX)?;
    let [first, long] = peek::<[usize; 2]>(lists.wrapping_add(16 * sort))?;
    Some(first.wrapping_add(usize::from(place).wrapping_mul(long)))
}

/// Component of a vehicle, by the address of the vehicle.
pub(crate) fn its(base: usize, vehicle: usize, sort: usize) -> Option<usize> {
    part(base, VEHICLES, peek::<u32>(vehicle.wrapping_add(NUMBER))?, sort)
}

/// The same by the title's number of the vehicle.
pub(crate) fn its_by(base: usize, number: u32, sort: usize) -> Option<usize> {
    part(base, VEHICLES, number, sort)
}

/// Component table of vehicles for the component that holds the physical structure; its type is stored in the table.
/// The table of peds follows directly.
pub(crate) const HANGS: usize = 0xABB_F820;
const PEDS: usize = 0x238;
fn structure(base: usize, handle: u32) -> Option<usize> {
    let (like, table) = if handle & 0x3E_0000 == PEOPLE.0 { (PEOPLE.0, HANGS + PEDS) } else { (VEHICLES.0, HANGS) };
    let sort = peek::<u8>(base + table + 0x61).filter(|s| *s != u8::MAX)?;
    part(base, (like, table + 0x14), handle, sort.into())
}

/// Component of a vehicle whose type is stored in its component table, at this offset.
pub(crate) fn typed(base: usize, vehicle: usize, at: usize) -> Option<usize> {
    let sort = peek::<u8>(base + HANGS + at).filter(|s| *s != u8::MAX)?;
    part(base, (VEHICLES.0, HANGS + 0x14), peek::<u32>(vehicle.wrapping_add(NUMBER))?, sort.into())
}

/// The same for a ped, by its number.
pub(crate) fn ped_typed(base: usize, ped: u32, at: usize) -> Option<usize> {
    let table = HANGS + PEDS;
    let sort = peek::<u8>(base + table + at).filter(|s| *s != u8::MAX)?;
    part(base, (PEOPLE.0, table + 0x14), ped, sort.into())
}

/// Number of an entity, by its address.
pub(crate) fn number(entity: usize) -> Option<u32> {
    peek::<u32>(entity.wrapping_add(NUMBER))
}

/// Address of the skeleton instance of a vehicle, person or animal: from its physical structure, including the
/// replacement used after damage, otherwise from the drawable.
pub(crate) fn skeleton(base: usize, entity: usize) -> Option<usize> {
    let at = |of: usize, offset: usize| peek::<usize>(of.wrapping_add(offset)).filter(|p| *p != 0);
    let whole = structure(base, peek::<u32>(entity.wrapping_add(NUMBER))?).and_then(|s| at(s, 0x18));
    let found = whole.and_then(|whole| match at(whole, 0x170) {
        None => at(whole, 0x1A0),
        Some(kept) => at(at(kept, 0x100)?, 0x1A0).or_else(|| at(at(at(kept, 0x468).or_else(|| at(kept, 0x4A0))?, 0x100)?, 0x1A0)),
    });
    found.or_else(|| at(at(entity, 0xF0)?, 0x10))
}

/// Address of the player's ped, and its component of this type.
pub(crate) fn player_ped(base: usize) -> Option<usize> {
    peek::<usize>(base + PLAYER).filter(|player| *player != 0)
}
pub(crate) fn player_component(base: usize, sort: usize) -> Option<usize> {
    part(base, PEOPLE, peek::<u32>(player_ped(base)?.wrapping_add(NUMBER))?, sort)
}

/// A component of any ped (person or animal) by its handle.
pub(crate) fn ped_part(base: usize, handle: u32, sort: usize) -> Option<usize> {
    part(base, PEOPLE, handle, sort)
}

/// The title's clock (ms).
pub(crate) fn clock(base: usize) -> Option<u32> {
    peek::<u32>(base + CLOCK)
}

/// Ground that the title has found under this foot of the player, which it updates every frame.
fn by_foot(base: usize, right: bool) -> Option<(u32, Whose)> {
    let steps = player_component(base, STEPS)?;
    let (now, went) = (clock(base)?, peek::<[u32; 2]>(steps.wrapping_add(WENT))?);
    if went.iter().all(|t| now.wrapping_sub(*t) > HOLDS) {
        return None;
    }
    let [of, ground] = peek::<[usize; 2]>(steps + UNDER_LEFT + if right { RIGHT } else { 0 })?;
    Some((there(ground as u32)?, whose(of)))
}

/// Ground properties under one foot of the player: whether the title flags it as stairs, and the Z component of its
/// normal.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Footing {
    pub stairs: bool,
    pub level: f32,
}

/// None: the title has no recent result for this foot.
pub(crate) fn footing(right: bool) -> Option<Footing> {
    footing_in(crate::title::base(), right)
}

fn footing_in(base: usize, right: bool) -> Option<Footing> {
    let (ground, _) = by_foot(base, right)?;
    let level = peek::<f32>(player_component(base, STEPS)? + NORMAL_LEFT + if right { RIGHT } else { 0 }).filter(|z| (-1.01..1.01).contains(z))?;
    // The flag is also accepted from the ground under the whole ped.
    Some(Footing { stairs: (ground | by_weight(base).map_or(0, |g| g.0)) & STAIRS != 0, level })
}

/// Ground that supports the player.
fn by_weight(base: usize) -> Option<(u32, Whose)> {
    let stands = player_component(base, STANDS)?;
    if peek::<u8>(stands.wrapping_add(ANYTHING))? == 0 {
        return None;
    }
    let [ground, body] = peek::<[usize; 2]>(stands + UNDER_FEET)?;
    Some((there(ground as u32)?, owner(base, body).map_or(Map, whose)))
}

/// For diagnostic builds: the title's clock, and the time at which each foot of the player last came down according to the
/// title (ms).
pub(crate) fn came_down() -> Option<(u32, [u32; 2])> {
    moments(crate::title::base())
}

fn moments(base: usize) -> Option<(u32, [u32; 2])> {
    let steps = player_component(base, STEPS)?;
    let of = |foot: usize| peek::<u32>(steps.wrapping_add(CAME_DOWN + RIGHT_CAME * foot));
    Some((clock(base)?, [of(0)?, of(1)?]))
}

/// None: the title has no ground, which it marks by this value in the lower half of the number.
fn there(ground: u32) -> Option<u32> {
    (ground & 0xFFFF != 0xFFFF).then_some(ground)
}

/// Entity to which a body belongs. Slots of the list are reused: the upper half of `body` is a counter by which an
/// outdated reference is detected.
fn owner(base: usize, body: usize) -> Option<usize> {
    let list = peek::<usize>(peek::<usize>(base + BODIES)?.wrapping_add(0x28))?;
    let [at, time] = peek::<[usize; 2]>(list.wrapping_add(16 * (body & 0xFFFF)))?;
    if time as u16 != (body >> 16) as u16 || peek::<u8>(at.wrapping_add(0x154))? & 1 == 0 {
        return None;
    }
    peek::<usize>(at + 0x48)
}

/// Current state of a wheel. In the air it has no ground and no slip, and its spring is not compressed: all of these
/// are 0.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)] // used by the haptics of the wheels
pub(crate) struct Wheel {
    /// Position in the vehicle (m): to the right of the centre, ahead of it, above it.
    pub place: [f32; 3],
    pub touching: bool,
    /// Position of the contact in the world.
    pub at: [f32; 3],
    /// Ground of the contact: the title's number of its kind (name: [`known`]), its haptic class, and the entity to
    /// which it belongs.
    pub kind: u32,
    pub ground: Ground,
    pub whose: Whose,
    /// Depth to which the wheel sinks into soft ground (m); and whether it is in a puddle or in other water.
    pub sinks: f32,
    pub wet: bool,
    /// Slip as a share of the speed, 10 at most. Sideways: negative if the wheel slides to the right. Longitudinal:
    /// positive if the wheel spins, negative if it is braked, -1 if it is locked; reversed while driving backwards.
    pub slip: [f32; 2],
    /// Slip by the title's own measure: up to 1 the tyre grips, above that it slides, from 2.5 on completely.
    pub slides: f32,
    /// Speed over the ground, to the right of the wheel and ahead (m/s).
    pub pace: [f32; 2],
    /// Compression of the spring, and its maximum (m).
    pub squeezed: f32,
    pub stop: f32,
    /// Angle by which it is steered (rad, positive: to the right); 0 also if the value is not valid.
    pub steered: f32,
}

/// Forces on a wheel at the same time. In the title's tyre model, the force increases with the slip up to the slip of
/// the best grip, and decreases beyond it: at the share s of that slip it is s (2 - s) of the maximum, which is
/// proportional to the load and to the grip of the ground (read in its code).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Works {
    /// Slip relative to the slip of the best grip: sideways, and longitudinal (positive: driven, negative: braked).
    /// ([`Wheel::slides`] uses the best values of both directions together, and is 0.6 to 0.7 where a tyre that is only
    /// braked has its best grip.)
    pub slips: [f32; 2],
    /// Force on the vehicle, in the same directions (N).
    pub pushes: [f32; 2],
    /// Torque of the engine, and torque of all brakes while the wheel turns (Nm). The first is negative while the
    /// engine brakes; the second does not change when the wheel locks.
    pub driven: f32,
    pub braked: f32,
    /// The title reduces the brake by itself, because the wheel is about to lock.
    pub eased: bool,
    /// Load on the wheel (N); longitudinal grip of the ground, about 1 on a dry road; and height of the centre of the
    /// wheel above the ground (m).
    pub load: f32,
    pub grip: f32,
    pub high: f32,
    /// Longitudinal grip of the tyre type according to the title's table; 0: not known.
    pub table: f32,
}

impl Works {
    /// Total slip relative to the slip of the best grip.
    pub(crate) fn slip(&self) -> f32 {
        self.slips[0].hypot(self.slips[1])
    }
}

/// The first N wheels of this vehicle, and the forces on each of them.
pub(crate) fn wheels_at_work<const N: usize>(vehicle: usize) -> [Option<(Wheel, Works)>; N] {
    at_work(crate::title::base(), vehicle)
}

fn at_work<const N: usize>(base: usize, vehicle: usize) -> [Option<(Wheel, Works)>; N] {
    let (at, mut look) = (places::<N>(base, vehicle), Look::new(base));
    at.map(|at| {
        let is = Look::block(at?)?;
        Some((look.wheel_of(&is)?, works(&is)?))
    })
}

/// None: the values are not those of a wheel.
fn works(is: &Block) -> Option<Works> {
    let word = |to: usize| is[(to - TOUCHES) / 4];
    let number = |to: usize| f32::from_bits(word(to));
    let [now, best, pushes] = [SLIDES, BEST, PUSHES].map(|at| [number(at), number(at + 4)]);
    let turning = peek::<[u32; EASED / 4 + 1]>(both(word(TURNING), word(TURNING + 4)))?;
    let [driven, braked] = [0, 1].map(|i| f32::from_bits(turning[DRIVEN / 4 + i]));
    let is = Works {
        slips: [0, 1].map(|i| now[i] / best[i]), pushes, driven, braked: braked.abs(), eased: turning[EASED / 4] != 0, load: number(WEIGHT),
        grip: GRIPS.map(number).iter().product(), high: number(HIGH), table: table([TYRE, BETTER].map(|at| both(word(at), word(at + 4)))).unwrap_or(0.0),
    };
    let fine = best.iter().all(|b| (1e-3..100.0).contains(b)) && is.slips.iter().all(|s| s.is_finite()) && [pushes[0], pushes[1], driven, braked].iter().all(|n| n.abs() < 1e6);
    (fine && (0.0..1e6).contains(&is.load) && (0.0..20.0).contains(&is.grip) && (0.05..3.0).contains(&is.high)).then_some(is)
}

/// Longitudinal grip of this tyre type, or of this individual tyre.
fn table([sort, better]: [usize; 2]) -> Option<f32> {
    let [best, _, ahead] = peek::<[f32; 3]>(sort.wrapping_add(STICKS))?;
    let best = if better != 0 { peek::<f32>(better).filter(|b| *b > 0.0).unwrap_or(best) } else { best };
    Some(best * ahead).filter(|sticks| (0.05..20.0).contains(sticks))
}

/// Ground of a wheel now and in the title's previous simulation step, which may lie between two checks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Steps {
    /// Compression of the spring in the previous step (m). None: no contact.
    pub was: Option<f32>,
    /// The title's numbers of the grounds in the current and in the previous step. They are more specific than the
    /// kinds.
    pub grounds: [u32; 2],
    /// Direction of the wheel in the vehicle: to the right, and ahead.
    pub heads: [f32; 2],
}

/// The first four wheels of this vehicle as in [`under_wheels`], each with its previous step.
pub(crate) fn wheels_by_steps(vehicle: usize) -> [Option<(Wheel, Steps)>; 4] {
    by_steps(crate::title::base(), vehicle)
}

fn by_steps(base: usize, vehicle: usize) -> [Option<(Wheel, Steps)>; 4] {
    let mut look = Look::new(base);
    places::<4>(base, vehicle).map(|at| {
        let is = Look::block(at?)?;
        Some((look.wheel_of(&is)?, steps(&is)))
    })
}

fn steps(is: &Block) -> Steps {
    let word = |to: usize| is[to / 4];
    let was = f32::from_bits(word(BEFORE + IN_BY));
    Steps { was: (word(BEFORE + TOUCH) != 0 && (0.0..5.0).contains(&was)).then_some(was), grounds: [word(WHICH), word(BEFORE + WHICH)], heads: [0, 4].map(|to| f32::from_bits(word(HEADS + to - TOUCHES))) }
}

/// The first four wheels of this vehicle, in the title's order, read together: about 15 reads if all of them are on the
/// same ground. None: there is no such wheel, or the values are not valid.
#[allow(dead_code)]
pub(crate) fn under_wheels(vehicle: usize) -> [Option<Wheel>; 4] {
    wheels(crate::title::base(), vehicle)
}

/// A single wheel by its index.
#[allow(dead_code)]
pub(crate) fn under_wheel(vehicle: usize, i: usize) -> Option<Wheel> {
    wheel(crate::title::base(), vehicle, i)
}

pub(crate) fn wheel(base: usize, vehicle: usize, i: usize) -> Option<Wheel> {
    let (many, list) = listed(base, vehicle)?;
    if i < many { Look::new(base).wheel(peek(list.wrapping_add(8 * i))?) } else { None }
}

fn wheels(base: usize, vehicle: usize) -> [Option<Wheel>; 4] {
    let mut look = Look::new(base);
    places::<4>(base, vehicle).map(|at| look.wheel(at?))
}

/// Addresses of the first N wheels.
fn places<const N: usize>(base: usize, vehicle: usize) -> [Option<usize>; N] {
    let Some((many, list)) = listed(base, vehicle) else { return [None; N] };
    // The first four addresses are read together, if there are that many.
    let all = if many >= 4 { peek::<[usize; 4]>(list) } else { None };
    std::array::from_fn(|i| match all {
        Some(all) if i < 4 => Some(all[i]),
        _ if i < many => peek(list.wrapping_add(8 * i)),
        _ => None,
    })
}

/// Number of wheels of a vehicle, and address of the list of them.
fn listed(base: usize, vehicle: usize) -> Option<(usize, usize)> {
    let has = part(base, VEHICLES, peek::<u32>(vehicle.wrapping_add(NUMBER))?, WHEELS)?;
    let [many, low, high] = peek::<[u32; 3]>(has.wrapping_add(COUNT))?;
    (many <= MOST).then(|| (many as usize, both(low, high)))
}

/// Data that the wheels of one check have in common are read only once: the puddles; and the ground, its entity and the
/// constant data of the last wheel, by their numbers or addresses.
struct Look {
    base: usize,
    puddles: Option<Option<Puddles>>,
    kind: Option<(u32, u32)>,
    whose: Option<(usize, Whose)>,
    stop: Option<(usize, f32)>,
}

/// The previous result for `what`, or a new one.
fn once<A: Copy + PartialEq, B: Copy>(last: &mut Option<(A, B)>, what: A, ask: impl FnOnce() -> Option<B>) -> Option<B> {
    if last.is_none_or(|l| l.0 != what) {
        *last = Some((what, ask()?));
    }
    last.map(|l| l.1)
}

impl Look {
    fn new(base: usize) -> Self {
        Self { base, puddles: None, kind: None, whose: None, stop: None }
    }

    /// The wheel at the address `at`.
    fn wheel(&mut self, at: usize) -> Option<Wheel> {
        self.wheel_of(&Self::block(at)?)
    }

    fn block(at: usize) -> Option<Block> {
        peek::<Block>(at.wrapping_add(TOUCHES))
    }

    fn wheel_of(&mut self, is: &Block) -> Option<Wheel> {
        let (word, base) = (|to: usize| is[(to - TOUCHES) / 4], self.base);
        let three = |to: usize| [0, 4, 8].map(|i| f32::from_bits(word(to + i)));
        let (place, made) = (three(SITS), both(word(MADE), word(MADE + 4)));
        let stop = once(&mut self.stop, made, || peek::<f32>(made.wrapping_add(STOP))).filter(|s| (0.0..5.0).contains(s))?;
        let [now, best, all, pace] = [0, 16, 32, 48].map(|i| { let [side, ahead, _] = three(SLIDES + i); [side, ahead] });
        if !place.iter().all(|x| x.abs() < 50.0) || ![now, best, all, pace].as_flattened().iter().all(|x| x.abs() < 1000.0) {
            return None;
        }
        let steered = Some(-f32::from_bits(word(STEERED))).filter(|angle| angle.abs() < TURNS_BY).unwrap_or(0.0);
        let hangs = Wheel { place, touching: false, at: [0.0; 3], kind: 0, ground: Stone, whose: Map, sinks: 0.0, wet: false, slip: [0.0; 2], slides: 0.0, pace, squeezed: 0.0, stop, steered };
        // Type of the contact (0: none), compression of the spring, position, entity and ground.
        if word(TOUCHES + TOUCH) == 0 {
            return Some(hangs);
        }
        let (squeezed, at) = (f32::from_bits(word(TOUCHES + IN_BY)), three(TOUCHES + 0x30));
        let (of, number) = (both(word(TOUCHES + 0x90), word(TOUCHES + 0x94)), word(TOUCHES + WHICH));
        let [sinks, water] = [IN_DEEP, IN_DEEP + 0x5C].map(|to| f32::from_bits(word(to))).map(|d| if (0.0..10.0).contains(&d) { d } else { 0.0 });
        if !(0.0..5.0).contains(&squeezed) {
            return None;
        }
        let kind = once(&mut self.kind, number, || kind(base, number)).unwrap_or(0);
        let (name, ground) = known(kind);
        let wet = water > 0.0 || WATER.contains(&name) || self.puddles.get_or_insert_with(|| Puddles::now(base)).as_ref().and_then(|p| p.of(at)).is_some_and(|p| p > PUDDLE);
        let whose = if of == 0 { Map } else { once(&mut self.whose, of, || Some(whose(of))).unwrap_or(Map) };
        Some(Wheel { touching: true, at, kind, ground, whose, sinks, wet, slip: now, slides: slides(now, best, all), squeezed, ..hangs })
    }
}

/// The title's measure of the slip in both directions together: from the current slip, the one of the best grip, and
/// the one of complete sliding.
fn slides(now: [f32; 2], best: [f32; 2], all: [f32; 2]) -> f32 {
    let [now, best, all] = [now, best, all].map(|[x, y]| x.hypot(y));
    if now <= best {
        if best > 0.0 { now / best } else { 0.0 }
    } else {
        1.0 + if all > best { 1.5 * (now - best) / (all - best) } else { 1.5 }
    }
}

/// Share of the player's body in the water, 0 to 1.
pub(crate) fn submerged(api: &Api, player: [u64; 2]) -> f32 {
    if api.has(SUBMERGED) { f32::from_bits(api.ask(SUBMERGED, &player)[0] as u32) } else { 0.0 }
}

/// Whether a foot set down here steps into water, and the haptic class of the surface. `player`: the player.
pub(crate) fn step(api: &Api, player: [u64; 2], right: bool, at: [f32; 3]) -> (bool, Ground) {
    if player == [0; 2] || !at.iter().all(|x| x.is_finite()) {
        return (false, Ground::default());
    }
    comes_down(crate::title::base(), api, player, right, at)
}

fn comes_down(base: usize, api: &Api, player: [u64; 2], right: bool, at: [f32; 3]) -> (bool, Ground) {
    let by_ray = || crate::cover::ground(api, [at[0], at[1], at[2] + 0.6], at[2] - 0.6, player).map(|(ground, _)| (ground, Map));
    // In descending order of accuracy. A result whose kind is not known is skipped.
    let ways: [&dyn Fn() -> Option<(u32, Whose)>; 3] = [&|| by_foot(base, right), &|| by_weight(base), &by_ray];
    let found = ways.iter().enumerate().find_map(|(way, look)| look().and_then(|(ground, whose)| Some((way, kind(base, ground)?, whose))));
    let on = found.map(|f| f.1);
    let is = on.map_or(0, |kind| said_of(base, kind));
    let puddle = Puddles::now(base).and_then(|p| p.of(at));
    let deep = submerged(api, player);
    let wet = is_wet(puddle, deep, is);
    // Diagnostic builds: compares the title's result with that of a ray.
    let ray = if crate::haptics::measure::ON && found.is_some_and(|f| f.0 < 2) { by_ray().and_then(|(ground, _)| kind(base, ground)) } else { None };
    TOLD.lock().unwrap_or_else(|e| e.into_inner()).count(found, ray);
    static SAID: AtomicU64 = AtomicU64::new(u64::MAX);
    static LINES: AtomicU64 = AtomicU64::new(0);
    // Logged again when the coverage changes by a fifth.
    let now = u64::from(wet) << 32 | puddle.map_or(9, |p| (p * 5.0) as u64);
    let (name, feels) = on.map_or(("nothing known", Ground::default()), known);
    if SAID.swap(now, Relaxed) != now && LINES.fetch_add(1, Relaxed) < 150 {
        tracing::info!("steps: {}: puddle {puddle:.2?}, {deep:.2} in water, on {name} ({is:x})", if wet { "into water" } else { "on the ground" });
    }
    (wet, feels)
}

fn is_wet(puddle: Option<f32>, deep: f32, is: u32) -> bool {
    puddle.is_some_and(|p| p > PUDDLE) || deep > 0.0 || is & IS_WATER != 0
}

/// Grounds of the player's steps since the last log line.
struct Told {
    kinds: [u16; KINDS.len()],
    /// In the order of `Whose`; and by the source of the result, the last one: no result.
    whose: [u16; 4],
    ways: [u16; 4],
    /// Number of matching results of a ray, and number of comparisons.
    same: [u16; 2],
}
static TOLD: Mutex<Told> = Mutex::new(Told::NEW);

impl Told {
    const NEW: Self = Self { kinds: [0; KINDS.len()], whose: [0; 4], ways: [0; 4], same: [0; 2] };

    /// `found`: source, kind, and type of the entity; `ray`: kind according to a ray, if one was cast.
    fn count(&mut self, found: Option<(usize, u32, Whose)>, ray: Option<u32>) {
        self.ways[found.map_or(3, |f| f.0)] += 1;
        if ray.is_some() {
            self.same = [self.same[0] + u16::from(ray == found.map(|f| f.1)), self.same[1] + 1];
        }
        if let Some((_, kind, whose)) = found {
            self.whose[whose as usize] += 1;
            if let Some(n) = self.kinds.get_mut(kind as usize) {
                *n += 1;
            }
        }
    }

    /// The kinds in descending order of their number of steps, followed by special cases.
    fn line(&self) -> Option<String> {
        if self.ways == [0; 4] {
            return None;
        }
        let mut kinds: Vec<(u16, &str)> = self.kinds.iter().zip(KINDS).filter(|(n, _)| **n > 0).map(|(n, k)| (*n, k.0)).collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(k.0));
        let some = |n: u16, what: &str| (n > 0).then(|| format!("{n} {what}"));
        let rest = [
            some(self.whose[Vehicle as usize], "of them on a vehicle"),
            some(self.whose[Person as usize], "on a person"),
            some(self.whose[Thing as usize], "on a thing"),
            some(self.ways[1], "known by the weight on it"),
            some(self.ways[2], "by a ray"),
            some(self.ways[3], "on what is not known"),
            (self.same[1] > 0).then(|| format!("a ray tells the same of {} in {}", self.same[0], self.same[1])),
        ];
        let kinds: Vec<String> = kinds.iter().map(|(n, name)| format!("{name} {n}")).collect();
        let rest: String = rest.into_iter().flatten().map(|r| format!("; {r}")).collect();
        Some(format!("steps: on {}{rest}", if kinds.is_empty() { "nothing known".into() } else { kinds.join(", ") }))
    }
}

/// For the log: the kinds of ground since the last call, with the number of steps on each. None: no steps.
pub(crate) fn line() -> Option<String> {
    std::mem::replace(&mut *TOLD.lock().unwrap_or_else(|e| e.into_inner()), Told::NEW).line()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Mock memory of the title, as far as it is read here: its image, and the blocks to which its pointers lead.
    pub(crate) struct Title {
        image: Vec<u64>,
        lumps: Vec<Vec<u64>>,
        pub player: usize,
        stands: usize,
        steps: usize,
    }

    /// Kinds of its grounds. The first one is what the title uses for unknown ground.
    const LIE: [u32; 6] = [1, 3, 55, 90, 150, 500];
    pub(crate) const WHO: u32 = 7;

    /// Replaces the list of grounds: kind and name of each.
    pub(crate) fn grounds(t: &mut Title, of: &[(u32, &str)]) {
        let (table, list) = (t.lump(0x40), t.lump(0x90 * of.len()));
        (t.at(GROUNDS, table), t.put(table + 0x10, 0xFFFFu16), t.put(table + 0x18, [of.len() as u32, 0x90]), t.put(table + 0x20, list));
        for (i, (kind, name)) in of.iter().enumerate() {
            let text = t.lump(name.len() + 1);
            name.bytes().enumerate().for_each(|(k, b)| t.put(text + k, b));
            (t.put(list + 0x90 * i + CALLED, text), t.put(list + 0x90 * i + 0x40, *kind));
        }
    }

    impl Title {
        pub(crate) fn base(&self) -> usize {
            self.image.as_ptr() as usize
        }

        /// Allocates a block of this size outside the image.
        pub(crate) fn lump(&mut self, bytes: usize) -> usize {
            self.lumps.push(vec![0; bytes.div_ceil(8)]);
            self.lumps.last().unwrap().as_ptr() as usize
        }

        pub(crate) fn put<T>(&self, at: usize, what: T) {
            let holds = |of: &Vec<u64>| (of.as_ptr() as usize..=of.as_ptr() as usize + 8 * of.len() - size_of::<T>()).contains(&at);
            assert!(holds(&self.image) || self.lumps.iter().any(holds), "this is not of its memory: {at:x}");
            // SAFETY: within the memory allocated above.
            unsafe { (at as *mut T).write_unaligned(what) }
        }

        pub(crate) fn at<T>(&self, at: usize, what: T) {
            self.put(self.base() + at, what);
        }

        /// Creates lists of components in the title's format, with `long` bytes for each component.
        pub(crate) fn sorts(&mut self, (like, told): (u32, usize), who: u32, sorts: &[(usize, usize)]) -> Vec<usize> {
            // More than the title has types of components.
            const SORTS: usize = 128;
            assert!(who < 16 && like & 0x1_FFFF == 0 && sorts.iter().all(|s| s.0 < SORTS));
            let (places, lists) = (self.lump(2 * SORTS * 16), self.lump(16 * SORTS));
            (0..SORTS * 16).for_each(|i| self.put(places + 2 * i, u16::MAX));
            (self.at(told, SORTS as u32), self.at(told + 0xC, places), self.at(told + 0x1C, lists));
            sorts.iter().enumerate().map(|(i, (sort, long))| {
                let (list, place) = (self.lump(8 * long), i + 2);
                self.put(places + 2 * (who as usize * SORTS + sort), place as u16);
                self.put(lists + 16 * sort, [list, *long]);
                list + place * long
            }).collect()
        }

        pub(crate) fn new() -> Self {
            let mut t = Self { image: vec![0; 0xABC_0000 / 8], lumps: Vec::new(), player: 0, stands: 0, steps: 0 };
            let (table, grounds) = (t.lump(0x40), t.lump(0x90 * LIE.len()));
            (t.at(GROUNDS, table), t.put(table + 0x10, 0xFFFFu16), t.put(table + 0x18, [LIE.len() as u32, 0x90]), t.put(table + 0x20, grounds));
            LIE.iter().enumerate().for_each(|(i, kind)| t.put(grounds + 0x90 * i + 0x40, *kind));
            let said = [(3, 0x40_00A0), (55, 0x20_2100), (150, 0x600u32)];
            let list = t.lump(16 * said.len());
            for (i, (kind, is)) in said.into_iter().enumerate() {
                let of = t.lump(0x30);
                (t.put(of + 0x28, is), t.put(list + 16 * i, kind as u32), t.put(list + 16 * i + 8, of));
            }
            (t.at(SAID_OF, list), t.at(SAID_OF_MANY, said.len() as u16));
            t.player = t.lump(0x200);
            (t.at(PLAYER, t.player), t.put(t.player + NUMBER, PEOPLE.0 | WHO), t.at(CLOCK, 100_000u32));
            let components = t.sorts(PEOPLE, WHO, &[(STANDS, 0xC00), (STEPS, 0x700)]);
            (t.stands, t.steps) = (components[0], components[1]);
            t
        }

        /// Handle number of the player's ped.
        pub(crate) const ME: u32 = PEOPLE.0 | WHO;

        /// Address of a further component of the player's ped, whose type is stored at `which` in the component table.
        pub(crate) fn history(&mut self, which: usize) -> usize {
            const SORT: usize = 0x31;
            self.at(HANGS + PEDS + which, SORT as u8);
            self.sorts((PEOPLE.0, HANGS + PEDS + 0x14), WHO, &[(SORT, 0x100)])[0]
        }

        /// An entity of this type with a handle number and a position.
        pub(crate) fn entity(&mut self, sort: u8, number: u32, place: [f32; 3]) -> usize {
            let at = self.one(sort);
            (self.put(at + NUMBER, number), self.put(at + 0x70, place));
            at
        }

        /// An entity of the title: 2 a vehicle, 3 a ped, 4 an object.
        fn one(&mut self, sort: u8) -> usize {
            let at = self.lump(0x100);
            self.put(at + 0x30, sort);
            at
        }

        fn feet(&self, went: u32, under: [(usize, usize); 2]) {
            self.put(self.steps + WENT, [0, went]);
            under.into_iter().enumerate().for_each(|(i, (of, ground))| self.put(self.steps + UNDER_LEFT + RIGHT * i, [of, ground]));
        }
    }

    #[test]
    fn the_stairs_flag_and_the_ground_normal_are_read_per_foot() {
        let mut t = Title::new();
        let base = t.base();
        let normal = |t: &Title, right: usize, z: f32| t.put(t.steps + NORMAL_LEFT + RIGHT * right, z);
        t.feet(100_000, [(0, 0x0100_0001), (0, 1)]);
        (normal(&t, 0, 1.0), normal(&t, 1, 0.83));
        assert_eq!([false, true].map(|right| footing_in(base, right)), [Some(Footing { stairs: true, level: 1.0 }), Some(Footing { stairs: false, level: 0.83 })]);
        // Flag set only on the ground under the whole ped.
        t.feet(100_000, [(0, 1), (0, 1)]);
        (t.put(t.stands + ANYTHING, 1u8), t.put(t.stands + UNDER_FEET, 0x0120_0001usize));
        assert_eq!(footing_in(base, true), Some(Footing { stairs: true, level: 0.83 }));
        // Invalid normal, outdated result, no title data.
        normal(&t, 1, f32::NAN);
        assert_eq!(footing_in(base, true), None);
        t.feet(99_000, [(0, 1), (0, 1)]);
        assert_eq!((footing_in(base, false), footing_in(0, false)), (None, None));
        _ = t.one(4);
    }

    /// A ground is identified by the title's name for it.
    #[test]
    fn a_ground_has_a_name() {
        let mut t = Title::new();
        let long = "PHYS_BASKETBALL_HOOP_BACKBOARD_PLASTIC";
        grounds(&mut t, &[(1, "DEFAULT"), (89, "METAL_CHAINLINK"), (89, "METAL_RAILING"), (93, "wood_ok1"), (1, long), (1, ""), (1, "no name"), (1, &"A".repeat(60))]);
        let names: Vec<_> = (0..9).map(|i| called(t.base(), 0x12_0000 | i)).collect();
        let is = |name: &str| Some(name.to_string());
        assert_eq!(names, [is("DEFAULT"), is("METAL_CHAINLINK"), is("METAL_RAILING"), is("WOOD_OK1"), is(long), None, None, is(&"A".repeat(LONGEST)), None]);
        assert_eq!(kind(t.base(), 1).map(known), Some(("metal", Metal)));
        // A ground without a name, and no title data.
        assert_eq!((called(Title::new().base(), 1), called(0, 1)), (None, None));
    }

    #[test]
    fn a_rumble_strip_is_a_ground_with_the_effect_of_ridges() {
        let mut t = Title::new();
        assert_eq!((ridged(t.base(), 1), ridged(0, 1)), (Some(false), None), "there is no list yet");
        grounds(&mut t, &[(3, "ROAD"), (3, "RIDGED"), (90, "COVER"), (55, "GRASS")]);
        let (all, effects) = (peek::<usize>(t.base() + GROUNDS).unwrap(), t.lump(0x24 * 3));
        let list = peek::<usize>(all + 0x20).unwrap();
        // Its table has been allocated with the size of its head only.
        let table = t.lump(0x400);
        (0..8).for_each(|i| t.put(table + 8 * i, peek::<u64>(all + 8 * i).unwrap()));
        (t.at(GROUNDS, table), t.put(table + 0x3A8, effects), t.put(table + 0x3B0, 3u16));
        t.put(effects + 0x24, [0, 0, 1.0f32.to_bits(), 2.0f32.to_bits(), 50.0f32.to_bits(), 100, 0x1E_001E, 0x6432_1E50, 0xFA]);
        t.put(effects + 0x48, [0, 0, 1.0f32.to_bits(), 2.0f32.to_bits(), 40.0f32.to_bits(), 200, 0x32_001E, 0x1E1E_0A50, 0x46]);
        // No effect, the one of the ridges, another one, and a number beyond the list.
        [0xFFFFu32, 1, 2, 7].into_iter().enumerate().for_each(|(i, n)| t.put(list + 0x90 * i + ON_PADS[0], n));
        assert_eq!([0, 0x5_0001, 2, 3, 4].map(|ground| ridged(t.base(), ground)), [Some(false), Some(true), Some(false), Some(false), Some(false)]);
    }

    #[test]
    fn a_rail_is_a_ground_that_the_title_lists_as_one() {
        let mut t = Title::new();
        assert!(!is_rail(t.base(), 0xEE) && !is_rail(0, 0xEE));
        let ids = t.lump(16);
        (t.at(RAILS[0], 2u32), t.at(RAILS[1], ids), t.put(ids, [0xEEu64, 0x120]));
        assert_eq!([0xEE, 0x7_00EE, 0x120, 0xED, 0].map(|ground| is_rail(t.base(), ground)), [true, true, true, false, false]);
    }

    #[test]
    fn sleepers_are_the_wood_that_belongs_to_the_rails() {
        let mut t = Title::new();
        let [wood, metal, gravel] = [93, 89, 35];
        assert_eq!([wood, metal, gravel].map(|kind| known(kind).1), [Wood, Metal, Gravel]);
        grounds(&mut t, &[(1, "DEFAULT"), (wood, "RAILROAD_PLANKS"), (1, "ROAD"), (wood, "WOOD_SOLID"), (gravel, "RAILROAD_BALLAST"), (wood, ""), (metal, "RAILROAD_RAIL"), (metal, "METAL_SOLID")]);
        assert!((0..8).all(|ground| !is_sleeper(t.base(), ground)), "there are no rails");
        let ids = t.lump(8);
        (t.at(RAILS[0], 1u32), t.at(RAILS[1], ids), t.put(ids, 6u64));
        // By the name, or by the place next to the rails.
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7, 0x7_0005].map(|ground| is_sleeper(t.base(), ground)), [false, true, false, false, false, true, false, false, true]);
    }

    #[test]
    fn each_foot_has_a_ground_of_its_own() {
        let mut t = Title::new();
        let (base, car) = (t.base(), t.one(2));
        // Current result of the title: tarmac on the left, the roof of a car on the right. The number also contains
        // flags.
        t.feet(100_000, [(0, 0x12_0000_0001), (car, 3)]);
        let on = |right: bool| by_foot(base, right).map(|(ground, whose)| (known(kind(base, ground).unwrap()), whose));
        assert_eq!([on(false), on(true)], [Some((("tarmac", Stone), Map)), Some((("metal_thin", Metal), Vehicle))]);
        // No ground on the left, and an unknown kind on the right; and unknown ground, as in the air.
        t.feet(100_000, [(0, 0xFFFF), (0, 5)]);
        assert_eq!((by_foot(base, false), kind(base, by_foot(base, true).unwrap().0), kind(base, 6)), (None, None, None));
        t.feet(100_000, [(0, 0), (0, 1)]);
        assert_eq!([false, true].map(|right| kind(base, by_foot(base, right).unwrap().0)), [None, Some(3)]);
        // An outdated result belongs to another position.
        t.feet(99_400, [(0, 1), (0, 1)]);
        assert_eq!(by_foot(base, false), None);
        // Times at which each foot came down.
        (t.put(t.steps + CAME_DOWN, 99_980u32), t.put(t.steps + CAME_DOWN + RIGHT_CAME, 99_600u32));
        assert_eq!((moments(base), came_down()), (Some((100_000, [99_980, 99_600])), None));
    }

    #[test]
    fn otherwise_the_ground_is_what_carries_the_player() {
        let mut t = Title::new();
        let base = t.base();
        assert_eq!(by_weight(base), None, "the player falls");
        // On a crate: the body in slot 9, which has been assigned for the 4th time.
        let (crate_, body, bodies, list) = (t.one(4), t.lump(0x160), t.lump(0x30), t.lump(16 * 16));
        (t.at(BODIES, bodies), t.put(bodies + 0x28, list), t.put(list + 16 * 9, [body, 4]), t.put(body + 0x154, 1u8), t.put(body + 0x48, crate_));
        (t.put(t.stands + ANYTHING, 1u8), t.put(t.stands + UNDER_FEET, [2, 9 | 4 << 16 | 0xFFFF_usize << 32]));
        assert_eq!(by_weight(base), Some((2, Thing)));
        // The crate has been removed, and its slot has been assigned again.
        t.put(list + 16 * 9 + 8, 5u16);
        assert_eq!(by_weight(base), Some((2, Map)));
    }

    /// Invalid numbers and pointers are not followed.
    #[test]
    fn invalid_numbers_and_pointers_are_not_followed() {
        let t = Title::new();
        let base = t.base();
        t.feet(100_000, [(0, 1), (0, 1)]);
        t.put(t.stands + ANYTHING, 1u8);
        let known = |t: &Title| (by_foot(t.base(), false).is_some(), by_weight(t.base()).is_some());
        assert_eq!(known(&t), (true, true));
        for number in [0, WHO, 0x4_0000 | WHO, PEOPLE.0 | (WHO + 1), PEOPLE.0 | 0x1_FFFF] {
            t.put(t.player + NUMBER, number);
            assert_eq!(known(&t), (false, false), "{number:x}");
        }
        t.put(t.player + NUMBER, PEOPLE.0 | WHO);
        for at in [PLAYER, PEOPLE.1 + 0xC, PEOPLE.1 + 0x1C] {
            let was = peek::<usize>(base + at).unwrap();
            for wrong in [0, 0x10, usize::MAX - 3, 0x7FFF_FFFF_0000] {
                t.at(at, wrong);
                assert_eq!(known(&t), (false, false), "{at:x} {wrong:x}");
            }
            t.at(at, was);
        }
        assert_eq!(known(&t), (true, true));
        t.at(GROUNDS, 0x7FFF_FFFF_0000usize);
        assert_eq!((kind(base, 1), said_of(base, 3), said_of(base, 4)), (None, 0x40_00A0, 0));
        t.at(SAID_OF, 8usize);
        assert_eq!((said_of(base, 3), by_foot(0, true), kind(0, 0), owner(0, 9)), (0, None, None, None));
    }

    /// A car with this number of wheels, and the addresses of its wheels.
    fn car(t: &mut Title, many: usize) -> (usize, Vec<usize>) {
        let car = t.lump(0x200);
        t.put(car + NUMBER, VEHICLES.0 | 3);
        let has = t.sorts(VEHICLES, 3, &[(WHEELS, 0x100)])[0];
        let (list, made) = (t.lump(8 * many), t.lump(0x80));
        (t.put(has + COUNT, many as u32), t.put(has + COUNT + 4, list), t.put(made + STOP, 0.2f32));
        let wheels: Vec<usize> = (0..many).map(|i| {
            let at = t.lump(0x1400);
            let place = [if i % 2 == 0 { -0.8f32 } else { 0.8 }, if i < 2 { 1.4 } else { -1.3 }, -0.3];
            (t.put(list + 8 * i, at), t.put(at + SITS, place), t.put(at + MADE, made));
            at
        }).collect();
        (car, wheels)
    }

    /// A wheel by its index: read alone and together with the others, the result is the same.
    fn wheel(base: usize, car: usize, i: usize) -> Option<Wheel> {
        let one = super::wheel(base, car, i);
        assert_eq!(wheels(base, car).get(i).copied().flatten(), one);
        one
    }

    /// Sets the contact of a wheel: entity, ground, compression of the spring; and its slip: current, at the best grip,
    /// at complete sliding; and its speed.
    fn stands(t: &Title, at: usize, (of, ground): (usize, u32), squeezed: f32, slides: [[f32; 2]; 4]) {
        (t.put(at + 0x84, squeezed), t.put(at + 0xA0, 7u32), t.put(at + 0xB0, [10.0f32, 20.0, 3.0]), t.put(at + 0x110, of), t.put(at + 0x128, u64::from(ground)));
        slides.iter().enumerate().for_each(|(i, s)| t.put(at + SLIDES + 16 * i, *s));
    }

    #[test]
    fn a_wheel_is_read_as_the_title_has_it() {
        let mut t = Title::new();
        let (base, ferry) = (t.base(), t.one(2));
        let (car, wheels) = car(&mut t, 4);
        // The left front wheel rolls in tall grass and sinks in slightly; the right front wheel spins on the deck of a
        // ferry.
        stands(&t, wheels[0], (0, 2), 0.05, [[0.01, -0.03], [0.1, 0.1], [0.5, 0.5], [0.2, 20.0]]);
        t.put(wheels[0] + 0x137C, 0.04f32);
        (t.put(wheels[0] + STEERED, 0.5f32), t.put(wheels[3] + STEERED, f32::NAN));
        stands(&t, wheels[1], (ferry, 3), 0.2, [[0.0, 3.0], [0.0, 0.1], [0.0, 0.5], [0.0, 2.0]]);
        let left = wheel(base, car, 0).unwrap();
        assert_eq!((left.place, left.touching, left.ground, left.whose, left.wet), ([-0.8, 1.4, -0.3], true, Grass, Map, false));
        assert_eq!((left.at, wheel(base, car, 3).map(|w| (w.at, w.touching))), ([10.0, 20.0, 3.0], Some(([0.0; 3], false))));
        assert_eq!((left.kind, left.sinks, left.slip, left.pace, left.squeezed, left.stop), (55, 0.04, [0.01, -0.03], [0.2, 20.0], 0.05, 0.2));
        assert!((left.slides - 0.2236).abs() < 1e-3, "{}", left.slides);
        // Steered to the left; and an invalid angle.
        assert_eq!([0, 1, 3].map(|i| wheel(base, car, i).map(|w| w.steered)), [Some(-0.5), Some(0.0), Some(0.0)]);
        let right = wheel(base, car, 1).unwrap();
        assert_eq!((right.ground, right.whose, right.slip[1], right.squeezed), (Metal, Vehicle, 3.0, right.stop));
        assert!((right.slides - 11.875).abs() < 1e-3, "{}", right.slides);
        // The others are in the air: they have a speed and outdated data, but no contact.
        t.put(wheels[2] + SLIDES, [[0.0f32, 9.0, 0.0, 0.0], [0.0, 0.1, 0.0, 0.0], [0.0, 0.5, 0.0, 0.0], [0.0, 20.0, 0.0, 0.0]]);
        t.put(wheels[2] + 0x137C, 0.3f32);
        let hangs = wheel(base, car, 2).unwrap();
        assert_eq!((hangs.touching, hangs.slip, hangs.slides, hangs.squeezed, hangs.sinks, hangs.pace), (false, [0.0; 2], 0.0, 0.0, 0.0, [0.0, 20.0]));
        assert_eq!((wheel(base, car, 4), under_wheel(0, 0), under_wheels(0)), (None, None, [None; 4]));
    }

    /// The previous simulation step is read together with the current one.
    #[test]
    fn a_wheel_has_its_step_before_beside_it() {
        let mut t = Title::new();
        let base = t.base();
        let (car, wheels) = car(&mut t, 2);
        for &at in &wheels {
            stands(&t, at, (0, 1), 0.05, [[0.0; 2], [0.1; 2], [0.5; 2], [0.0, 20.0]]);
            (t.put(at + 0x204, 0.03f32), t.put(at + 0x220, 7u32), t.put(at + 0x2A8, 3u64), t.put(at + HEADS, [0.6f32, 0.8]));
        }
        let steps = |t: &Title| by_steps(t.base(), car).map(|w| w.map(|w| w.1));
        let is = Steps { was: Some(0.03), grounds: [1, 3], heads: [0.6, 0.8] };
        assert_eq!(steps(&t), [Some(is), Some(is), None, None]);
        assert_eq!(by_steps(base, car).map(|w| w.map(|w| w.0)), super::wheels(base, car), "and beside it is the wheel as it is alone");
        // No contact in the previous step; and an invalid value.
        (t.put(wheels[0] + 0x220, 0u32), t.put(wheels[1] + 0x204, f32::NAN));
        assert_eq!(steps(&t).map(|s| s.map(|s| s.was)), [Some(None), Some(None), None, None]);
    }

    /// The forces are read together with the state: slip relative to the best grip, forces, and torques.
    #[test]
    fn a_wheel_at_work_is_read_as_the_title_has_it() {
        let mut t = Title::new();
        let base = t.base();
        let (car, wheels) = car(&mut t, 4);
        let works = |t: &Title, i: usize| at_work::<6>(t.base(), car)[i].map(|w| w.1);
        for (i, &at) in wheels.iter().enumerate() {
            // Braked, with slight sideways slip: half of the best slip longitudinally, a tenth of it sideways.
            stands(&t, at, (0, 1), 0.05, [[0.02, -0.06], [0.2, 0.12], [0.6, 0.5], [0.0, 20.0]]);
            GRIPS.iter().zip([0.8f32, 0.5, 1.5]).for_each(|(&to, grip)| t.put(at + to, grip));
            (t.put(at + PUSHES, [150.0f32, -2900.0]), t.put(at + WEIGHT, 4000.0f32 + i as f32), t.put(at + HIGH, 0.33f32));
            let turning = t.lump(0x80);
            (t.put(at + TURNING, turning), t.put(turning + 0x0C, [-60.0f32, -1300.0]), t.put(turning + EASED, u32::from(i == 3)));
            // Tyre type: the last wheel has none, the third one has an individual value.
            let (tyre, better) = (t.lump(0x40), t.lump(8));
            (t.put(tyre + STICKS, [1.6f32, 1.1, 0.9]), t.put(better, 2.0f32));
            (t.put(at + TYRE, if i == 3 { 0 } else { tyre }), t.put(at + BETTER, if i == 2 { better } else { 0 }));
        }
        let one = works(&t, 0).unwrap();
        assert!((one.slips[0] - 0.1).abs() < 1e-5 && (one.slips[1] + 0.5).abs() < 1e-5 && (one.slip() - 0.26f32.sqrt()).abs() < 1e-5, "{one:?}");
        assert_eq!((one.pushes, one.driven, one.braked, one.eased, one.load, one.high), ([150.0, -2900.0], -60.0, 1300.0, false, 4000.0, 0.33));
        assert!((one.grip - 0.6).abs() < 1e-6 && works(&t, 3).is_some_and(|w| w.eased && w.load == 4003.0));
        let table = [0, 2, 3].map(|i| works(&t, i).unwrap().table);
        assert!((table[0] - 1.44).abs() < 1e-5 && (table[1] - 1.8).abs() < 1e-5 && table[2] == 0.0, "{table:?}");
        // The state of the wheel is the same as when read alone.
        assert_eq!(at_work::<4>(base, car).map(|w| w.map(|w| w.0)), super::wheels(base, car));
        assert!(works(&t, 4).is_none());
        // Invalid values.
        for (at, wrong) in [(WEIGHT, f32::NAN), (WEIGHT, -5.0), (GRIPS[0], 1e9), (BEST, f32::NAN), (PUSHES, f32::INFINITY), (HIGH, 0.0)] {
            let was = peek::<f32>(wheels[1] + at).unwrap();
            t.put(wheels[1] + at, wrong);
            assert_eq!(works(&t, 1), None, "{at:x} {wrong}");
            t.put(wheels[1] + at, was);
        }
        t.put(wheels[2] + TURNING, 0usize);
        assert!(works(&t, 2).is_none() && works(&t, 1).is_some());
    }

    #[test]
    fn what_is_no_wheel_is_none() {
        let mut t = Title::new();
        let base = t.base();
        let (car, wheels) = car(&mut t, 2);
        let on_tarmac = |t: &Title| stands(t, wheels[0], (0, 1), 0.05, [[0.0; 2], [0.1; 2], [0.5; 2], [0.0, 20.0]]);
        on_tarmac(&t);
        assert_eq!(wheel(base, car, 0).map(|w| w.ground), Some(Stone));
        // Invalid values.
        for (at, wrong) in [(0x84, f32::NAN), (0x84, 40.0), (SITS, 900.0), (SITS + 4, f32::INFINITY), (SLIDES, f32::NAN), (SLIDES + 0x34, 1e9)] {
            let was = peek::<f32>(wheels[0] + at).unwrap();
            t.put(wheels[0] + at, wrong);
            assert_eq!(wheel(base, car, 0), None, "{at:x} {wrong}");
            t.put(wheels[0] + at, was);
        }
        // Invalid pointers; a ped instead of a vehicle; and an invalid number of wheels.
        let made = peek::<usize>(wheels[0] + MADE).unwrap();
        for wrong in [0, 0x7FFF_FFFF_0000usize, usize::MAX] {
            t.put(wheels[0] + MADE, wrong);
            assert_eq!((wheel(base, car, 0), wheel(base, wrong, 0)), (None, None), "{wrong:x}");
        }
        t.put(wheels[0] + MADE, made);
        assert!(wheel(base, car, 0).is_some());
        t.put(car + NUMBER, PEOPLE.0 | 3);
        assert_eq!(wheel(base, car, 0), None);
        t.put(car + NUMBER, VEHICLES.0 | 3);
        let has = part(base, VEHICLES, VEHICLES.0 | 3, WHEELS).unwrap();
        t.put(has + COUNT, 100u32);
        assert_eq!(wheel(base, car, 0), None);
    }

    #[test]
    fn a_wheel_is_wet_by_any_of_three() {
        let mut t = Title::new();
        let base = t.base();
        let (car, wheels) = car(&mut t, 1);
        let on = |ground: u32, water: f32, puddles: bool| {
            stands(&t, wheels[0], (0, ground), 0.05, [[0.0; 2], [0.1; 2], [0.5; 2], [0.0, 20.0]]);
            t.put(wheels[0] + 0x13D8, water);
            // The map of the puddles is around the player and completely wet.
            (t.at(PUDDLES, u8::from(puddles)), t.at(MIDDLE, [0.0f32, 0.0]), t.at(WIDE, [64.0f32, 64.0]), t.at(CELLS, [255u8; SIDE * SIDE]));
            wheel(base, car, 0).unwrap().wet
        };
        assert_eq!([on(1, 0.0, false), on(1, 0.0, true), on(1, 0.1, false), on(4, 0.0, false), on(1, f32::NAN, false)], [false, true, true, true, false]);
    }

    /// This runs every frame in the title's script thread: data that the wheels have in common are read once.
    #[test]
    fn four_wheels_take_few_reads() {
        let mut t = Title::new();
        let (base, ferry) = (t.base(), t.one(2));
        let (car, wheels) = car(&mut t, 4);
        (t.at(PUDDLES, 1u8), t.at(MIDDLE, [0.0f32, 0.0]), t.at(WIDE, [64.0f32, 64.0]));
        let reads = |grounds: [(usize, u32); 4]| {
            wheels.iter().zip(grounds).for_each(|(&w, on)| stands(&t, w, on, 0.05, [[0.0; 2], [0.1; 2], [0.5; 2], [0.0, 20.0]]));
            let before = crate::cost::CHECKS.load(Relaxed);
            let all = super::wheels(base, car);
            assert!(all.iter().flatten().filter(|w| w.touching && !w.wet).count() == 4, "{all:?}");
            crate::cost::CHECKS.load(Relaxed) - before
        };
        // Four reads for the list, one for the addresses, one per wheel, one for the springs, three for the ground, one
        // for the puddles.
        assert_eq!((reads([(0, 1); 4]), reads([(ferry, 3), (0, 1), (ferry, 3), (0, 1)])), (15, 25));
    }

    /// As in the title's own function: up to 1 the used share of the grip, above that the progress towards complete
    /// sliding.
    #[test]
    fn a_slide_is_measured_as_the_title_does() {
        let of = |now: f32| slides([0.0, now], [0.0, 0.1], [0.0, 0.5]);
        for (now, is) in [(0.0, 0.0), (0.05, 0.5), (0.1, 1.0), (0.2, 1.375), (0.5, 2.5), (-0.5, 2.5)] {
            assert!((of(now) - is).abs() < 1e-5, "{now}: {}", of(now));
        }
        assert_eq!((slides([0.0; 2], [0.0; 2], [0.0; 2]), slides([0.0, 0.3], [0.0, 0.1], [0.0, 0.1])), (0.0, 2.5));
    }

    /// Each step uses the best available source: the ground under the foot, the ground that supports the player, or a
    /// ray. The source is logged.
    #[test]
    fn a_foot_comes_down_on_what_is_best_known() {
        let mut t = Title::new();
        let (base, boat) = (t.base(), t.one(2));
        // A ray hits the title's ground no. 2, and the player is not in water.
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            0x5CE1_AA79_C886_F927 => Some([9, 0]),
            0xCB8B_C037_6085_ADD5 => {
                // SAFETY: writes to the caller's buffers, as the title does.
                unsafe { ((cells[1] as *mut u32).write(1), (cells[3] as *mut [u32; 4]).write([0, 0, 0, 2])) };
                Some([2, 0])
            }
            _ => Some([0; 2]),
        }));
        let foot = |right: bool| comes_down(base, &api, [7, 1], right, [1.0, 2.0, 3.0]);
        let _ = line();
        t.feet(100_000, [(0, 0), (0, 0)]);
        assert_eq!([foot(false), foot(true)], [(false, Grass); 2], "in the air, by a ray");
        (t.put(t.stands + ANYTHING, 1u8), t.put(t.stands + UNDER_FEET, 1usize), t.feet(99_000, [(0, 0), (0, 0)]));
        assert_eq!(foot(false), (false, Stone), "by the weight on it");
        t.feet(100_000, [(boat, 3), (0, 4)]);
        assert_eq!([foot(false), foot(true), foot(false)], [(false, Metal), (true, Stone), (false, Metal)], "and into water by what it says of its kind");
        assert_eq!(line().unwrap(), "steps: on grass 2, metal_thin 2, tarmac 1, liquid_water 1; 2 of them on a vehicle; 1 known by the weight on it; 2 by a ray");
        assert_eq!(line(), None, "told once");
        // No ground at all: treated as stone.
        let none = crate::vh::fake::game(Box::new(|_, _| Some([0; 2])));
        assert_eq!(comes_down(0, &none, [7, 1], true, [1.0, 2.0, 3.0]), (false, Stone));
        assert_eq!(line().unwrap(), "steps: on nothing known; 1 on what is not known");
        assert_eq!(step(&none, [0; 2], true, [1.0, 2.0, 3.0]), (false, Stone));
    }

    /// The kinds in `SHEETS` occur in the title's data at run time, except two that are only named in its code.
    #[test]
    fn every_kind_of_sheet_metal_is_a_known_kind() {
        assert!(SHEETS.iter().all(|name| KINDS.iter().filter(|k| k.0 == *name).count() == 1));
        assert!(!booms(0), "nothing is known of any number here");
    }

    #[test]
    fn the_kinds_follow_from_their_numbers() {
        let seen = [
            (2, "concrete", Stone), (3, "tarmac", Stone), (4, "stone", Stone), (0x1F, "gravel_dirt", Gravel), (0x26, "dirt_dry", Earth),
            (0x28, "dirt_grass", Earth), (0x2A, "dirt_soil", Earth), (0x2E, "mud_deep", Mud), (0x37, "grass", Grass), (0x3F, "bushes_dense", Grass),
            (0x96, "liquid_water", Stone), (0xB1, "ped_armour_medium", Cloth),
        ];
        assert!(seen.iter().all(|&(n, name, feels)| known(n) == (name, feels)), "{:?}", seen.map(|s| known(s.0)));
        assert_eq!((known(178), known(u32::MAX)), (("unknown", Stone), ("unknown", Stone)));
        for ground in [Stone, Wood, Metal, Grass, Earth, Sand, Gravel, Mud, Cloth, Ice] {
            assert!(KINDS.iter().any(|k| k.1 == ground), "{ground:?}");
        }
        let names: std::collections::HashSet<_> = KINDS.iter().map(|k| k.0).collect();
        assert_eq!(names.len(), KINDS.len());
    }

    #[test]
    fn a_puddle_is_where_the_map_has_it() {
        // One wet cell: the 10th from the west, the 5th from the north. The map is 64 m wide, with its centre at (100,
        // 200).
        let cell = |i: usize| (i < SIDE * SIDE).then(|| if i == 10 + SIDE * 5 { 255 } else { 0 });
        let of = |x: f32, y: f32| on_map([x, y], [100.0, 200.0], [64.0, 64.0], cell);
        assert_eq!(of(68.0 + 10.5, 232.0 - 5.5), Some(1.0));
        assert_eq!(of(68.0 + 11.0, 232.0 - 5.5), Some(0.5));
        assert_eq!(of(68.0 + 12.5, 232.0 - 5.5), Some(0.0));
        assert_eq!((of(67.0, 200.0), of(100.0, 233.0), of(f32::NAN, 200.0)), (None, None, None));
        assert_eq!((of(68.0, 231.99), of(131.99, 168.01)), (Some(0.0), Some(0.0)), "to its very edges");
    }

    #[test]
    fn water_is_told_by_any_of_three() {
        assert!(!is_wet(None, 0.0, 0) && !is_wet(Some(0.5), 0.0, 0x800) && !is_wet(None, f32::NAN, 0));
        assert!(is_wet(Some(0.7), 0.0, 0) && is_wet(None, 0.02, 0) && is_wet(None, 0.0, 0x200));
    }
}
