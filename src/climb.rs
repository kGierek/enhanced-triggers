//! Detection of hand and foot contacts while the player climbs a fence, a ladder, a wall, a roof or a vehicle. The
//! title's own haptic voices contain only a clothing sound at the start of a climb, which carries no information about
//! the surface. The hands and feet are therefore tracked per frame from the script while a climb is active, in the same
//! way as steps.rs tracks the feet while walking: a limb that moved fast and then rests in world space has made
//! contact.
//!
//! Getting out of the water onto a boat is a task of its own, for which the title does not report a climb. It is recognized
//! by a hand that takes hold of a vehicle or an object high above the body while the player swims ([`Boards`]). From then
//! on it is tracked like a climb, relative to the boat, which moves up and down with the waves, until the player stands.
//!
//! The surface is determined by a ray of the title and by the name that the title has for the ground at the hit. The
//! haptic output is generated in haptics/climb.rs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::time::Instant;

use crate::ammo::PLAYER_PED_ID;
use crate::cover::{Met, met, met_entity};
use crate::haptics::climb::{Does, Does::*, Hold, On, On::*, holds, watched};
use crate::haptics::feet::Ground;
use crate::haptics::measure;
use crate::vh::Api;

type Place = [f32; 3];

/// IS_PED_CLIMBING, IS_PED_VAULTING (set from the first frame of the task, before the player leaves the ground),
/// _IS_PED_CLIMBING_LADDER: (ped) -> bool.
const SAYS: [u64; 3] = [0xB740_19DC_AC17_34B0, 0x0A8C_F4A1_EE83_8F2E, 0x4972_AD4A_A69B_CBDB];
/// GET_ENTITY_COORDS, GET_PED_BONE_INDEX, GET_PED_BONE_COORDS, GET_FRAME_TIME (as in steps.rs),
/// GET_ENTITY_FORWARD_VECTOR.
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const FRAME_TIME: u64 = 0xEB31_C3C7_A18D_FDD6;
const FORWARD: u64 = 0xA44F_6468_DBED_263F;
/// IS_PED_SWIMMING (ped) -> bool; GET_OFFSET_FROM_ENTITY_GIVEN_WORLD_COORDS (entity, position) -> offset to the right, forward and
/// up (m).
const SWIMS: u64 = 0xED6A_4B3D_621C_D89C;
const SEEN_FROM: u64 = 0xD365_1963_B683_94E5;
/// Left hand, right hand, left foot, right foot.
const LIMBS: usize = 4;
const BONES: [u64; LIMBS] = [34606, 22798, 45454, 33646];
const DOES: [Does; LIMBS] = [LeftHand, RightHand, LeftFoot, RightFoot];

/// Minimum time over which a speed is measured (s), and number of positions kept per limb: sufficient for that time at
/// 240 frames per second.
const SPAN: f64 = 0.016;
const PAST: usize = 6;
/// A limb is at rest below this speed (m/s), or when its speed was at least `QUICK` one measurement earlier and has
/// dropped to the share `STOPS` of that. The second condition avoids one frame of delay at 30 frames per second.
const RESTS: f32 = 0.35;
const QUICK: f32 = 1.1;
const STOPS: f32 = 0.42;
/// Minimum distance (m) and minimum peak speed (m/s) of the movement before a contact. Smaller movements are shifts of
/// an existing hold.
const FAR: f32 = 0.10;
const FAST: f32 = 0.7;
/// Speed above `FAST` (m/s) at which a hand and a foot contact reach full strength.
const HARD: [f32; 2] = [5.0, 3.5];
/// Height of a hand above the centre of the body (m): up to the first value it only supports the player, as on a low
/// fence, from the second one on it carries the player's weight. Share of this in the strength of a hand contact; the
/// speed determines the rest.
const HANGS: [f32; 2] = [0.10, 0.45];
const CARRIES: f32 = 0.65;
/// Out of a jump, a hand may take hold before the title reports the climb: a hand above the second height that is at
/// rest within this time after the start of the climb (s) counts as a contact.
const AT_ONCE: f64 = 0.15;
/// Speeds above this value (m/s) are teleports; the state of the limb is reset.
const TAKEN: f32 = 25.0;
/// A limb has left its hold beyond the first distance (m) if it is also faster than `LEAVES` (m/s), and beyond the
/// second distance in any case.
const OFF: [f32; 2] = [0.07, 0.15];
const LEAVES: f32 = 0.5;
/// After a check without a result, a limb is checked again only at this distance from the previous position (m).
const ELSEWHERE: f32 = 0.05;
/// Minimum time between two contacts of the same limb (s); time after a hand contact during which a foot contact is
/// suppressed; and the same for any two contacts on a ladder, where a hand and a foot take one rung each at the same
/// time.
const AGAIN: f64 = 0.18;
const BESIDE: f64 = 0.05;
const RUNG: f64 = 0.11;

/// Range of the contact check relative to the bone (m): start of the ray behind it and end ahead of it for hands and
/// feet, start above and end below it for the vertical ray. A hand on top of a fence is above its edge; a second
/// horizontal ray is cast lower by `LOWER`.
const BACK: f32 = 0.30;
const REACH: [f32; 2] = [0.24, 0.32];
const UPON: [f32; 2] = [0.15, 0.20];
const LOWER: f32 = 0.24;
/// Range (m) and interval (s) of the search for the climbed surface at the start of a climb.
const AHEAD: f32 = 1.6;
const EVERY: f64 = 0.08;
/// Fall speed (m/s) from which the player counts as having let go, and time after the end of the title's climbing state
/// during which this is still checked (s).
const FALLS: f32 = 1.1;
const AFTER: f64 = 0.8;
/// Downward speed of the body (m/s) from which on the player drops to the ground, and time after that during which the contact of
/// a foot belongs to the landing (s), which has an effect of its own.
const DROPS: f32 = 2.6;
const DROPPED: f64 = 0.55;
/// Time after the last swimming within which a hand can take hold of a boat, time for which a boat that was found ahead counts
/// as near, and the longest time from the first hold until the player stands (s).
const OUT: f64 = 1.0;
const NEAR: f64 = 1.5;
const BOARDING: f64 = 3.5;
/// Heights above the centre of the body at which a boat is searched for (m), one after the other.
const HULLS: [f32; 3] = [0.6, 0.0, 0.3];
/// The player stands on deck once both feet have made contact, or one of them did this long ago (s): minimum height of the body
/// above both feet, maximum height difference between the feet, and maximum height of the hands above the body (m).
const STANDS_FOR: f64 = 0.6;
const UPRIGHT: [f32; 3] = [0.75, 0.15, 0.10];
/// A gap in the title's climbing state longer than this (s) separates two climbs.
const ANOTHER: f64 = 0.15;
/// Maximum number of log lines per session in diagnostic builds: single contacts, and frame-by-frame records of a climb.
const LINES: u32 = 240;
const COURSES: u32 = 14;

/// Climbing state while it is polled every frame: 0 unknown, 1 not climbing, 2 climbing.
static NOW: AtomicU8 = AtomicU8::new(0);

/// Whether the player is climbing in the current frame. None: not polled.
pub(crate) fn now() -> Option<bool> {
    match NOW.load(Relaxed) {
        0 => None,
        is => Some(is == 2),
    }
}

fn less(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn far(a: Place, b: Place) -> f32 {
    let [x, y, z] = less(a, b);
    x.hypot(y).hypot(z)
}

/// Time (s), position, and speed since the previous measurement (m/s).
#[derive(Clone, Copy)]
struct Look {
    at: f64,
    place: Place,
    fast: f32,
}

/// State of one hand or foot. Independent of the game.
#[derive(Clone, Copy)]
struct Limb {
    /// Newest first.
    looks: [Option<Look>; PAST],
    /// Position of the current hold.
    holds: Option<Place>,
    /// Since the last hold was left: distance covered (m) and peak speed (m/s).
    gone: f32,
    fast: f32,
    /// Time of the last contact (s), and position of the last check without a result.
    held: f64,
    nothing: Option<Place>,
}

impl Limb {
    const NEW: Self = Self { looks: [None; PAST], holds: None, gone: 0.0, fast: 0.0, held: -9.0, nothing: None };

    /// Processes one frame. Returns the distance covered and the peak speed if the limb has come to rest.
    fn step(&mut self, now: f64, place: Place) -> Option<[f32; 2]> {
        let last = self.looks[0];
        let was = self.looks.iter().flatten().find(|l| now - l.at >= SPAN - 1e-4).copied();
        let fast = was.map_or(0.0, |w| far(place, w.place) / (now - w.at) as f32);
        self.looks.rotate_right(1);
        self.looks[0] = Some(Look { at: now, place, fast });
        if fast > TAKEN {
            *self = Self { looks: [self.looks[0].map(|l| Look { fast: 0.0, ..l }), None, None, None, None, None], ..Self::NEW };
            return None;
        }
        if let Some(there) = self.holds {
            let off = far(place, there);
            if off > OFF[1] || off > OFF[0] && fast > LEAVES {
                (self.holds, self.gone, self.fast, self.nothing) = (None, off, fast, None);
            }
            return None;
        }
        self.gone += last.map_or(0.0, |l| far(place, l.place));
        self.fast = self.fast.max(fast);
        let before = was?.fast;
        let rests = fast < RESTS || before > QUICK && fast < STOPS * before;
        let new = self.nothing.is_none_or(|there| far(there, place) > ELSEWHERE);
        (rests && new && self.gone >= FAR && self.fast >= FAST && now - self.held >= AGAIN).then_some([self.gone, self.fast])
    }

    /// Whether the limb has been at rest since the first measurement.
    fn rests(&self) -> bool {
        self.holds.is_none() && self.held < 0.0 && self.gone < FAR && self.looks[1].is_some() && self.looks[0].is_some_and(|l| l.fast < RESTS)
    }

    fn gets(&mut self, now: f64, place: Place) {
        (self.holds, self.held, self.gone, self.fast, self.nothing) = (Some(place), now, 0.0, 0.0, None);
    }
}

/// The climbed surface, approximated by an unbounded vertical plane: a point on it, and its horizontal normal, which
/// points towards the player at the start of the climb.
#[derive(Clone, Copy)]
struct Face {
    at: Place,
    looks: [f32; 2],
    on: On,
}

impl Face {
    /// None: the surface is horizontal.
    fn of(met: &Met, on: On, from: Place) -> Option<Self> {
        let [x, y, z] = met.faces;
        let wide = x.hypot(y);
        // Orients the normal towards the player; the title may return either side.
        let way = ((from[0] - met.at[0]) * x + (from[1] - met.at[1]) * y).signum() / wide;
        (wide > 0.5 && z.abs() < 0.8).then_some(Self { at: met.at, looks: [x * way, y * way], on })
    }

    /// Signed distance of a position from the plane (m), negative behind it.
    fn before(&self, place: Place) -> f32 {
        (place[0] - self.at[0]) * self.looks[0] + (place[1] - self.at[1]) * self.looks[1]
    }
}

/// One climb.
struct Climb {
    /// Start of the climb, and the last frame in which the title reported it (s).
    began: f64,
    said: f64,
    limbs: [Limb; LIMBS],
    body: Option<Place>,
    face: Option<Face>,
    /// Time of the next search for the surface (s).
    next: f64,
    /// Height of the highest hold; times at which the player crossed the top and let go.
    top: f32,
    over: Option<f64>,
    free: Option<f64>,
    /// Time of the last hand contact, and of the last contact of any limb (s).
    hand: f64,
    any: f64,
    /// When the body last moved down as fast as in a fall (s).
    drops: f64,
    /// For the log: contacts per limb; checks without a result, and suppressed contacts; the frame-by-frame record.
    held: [u32; LIMBS],
    not: [u32; 2],
    course: String,
}

/// Out of the water onto a boat or another object.
struct Boards {
    /// When the player last swam, and time of the next search (s); and the number of searches.
    swam: f64,
    next: f64,
    searches: usize,
    /// The object ahead, and when it was last found (s).
    thing: Option<([u64; 2], f64)>,
    /// When the first hand took hold of it (s).
    holds: Option<f64>,
}

impl Boards {
    const NEW: Self = Self { swam: -9.0, next: 0.0, searches: 0, thing: None, holds: None };

    /// Processes one frame. `climbs`: the title reports a climb; `body` and `ahead`: position and direction of the player. Returns
    /// the object to which the limbs are related while the player can get onto it or does so.
    fn step(&mut self, api: &Api, who: [u64; 2], now: f64, climbs: bool, seen: impl FnOnce() -> Option<(Place, [f32; 2])>) -> Option<[u64; 2]> {
        if api.has(SWIMS) && api.has(SEEN_FROM) && api.ask(SWIMS, &who)[0] & 0xFF != 0 {
            self.swam = now;
        }
        let over = self.holds.map_or(now - self.swam > OUT, |holds| now - holds > BOARDING);
        if climbs || over {
            (self.thing, self.holds) = (None, None);
            return None;
        }
        if self.holds.is_none() && now >= self.next && let Some((body, [x, y])) = seen() {
            self.next = now + EVERY;
            let from = [body[0], body[1], body[2] + HULLS[self.searches % HULLS.len()]];
            self.searches += 1;
            let there = met_entity(api, from, [from[0] + AHEAD * x, from[1] + AHEAD * y, from[2]], who);
            if let Some((_, thing)) = there.filter(|(_, thing)| *thing != [0; 2]) {
                self.thing = Some((thing, now));
            }
        }
        self.thing.filter(|(_, at)| self.holds.is_some() || now - at < NEAR).map(|t| t.0)
    }
}

struct Watch {
    who: [u64; 2],
    has: [bool; LIMBS],
    clock: Option<Instant>,
    /// Game time (s).
    now: f64,
    climb: Option<Climb>,
    boards: Boards,
    /// The object to which the positions of the limbs in `climb` are related.
    thing: Option<[u64; 2]>,
    /// Result for the last ground that was looked up: number, category, name for the log.
    known: Option<(u32, On, String)>,
    lines: u32,
    courses: u32,
}

/// Category of a surface, by the title's name for the ground if that is specific, otherwise by its kind and its
/// category under a foot.
fn on(called: &str, kind: &str, feels: Ground, ladder: bool) -> On {
    const MESH: [&str; 7] = ["CHAINLINK", "CHAIN", "MESH", "WIRE", "NETTING", "LATTICE", "FENCE"];
    const BARS: [&str; 15] = ["RAILING", "RAIL", "REBAR", "GRATING", "GRATE", "GRILL", "GRILLE", "PIPE", "POLE", "BAR", "BARS", "LADDER", "SCAFFOLD", "GIRDER", "SOLID"];
    let has = |words: &[&str]| called.split('_').any(|word| words.contains(&word));
    match feels {
        Ground::Wood => Wood,
        // Glass belongs to the metal category under a foot.
        Ground::Metal if kind.contains("glass") => Wall,
        Ground::Metal if kind == "electric_fence" || has(&MESH) => Mesh,
        Ground::Metal if !ladder && !has(&BARS) && crate::ground::is_sheet(kind) => Tin,
        Ground::Metal => Bar,
        // The rungs are thin; the ray has hit the wall behind the ladder.
        _ if ladder => Bar,
        Ground::Stone | Ground::Ice => Wall,
        _ => Soft,
    }
}

impl Watch {
    const NEW: Self = Self { who: [0; 2], has: [false; LIMBS], clock: None, now: 0.0, climb: None, boards: Boards::NEW, thing: None, known: None, lines: 0, courses: 0 };

    /// Climbing is not tracked.
    fn rest(&mut self) -> Option<bool> {
        (self.climb, self.clock, self.boards, self.thing) = (None, None, Boards::NEW, None);
        None
    }

    /// Processes one frame and passes each contact to `tell`. Returns whether the player is climbing. None: the hand
    /// bones are not available.
    fn look(&mut self, api: &Api, base: usize, tell: &mut dyn FnMut(Hold)) -> Option<bool> {
        let who = api.ask(PLAYER_PED_ID, &[]);
        let clock = Instant::now();
        let gone = self.clock.replace(clock).map_or(0.0, |last| clock.duration_since(last).as_secs_f32());
        if who != self.who {
            (self.who, self.climb) = (who, None);
            self.has = BONES.map(|bone| who != [0; 2] && api.ask(BONE_INDEX, &[who[0], who[1], bone])[0] as i32 > 0);
        }
        if who == [0; 2] || !self.has[0] || !self.has[1] {
            return self.rest();
        }
        let says = SAYS.map(|id| api.has(id) && api.ask(id, &who)[0] & 0xFF != 0);
        let climbs = says != [false; 3];
        // Game time, which follows slow motion; the clock if the native is not available.
        let game = if api.has(FRAME_TIME) { f32::from_bits(api.ask(FRAME_TIME, &[])[0] as u32) } else { 0.0 };
        let dt = if (0.0005..1.0).contains(&game) { game } else { gone.min(0.2) };
        self.now += f64::from(dt);
        let now = self.now;
        // A vector is returned as x and y in the first cell, z in the second.
        let place = |c: [u64; 2]| [c[0] as u32, (c[0] >> 32) as u32, c[1] as u32].map(f32::from_bits);
        let facing = || { let [x, y, _] = place(api.ask(FORWARD, &who)); let wide = x.hypot(y); if wide > 0.1 { [x / wide, y / wide] } else { [0.0; 2] } };
        let thing = self.boards.step(api, who, now, climbs, || {
            let (body, ahead) = (place(api.ask(COORDS, &[who[0], who[1], 1])), facing());
            (body.iter().all(|x| x.is_finite()) && ahead != [0.0; 2]).then_some((body, ahead))
        });
        if thing != self.thing {
            // The positions of a climb are not related to an object.
            if let Some(last) = self.climb.take_if(|_| self.thing.is_some()) {
                self.ends(&last);
            }
            self.thing = thing;
        }
        let climbs = climbs || thing.is_some();
        let mut climb = match self.climb.take() {
            // A new climb before the previous one was completed.
            Some(last) if climbs && now - last.said > ANOTHER => {
                self.ends(&last);
                Climb { limbs: last.limbs, ..Climb::new(now) }
            }
            Some(last) => last,
            None if climbs => Climb::new(now),
            None => return Some(false),
        };
        if climbs {
            climb.said = now;
        } else if now - climb.said > AFTER {
            self.ends(&climb);
            return Some(false);
        }
        let body = place(api.ask(COORDS, &[who[0], who[1], 1]));
        if climb.body.is_some_and(|was| dt > 0.0 && was[2] - body[2] > DROPS * dt) {
            climb.drops = now;
        }
        let limbs: [Option<Place>; LIMBS] = std::array::from_fn(|i| self.has[i].then(|| place(api.ask(BONE_COORDS, &[who[0], who[1], BONES[i], 0, 0]))));
        if !body.iter().chain(limbs.iter().flatten().flatten()).all(|x| x.is_finite()) {
            self.climb = Some(climb);
            return Some(self.is_climbing(climbs));
        }
        // Horizontal direction from the player to the climbed surface.
        let ahead = match climb.face {
            Some(face) => face.looks.map(|n| if face.before(body) < 0.0 { n } else { -n }),
            None => facing(),
        };
        if climbs && climb.face.is_none() && now >= climb.next && ahead != [0.0; 2] {
            climb.next = now + EVERY;
            self.finds(api, base, &mut climb, body, ahead, says);
        }
        let gets_out = thing.is_some();
        for (i, at) in limbs.into_iter().enumerate().filter_map(|(i, place)| Some((i, place?))) {
            let hangs = at[2] - body[2];
            // Position for the movement: relative to the boat, if there is one.
            let place = thing.map_or(at, |of| { let [xy, z] = [u64::from(at[0].to_bits()) | u64::from(at[1].to_bits()) << 32, u64::from(at[2].to_bits())]; place(api.ask(SEEN_FROM, &[of[0], of[1], xy, z])) });
            let came = climb.limbs[i].step(now, place);
            // As long as the player swims, only a hand that takes hold of the edge high above counts, not a stroke or a kick.
            if gets_out && self.boards.holds.is_none() && (i >= 2 || hangs < HANGS[1]) {
                continue;
            }
            let already = || i < 2 && now - climb.began < AT_ONCE && hangs > HANGS[1] && climb.limbs[i].rests();
            let Some([came, fast]) = came.or_else(|| already().then_some([0.0, FAST + HARD[0]])).filter(|_| climbs) else { continue };
            let Some((on, by)) = self.there(api, base, &climb, i, at, ahead, says[2]) else {
                (climb.limbs[i].nothing, climb.not[0]) = (Some(place), climb.not[0] + 1);
                continue;
            };
            climb.limbs[i].gets(now, place);
            climb.top = climb.top.max(at[2]);
            if gets_out {
                self.boards.holds.get_or_insert(now);
            }
            // Simultaneous contacts are merged.
            let covered = if says[2] { now - climb.any < RUNG } else { i >= 2 && (now - climb.hand < BESIDE || !gets_out && now - climb.drops < DROPPED) };
            if self.lines < LINES && measure::ON {
                self.lines += 1;
                tracing::info!(
                    "climbs: {} on {}: {on:?}, by {by}; it came {came:.2} m, at {fast:.1} m/s at most, {:.2} s after the beginning{}", ["left hand", "right hand", "left foot", "right foot"][i],
                    self.known.as_ref().map_or("?", |k| &k.2), now - climb.began, if covered { "; not told, right after another one or on landing" } else { "" }
                );
            }
            if covered {
                climb.not[1] += 1;
                continue;
            }
            let quick = ((fast - FAST) / HARD[usize::from(i >= 2)]).clamp(0.0, 1.0);
            let hard = if i < 2 { quick + CARRIES * (((hangs - HANGS[0]) / (HANGS[1] - HANGS[0])).clamp(0.0, 1.0) - quick) } else { quick };
            tell(Hold { does: DOES[i], on, hard });
            climb.held[i] += 1;
            climb.any = now;
            if i < 2 {
                climb.hand = now;
            }
        }
        self.mesh(&mut climb, body, dt, tell);
        climb.course(&limbs, body, dt);
        climb.body = Some(body);
        let feet = climb.held[2..].iter().filter(|n| **n > 0).count();
        if self.boards.holds.is_some() && (feet == 2 || feet == 1 && now - climb.any > STANDS_FOR) && stands(body, &limbs) {
            (self.boards, self.thing) = (Boards::NEW, None);
            self.ends(&climb);
            return Some(false);
        }
        self.climb = Some(climb);
        Some(self.is_climbing(climbs))
    }

    /// Whether the player climbs, as opposed to swimming beside a boat.
    fn is_climbing(&self, climbs: bool) -> bool {
        climbs && (self.thing.is_none() || self.boards.holds.is_some())
    }

    /// Searches for the climbed surface at the start of a climb.
    fn finds(&mut self, api: &Api, base: usize, climb: &mut Climb, body: Place, ahead: [f32; 2], says: [bool; 3]) {
        // Heights relative to the player's centre: centre, head, knees.
        for up in [0.0, 0.6, -0.5] {
            let from = [body[0], body[1], body[2] + up];
            let Some(met) = met(api, from, [from[0] + AHEAD * ahead[0], from[1] + AHEAD * ahead[1], from[2]], self.who) else { continue };
            let is = self.made_of(base, met.ground, says[2]);
            climb.face = Face::of(&met, is, from);
            if climb.face.is_none() {
                continue;
            }
            if self.lines < LINES && measure::ON {
                self.lines += 1;
                tracing::info!(
                    "climbs: it begins, {:.2} m from {}: {is:?}, {:.2} s after the title said so (climbing, vaulting, ladder: {says:?})", far(from, met.at),
                    self.known.as_ref().map_or("?", |k| &k.2), self.now - climb.began
                );
            }
            return;
        }
    }

    /// Surface at the position where a hand or foot rests, and the method by which it was found (for the log).
    #[allow(clippy::too_many_arguments)]
    fn there(&mut self, api: &Api, base: usize, climb: &Climb, limb: usize, place: Place, ahead: [f32; 2], ladder: bool) -> Option<(On, &'static str)> {
        let hand = limb < 2;
        let at = |along: f32, up: f32| [place[0] + along * ahead[0], place[1] + along * ahead[1], place[2] + up];
        let reach = REACH[usize::from(!hand)];
        let found = met(api, at(-BACK, 0.0), at(reach, 0.0), self.who).map(|met| (met, "what is ahead"))
            .or_else(|| met(api, at(0.0, UPON[0]), at(0.0, -UPON[1]), self.who).map(|met| (met, "what is under it")))
            .or_else(|| hand.then(|| met(api, at(-BACK, -LOWER), at(reach, -LOWER), self.who)).flatten().map(|met| (met, "what is just under it")));
        if let Some((met, by)) = found {
            return Some((self.made_of(base, met.ground, ladder), by));
        }
        // The player is turned away or lies across the top: the position relative to the plane decides.
        let face = climb.face.filter(|face| face.before(place).abs() < reach && place[2] < climb.top.max(face.at[2]) + 0.2 && far(place, face.at) < 4.0);
        face.map(|face| (face.on, "where it is")).or(ladder.then_some((Bar, "the ladder")))
    }

    fn made_of(&mut self, base: usize, ground: u32, ladder: bool) -> On {
        if let Some((_, on, _)) = self.known.as_ref().filter(|k| k.0 == ground && !ladder) {
            return *on;
        }
        let (kind, feels) = crate::ground::hit(base, ground, 0).0.unwrap_or(("unknown", Ground::default()));
        let called = crate::ground::called(base, ground).unwrap_or_default();
        let is = on(&called, kind, feels, ladder);
        self.known = Some((ground, is, format!("{called} ({kind})")));
        is
    }

    /// Additional events on a chain-link fence: it yields under the player's weight as they cross the top, and rattles
    /// when they let go.
    fn mesh(&self, climb: &mut Climb, body: Place, dt: f32, tell: &mut dyn FnMut(Hold)) {
        let (Some(face), Some(was)) = (climb.face.filter(|face| face.on == Mesh), climb.body) else { return };
        if climb.held[..2] == [0; 2] {
            return;
        }
        if climb.over.is_none() && face.before(was) >= 0.0 && face.before(body) < 0.0 && body[2] > climb.top - 0.7 {
            climb.over = Some(self.now);
            tell(Hold { does: Over, on: Mesh, hard: 0.5 });
        }
        let hangs = climb.limbs[..2].iter().any(|limb| limb.holds.is_some());
        if climb.free.is_none() && !hangs && (body[2] - was[2]) / dt < -FALLS {
            climb.free = Some(self.now);
            tell(Hold { does: LetsGo, on: Mesh, hard: 0.5 });
        }
    }

    /// Writes the summary of a climb in diagnostic builds.
    fn ends(&mut self, climb: &Climb) {
        // Swimming beside a boat is no climb.
        if !measure::ON || self.lines >= LINES || self.thing.is_some() && self.boards.holds.is_none() && climb.held == [0; LIMBS] {
            return;
        }
        self.lines += 1;
        let ([lh, rh, lf, rf], [nothing, right_after]) = (climb.held, climb.not);
        let after = |at: Option<f64>| at.map_or("never".into(), |at| format!("after {:.2} s", at - climb.began));
        tracing::info!(
            "climbs: {:.1} s on {}: {lh} left hand, {rh} right hand, {lf} left foot, {rf} right foot; {nothing}x there was nothing, {right_after}x right after another; over it {}, let go {}",
            climb.said - climb.began, climb.face.map_or("what was not found".into(), |f| format!("{:?}", f.on)), after(climb.over), after(climb.free)
        );
        if self.courses < COURSES {
            self.courses += 1;
            tracing::info!("climbs: its course, each frame: ms, the middle of the body (cm), then hands and feet dm/s, = holds, * gets hold:{}", climb.course);
        }
    }
}

/// Whether the player stands upright, with both feet at about the same height and the hands down.
fn stands(body: Place, limbs: &[Option<Place>; LIMBS]) -> bool {
    let [left, right, one, other] = limbs.map(|limb| limb.map(|place| place[2] - body[2]));
    let [upright, apart, hands] = UPRIGHT;
    one.zip(other).is_some_and(|(a, b)| a.max(b) < -upright && (a - b).abs() < apart) && left.into_iter().chain(right).all(|hand| hand < hands)
}

impl Climb {
    fn new(now: f64) -> Self {
        Self {
            began: now, said: now, limbs: [Limb::NEW; LIMBS], body: None, face: None, next: now, top: f32::MIN, over: None, free: None, hand: -9.0, any: -9.0, drops: -9.0, held: [0; LIMBS],
            not: [0; 2], course: String::new(),
        }
    }

    fn course(&mut self, limbs: &[Option<Place>; LIMBS], body: Place, dt: f32) {
        use std::fmt::Write;
        if !measure::ON || self.course.len() > 3000 {
            return;
        }
        let _ = write!(self.course, " {:.0} {:.0}", dt * 1000.0, (body[2] % 100.0) * 100.0);
        for (limb, _) in self.limbs.iter().zip(limbs).filter(|l| l.1.is_some()) {
            let fast = limb.looks[0].map_or(0.0, |l| l.fast);
            let how = if limb.holds.is_none() { "" } else if limb.looks[0].is_some_and(|l| l.at == limb.held) { "*" } else { "=" };
            let _ = write!(self.course, " {:.0}{how}", fast * 10.0);
        }
        self.course.push(';');
    }
}

/// From the script, each frame, before the footsteps are processed.
pub(crate) fn poll(api: &Api, driving: bool) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let there = || [PLAYER_PED_ID, COORDS, BONE_INDEX, BONE_COORDS, FORWARD, SAYS[0], SAYS[1]].iter().all(|&id| api.has(id));
    let on = !driving && crate::settings::haptics_climbing() > 0.0 && crate::haptics::is_new() && crate::haptics::plays() && there();
    let is = if on { watch.look(api, crate::title::base(), &mut holds) } else { watch.rest() };
    NOW.store(is.map_or(0, |climbs| 1 + u8::from(climbs)), Relaxed);
    watched(is.is_some());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::{Title, grounds};

    /// Obstacle of a test: begins at `y` 1, with height and thickness (m) and the number of its ground. The street is
    /// at height 0.
    #[derive(Clone, Copy)]
    struct Thing {
        high: f32,
        thick: f32,
        ground: u32,
    }
    const NAMES: [(u32, &str); 9] =
        [(1, "DEFAULT"), (3, "ROAD_TARMAC"), (89, "METAL_CHAINLINK"), (7, "PATH_BRICK"), (93, "WOOD_FENCE_OLD"), (89, "METAL_RAILING"), (90, "METAL_CONTAINER"), (136, "VEH_BODY_METAL"), (115, "INT_PLASTER")];
    const FENCE: Thing = Thing { high: 2.2, thick: 0.04, ground: 2 };

    /// Movements of one body part: start time, end time, target position.
    type Way = Vec<(f32, f32, Place)>;

    /// Simulated climb: movements of the centre, the hands and the feet, the period in which the title reports
    /// climbing, and whether it reports a ladder.
    #[derive(Clone)]
    struct Climber {
        ways: [Way; 1 + LIMBS],
        says: (f32, f32),
        ladder: bool,
    }

    const STANDS: [Place; 1 + LIMBS] = [[0.0, 0.40, 1.0], [-0.30, 0.45, 0.85], [0.30, 0.45, 0.85], [-0.12, 0.40, 0.10], [0.12, 0.40, 0.10]];

    impl Climber {
        /// Position of a body part at time `t` (s), with smooth acceleration and deceleration.
        fn at(&self, of: usize, t: f32) -> Place {
            self.ways[of].iter().fold(STANDS[of], |from, &(begins, ends, to)| {
                let x = ((t - begins) / (ends - begins)).clamp(0.0, 1.0);
                let part = x * x * x * (10.0 - 15.0 * x + 6.0 * x * x);
                // Small continuous movement of half a millimetre.
                [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * part + 0.0005 * ((7.0 + i as f32) * t * 6.0 + of as f32).sin())
            })
        }

        /// Climb over a fence: jump, pull-up with the feet against the mesh, crossing the top, drop.
        fn over(high: f32) -> Self {
            let falls = |from: f32, x: f32, y: f32, z: f32| vec![(from, from + 0.42, [x, y, z - 0.9]), (from + 0.42, from + 0.68, [x, y, z - 0.9 - 1.2])];
            let body = [vec![(0.05, 0.45, [0.0, 0.50, 1.25]), (0.70, 1.35, [0.0, 0.62, high + 0.1]), (1.40, 1.85, [0.0, 1.45, high + 0.15])], falls(2.0, 0.0, 1.5, high + 0.1)].concat();
            let left = [vec![(0.12, 0.40, [-0.25, 0.94, high - 0.06]), (1.33, 1.50, [-0.1, 0.97, high + 0.05])], falls(2.0, -0.3, 1.45, high)].concat();
            let right = [vec![(0.14, 0.43, [0.25, 0.94, high - 0.05])], falls(1.95, 0.3, 1.45, high)].concat();
            let one = [vec![(0.50, 0.75, [-0.12, 0.84, 0.95]), (1.00, 1.25, [-0.14, 0.84, 1.55]), (1.40, 1.80, [-0.12, 1.6, high - 0.7])], falls(2.0, -0.12, 1.6, high - 0.9)].concat();
            let other = [vec![(0.75, 1.00, [0.12, 0.84, 1.25]), (1.42, 1.85, [0.12, 1.62, high - 0.7])], falls(2.0, 0.12, 1.62, high - 0.9)].concat();
            Self { ways: [body, left, right, one, other], says: (0.0, 2.05), ladder: false }
        }

        /// Climb up a ladder with a rung spacing of 30 cm, one hand and the opposite foot at a time.
        fn rungs(many: usize) -> Self {
            let mut ways: [Way; 1 + LIMBS] = Default::default();
            for (limb, at) in [[-0.2, 0.92, 1.5], [0.2, 0.92, 1.8], [-0.12, 0.84, 0.3], [0.12, 0.84, 0.6]].into_iter().enumerate() {
                ways[limb + 1].push((0.05, 0.30, at));
            }
            for n in 0..many {
                let (t, up) = (0.6 + 0.5 * n as f32, 0.3 * (n + 1) as f32);
                ways[0].push((t, t + 0.5, [0.0, 0.5, 1.2 + up]));
                let (hand, foot) = (1 + n % 2, 4 - n % 2);
                let of = |limb: usize| *ways[limb].last().map(|w| &w.2).unwrap();
                let (h, f) = (of(hand), of(foot));
                ways[hand].push((t, t + 0.36, [h[0], h[1], h[2] + 0.6]));
                ways[foot].push((t + 0.04, t + 0.42, [f[0], f[1], f[2] + 0.6]));
            }
            Self { ways, says: (0.0, 1.0 + 0.5 * many as f32), ladder: true }
        }
    }

    fn cells(p: Place) -> [u64; 2] {
        [u64::from(p[0].to_bits()) | u64::from(p[1].to_bits()) << 32, p[2].to_bits().into()]
    }

    /// First intersection of a ray with the obstacle or the street: position, normal, ground.
    fn meets(thing: Thing, from: Place, to: Place) -> Option<(Place, Place, u32)> {
        let along = |t: f32| [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * t);
        let part = |i: usize, at: f32| Some((at - from[i]) / (to[i] - from[i])).filter(|t| (0.0..=1.0).contains(t));
        let (near, back) = (1.0, 1.0 + thing.thick);
        let sides = [(near, -1.0), (back, 1.0)].into_iter().filter_map(|(y, n)| part(1, y).map(|t| (t, along(t), [0.0, n, 0.0], thing.ground)).filter(|h| h.1[2] < thing.high && (to[1] - from[1]) * n < 0.0));
        let top = part(2, thing.high).map(|t| (t, along(t), [0.0, 0.0, 1.0], thing.ground)).filter(|h| (near..back).contains(&h.1[1]));
        let street = part(2, 0.0).map(|t| (t, along(t), [0.0, 0.0, 1.0], 1));
        sides.chain(top).chain(street).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, at, faces, ground)| (at, faces, ground))
    }

    /// Runs a simulated climb at the given frame rate until 1.5 s after its end. Returns each contact with its time
    /// (s).
    fn climbs(climber: &Climber, thing: Thing, fps: f32, from: f32) -> Vec<(f32, Hold)> {
        static AT: Mutex<(f32, f32, Option<(Place, Place, u32)>)> = Mutex::new((0.0, 0.0, None));
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let who = climber.clone();
        let api = crate::vh::fake::game(Box::new(move |id, given| {
            let (t, dt, met) = *AT.lock().unwrap();
            let place = |i: usize| f32::from_bits((given[i / 2] >> (32 * (i % 2))) as u32);
            match id {
                PLAYER_PED_ID => Some([7, 1]),
                id if SAYS.contains(&id) => Some([u64::from((who.says.0..who.says.1).contains(&t) && (id != SAYS[2] || who.ladder)), 0]),
                COORDS => Some(cells(who.at(0, t))),
                BONE_INDEX => Some([5, 0]),
                BONE_COORDS => Some(cells(who.at(1 + BONES.iter().position(|b| *b == given[2]).unwrap(), t))),
                FRAME_TIME => Some([dt.to_bits().into(), 0]),
                FORWARD => Some(cells([0.0, 1.0, 0.0])),
                // The ray, and its result.
                0x5CE1_AA79_C886_F927 => {
                    assert_eq!((given.len(), &given[5..7]), (8, &[7, 1][..]));
                    AT.lock().unwrap().2 = meets(thing, [place(0), place(1), place(2)], [place(4), place(5), place(6)]);
                    Some([9, 0])
                }
                0xCB8B_C037_6085_ADD5 => {
                    assert!(given[0] == 9 && given[1..].iter().all(|c| c % 16 == 0));
                    // SAFETY: writes to the caller's buffers, as the title does.
                    unsafe {
                        *(given[1] as *mut u64) = met.is_some().into();
                        if let Some((at, faces, ground)) = met {
                            (given[2] as *mut [u64; 2]).write(cells(at));
                            (given[3] as *mut [u64; 2]).write([cells(faces)[0], cells(faces)[1] | u64::from(ground) << 32]);
                        }
                    }
                    Some([2, 0])
                }
                _ => None,
            }
        }));
        let mut title = Title::new();
        grounds(&mut title, &NAMES);
        let (mut watch, mut all) = (Watch::NEW, Vec::new());
        for n in 0..((climber.says.1 + 1.5) * fps) as usize {
            let t = from + n as f32 / fps;
            (AT.lock().unwrap().0, AT.lock().unwrap().1) = (t, 1.0 / fps);
            let is = watch.look(&api, title.base(), &mut |hold| all.push((t, hold)));
            assert_eq!(is, Some((climber.says.0..climber.says.1).contains(&t)));
        }
        assert!(watch.climb.is_none(), "it is over");
        all
    }

    /// Number of events by type: left hand, right hand, left foot, right foot, crossing the top, letting go.
    fn count(all: &[(f32, Hold)]) -> [usize; 6] {
        [LeftHand, RightHand, LeftFoot, RightFoot, Over, LetsGo].map(|does| all.iter().filter(|h| h.1.does == does).count())
    }

    /// At every frame rate, each contact on a chain-link fence is reported once, in the correct order and within one
    /// frame, followed by the events for crossing the top and letting go.
    #[test]
    fn climbing_over_a_fence() {
        let due = [(0.40, LeftHand), (0.43, RightHand), (0.75, LeftFoot), (1.00, RightFoot), (1.25, LeftFoot), (1.50, LeftHand), (1.63, Over), (2.10, LetsGo)];
        for fps in [24.0, 30.0, 45.0, 60.0, 120.0, 200.0] {
            for late in [0.0, 0.3, 0.7] {
                let all = climbs(&Climber::over(2.2), FENCE, fps, late / fps);
                assert_eq!(all.iter().map(|h| h.1.does).collect::<Vec<_>>(), due.map(|d| d.1), "{fps}, {late}: {all:?}");
                for ((t, hold), (at, does)) in all.iter().zip(due) {
                    // The last centimetre of a movement takes about 40 ms.
                    assert!((at - 0.05..at + 1.1 / fps + 0.02).contains(t) && hold.on == Mesh, "{fps}, {late}: {does:?} at {t} for {at}");
                }
                // The first contact carries the player and is fast; the hand on the top only supports the player.
                let [first, last] = [0, 5].map(|i| all[i].1.hard);
                assert!(first > 0.9 && last < 0.4, "{first} {last}");
            }
        }
    }

    #[test]
    fn on_a_ladder_each_rung_is_one() {
        for (ground, is) in [(5, Bar), (1, Bar), (4, Wood)] {
            for fps in [30.0, 60.0] {
                let all = climbs(&Climber::rungs(10), Thing { high: 9.0, thick: 0.05, ground }, fps, 0.0);
                assert_eq!(all.len(), 11, "the hands on it, and ten rungs: {all:?}");
                assert!(all.iter().all(|h| h.1.on == is) && all[1..].windows(2).all(|w| (0.4..0.6).contains(&(w[1].0 - w[0].0)) && w[0].1.does != w[1].1.does), "{all:?}");
            }
        }
        // The ray passes between the rungs.
        let all = climbs(&Climber::rungs(4), Thing { high: -1.0, thick: 0.05, ground: 1 }, 30.0, 0.0);
        assert!(all.len() == 5 && all.iter().all(|h| h.1.on == Bar), "{all:?}");
    }

    /// The same climb over other surfaces: each has its own category, and the additional events occur only on a
    /// chain-link fence.
    #[test]
    fn it_is_known_by_what_the_title_calls_it() {
        for (ground, is) in [(3, Wall), (4, On::Wood), (5, Bar), (6, Tin), (7, Tin), (8, Wall)] {
            let all = climbs(&Climber::over(2.2), Thing { ground, ..FENCE }, 30.0, 0.0);
            assert_eq!(count(&all), [2, 1, 2, 1, 0, 0], "{ground}: {all:?}");
            assert!(all.iter().all(|h| h.1.on == is), "{ground}: {all:?}");
        }
        use Ground::*;
        let of = |called: &str, kind: &str, feels: Ground| on(called, kind, feels, false);
        let known = [
            of("METAL_CHAINLINK", "metal", Metal), of("METAL_CHAINLINK_LARGE", "metal_thin", Metal), of("", "electric_fence", Metal), of("METAL_RAILING", "metal", Metal), of("METAL_GRATING_SOLID", "metal", Metal),
            of("METAL_CONTAINER", "metal", Metal), of("VEH_BODY_METAL", "veh_body_metal", Metal), of("GLASS_CLEAR", "glass", Metal), of("WOOD_FENCE", "wood", Wood), of("CONCRETE_SOLID", "concrete", Stone),
            of("TERRAIN_GRASS_CHAIN", "grass", Grass), of("", "unknown", Ground::default()), of("METAL_CABINET", "metal_thin", Metal),
        ];
        assert_eq!(known, [Mesh, Mesh, Mesh, Bar, Bar, Tin, Tin, Wall, On::Wood, Wall, Soft, Wall, Tin]);
    }

    /// Out of a jump, the title may report the climb only when the hands already hold the edge.
    #[test]
    fn hands_that_already_hold_are_reported_at_the_start() {
        for from in [0.44, 0.47, 0.52] {
            for fps in [24.0, 30.0, 60.0, 120.0] {
                let all = climbs(&Climber { says: (from, 2.05), ..Climber::over(2.2) }, FENCE, fps, 0.0);
                assert_eq!(count(&all), [2, 1, 2, 1, 1, 1], "{from}, {fps}: {all:?}");
                assert!(all[..2].iter().all(|h| h.0 < from + 2.2 / fps + 0.02 && h.1.hard > 0.9), "{from}, {fps}: {all:?}");
            }
        }
        // Hands that hang down at the start are not a contact, even close to the surface.
        let mut stands = Climber::over(2.2);
        stands.ways = std::array::from_fn(|i| if i == 0 { vec![] } else { vec![(-1.0, -0.5, [STANDS[i][0], 0.92, STANDS[i][2]])] });
        assert_eq!(climbs(&stands, FENCE, 30.0, 0.0), []);
    }

    /// Climb onto a horizontal surface: the hands rest on top of it, then the feet.
    #[test]
    fn climbing_onto_a_roof() {
        let mut climber = Climber::over(1.5);
        let to = |z: f32, x: f32, y: f32| [x, y, z];
        climber.ways = [
            vec![(0.1, 0.5, to(1.3, 0.0, 0.5)), (0.6, 1.2, to(2.4, 0.0, 1.4))],
            vec![(0.10, 0.38, to(1.58, -0.25, 1.2)), (1.00, 1.30, to(2.3, -0.3, 1.45))],
            vec![(0.12, 0.40, to(1.58, 0.25, 1.2)), (1.05, 1.35, to(2.3, 0.3, 1.45))],
            vec![(0.55, 0.80, to(0.9, -0.12, 0.84)), (0.90, 1.15, to(1.62, -0.12, 1.35))],
            vec![(0.95, 1.30, to(1.62, 0.12, 1.5))],
        ];
        climber.says = (0.0, 1.4);
        for fps in [24.0, 30.0, 60.0] {
            let all = climbs(&climber, Thing { high: 1.5, thick: 3.0, ground: 7 }, fps, 0.0);
            assert_eq!(count(&all), [1, 1, 2, 1, 0, 0], "{fps}: {all:?}");
            assert!(all.iter().all(|h| h.1.on == Tin), "{all:?}");
        }
    }

    /// Swims to a boat that drifts and moves up and down with the waves, and gets onto it. Positions are relative to the boat: its side
    /// is at `y` 1, its deck at a height of 0.55 m, the water at 0. `lets`: the player only swims along it, with strokes and kicks.
    /// Returns the contacts, and the time for which the player counts as climbing (s).
    fn boards(fps: f32, late: f32, lets: bool, is_thing: bool) -> (Vec<(f32, Hold)>, [f32; 2]) {
        static AT: Mutex<(f32, f32, Option<(Place, Place, u32)>)> = Mutex::new((0.0, 0.0, None));
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        const DECK: Thing = Thing { high: 0.55, thick: 3.0, ground: 7 };
        const FLOATS: [Place; 1 + LIMBS] = [[0.0, 0.35, -0.55], [-0.35, 0.60, -0.25], [0.35, 0.60, -0.25], [-0.12, 0.10, -1.45], [0.12, 0.10, -1.45]];
        const GETS_ON: [&[(f32, f32, Place)]; 1 + LIMBS] = [
            &[(1.9, 2.6, [0.0, 0.95, 0.90]), (2.6, 3.2, [0.0, 1.45, 1.53])],
            &[(1.45, 1.75, [-0.25, 1.08, 0.60]), (2.7, 3.1, [-0.30, 1.50, 1.38])],
            &[(1.55, 1.85, [0.25, 1.08, 0.60]), (2.8, 3.2, [0.30, 1.50, 1.38])],
            &[(2.7, 3.1, [-0.12, 1.45, 0.64])],
            &[(2.2, 2.6, [0.12, 1.35, 0.64])],
        ];
        let at = move |of: usize, t: f32| -> Place {
            // Strokes and kicks of 0.35 m, once a second, until the hands reach for the edge.
            let swims = if lets { 1.0 } else { ((1.45 - t) / 0.15).clamp(0.0, 1.0) };
            let turn = std::f32::consts::TAU * t + of as f32;
            let from = if of == 0 { FLOATS[0] } else { [FLOATS[of][0], FLOATS[of][1] + 0.18 * swims * turn.sin(), FLOATS[of][2] + 0.18 * swims * turn.cos()] };
            GETS_ON[of].iter().filter(|_| !lets).fold(from, |from, &(begins, ends, to)| {
                let x = ((t - begins) / (ends - begins)).clamp(0.0, 1.0);
                let part = x * x * x * (10.0 - 15.0 * x + 6.0 * x * x);
                [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * part)
            })
        };
        let boat = |t: f32| [0.4 * t, 0.1 * t, 0.15 * (std::f32::consts::PI * t).sin()];
        let plus = |a: Place, b: Place| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let api = crate::vh::fake::game(Box::new(move |id, given| {
            let (t, dt, met) = *AT.lock().unwrap();
            let place = |i: usize| f32::from_bits((given[i / 2] >> (32 * (i % 2))) as u32);
            match id {
                PLAYER_PED_ID => Some([7, 1]),
                id if SAYS.contains(&id) => Some([0, 0]),
                SWIMS => Some([u64::from(t < 2.1 || lets), 0]),
                COORDS => Some(cells(plus(at(0, t), boat(t)))),
                BONE_INDEX => Some([5, 0]),
                BONE_COORDS => Some(cells(plus(at(1 + BONES.iter().position(|b| *b == given[2]).unwrap(), t), boat(t)))),
                FRAME_TIME => Some([dt.to_bits().into(), 0]),
                FORWARD => Some(cells([0.0, 1.0, 0.0])),
                SEEN_FROM => {
                    assert_eq!(given[..2], [33, 1]);
                    Some(cells(less([place(4), place(5), place(6)], boat(t))))
                }
                0x5CE1_AA79_C886_F927 => {
                    let [from, to] = [[place(0), place(1), place(2)], [place(4), place(5), place(6)]].map(|p| less(p, boat(t)));
                    // There is no street in the water.
                    AT.lock().unwrap().2 = meets(DECK, from, to).filter(|h| h.2 == DECK.ground);
                    Some([9, 0])
                }
                0xCB8B_C037_6085_ADD5 => {
                    // SAFETY: writes to the caller's buffers, as the title does.
                    unsafe {
                        *(given[1] as *mut u64) = met.is_some().into();
                        if let Some((at, faces, ground)) = met {
                            (given[2] as *mut [u64; 2]).write(cells(plus(at, boat(t))));
                            (given[3] as *mut [u64; 2]).write([cells(faces)[0], cells(faces)[1] | u64::from(ground) << 32]);
                            (given[5] as *mut [u64; 2]).write(if is_thing { [33, 1] } else { [0; 2] });
                        }
                    }
                    Some([2, 0])
                }
                _ => None,
            }
        }));
        let mut title = Title::new();
        grounds(&mut title, &NAMES);
        let (mut watch, mut all, mut climbing) = (Watch::NEW, Vec::new(), [f32::NAN; 2]);
        for n in 0..(6.0 * fps) as usize {
            let t = (late + n as f32) / fps;
            (AT.lock().unwrap().0, AT.lock().unwrap().1) = (t, 1.0 / fps);
            if watch.look(&api, title.base(), &mut |hold| all.push((t, hold))).unwrap() {
                climbing = [climbing[0].min(t), t];
            }
        }
        assert!(watch.climb.is_none() || lets, "it is over");
        (all, climbing)
    }

    /// Out of the water onto a boat: each hand as it takes hold of the edge, then each foot on deck, relative to the moving boat. The
    /// player counts as climbing from the first hold on until standing on deck.
    #[test]
    fn the_player_gets_out_of_the_water_onto_a_boat() {
        let due = [(1.75, LeftHand), (1.85, RightHand), (2.60, RightFoot), (3.10, LeftFoot)];
        for fps in [24.0, 30.0, 45.0, 60.0, 120.0] {
            for late in [0.0, 0.4, 0.8] {
                let (all, climbing) = boards(fps, late, false, true);
                assert_eq!(all.iter().map(|h| h.1.does).collect::<Vec<_>>(), due.map(|d| d.1), "{fps}, {late}: {all:?}");
                for ((t, hold), (at, does)) in all.iter().zip(due) {
                    assert!((at - 0.07..at + 1.1 / fps + 0.02).contains(t) && hold.on == Tin, "{fps}, {late}: {does:?} at {t} for {at}, on {:?}", hold.on);
                }
                assert!(all[..2].iter().all(|h| h.1.hard > 0.6), "{all:?}");
                assert!((climbing[0] - all[0].0).abs() < 1e-3 && (3.0..3.4).contains(&climbing[1]), "{fps}, {late}: {climbing:?}");
            }
        }
        // Swimming beside it; and exits onto the ground, for which the title reports a climb.
        assert!(boards(45.0, 0.0, true, true).0.is_empty() && boards(45.0, 0.0, true, true).1[0].is_nan());
        assert_eq!(boards(45.0, 0.0, false, false).0, []);
    }

    /// No contact is reported when the player is not climbing, when the hands stop in the air, or after a teleport.
    #[test]
    fn no_contact_is_reported_without_a_hold() {
        let mut walks = Climber::over(2.2);
        walks.says = (9.0, 9.0);
        assert_eq!(climbs(&walks, FENCE, 10.0, 0.0), []);
        assert_eq!(climbs(&Climber::over(2.2), Thing { high: -1.0, ..FENCE }, 30.0, 0.0), [], "there is no fence");
        let mut taken = Climber::over(2.2);
        taken.ways = std::array::from_fn(|i| vec![(0.5, 0.5001, [STANDS[i][0], 0.9, STANDS[i][2] + 1.0])]);
        assert_eq!(climbs(&taken, FENCE, 30.0, 0.0), []);
    }

    /// A hand that stops abruptly is reported in the frame that first shows it at rest, or in the next one.
    #[test]
    fn an_abrupt_stop_of_a_hand_is_reported_at_once() {
        for fps in [24.0f32, 30.0, 60.0] {
            for late in 0..10 {
                let (mut limb, begins) = (Limb::NEW, late as f32 / 10.0 / fps);
                // 3 m/s for 0.3 s.
                let told = (0..60).map(|n| begins + n as f32 / fps).find(|&t| limb.step(t.into(), [0.0, 0.0, 3.0 * t.min(0.3)]).is_some()).unwrap();
                assert!((0.3..0.3 + 1.7 / fps).contains(&told), "{fps}, {late}: {told}");
            }
        }
    }

    /// Without the natives or the bones nothing is reported.
    #[test]
    fn without_the_hands_the_result_is_unchanged() {
        let api = crate::vh::fake::game(Box::new(|id, _| (id == PLAYER_PED_ID).then_some([7, 1])));
        let mut watch = Watch::NEW;
        assert_eq!((watch.look(&api, 0, &mut |_| panic!()), watch.climb.is_none(), now()), (None, true, None));
        assert_eq!(DOES.map(|d| d as usize), [0, 1, 2, 3]);
    }
}
