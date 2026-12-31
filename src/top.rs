//! Whether the player's vehicle has a roof overhead: a convertible's folds down, a jeep or buggy has none, a boat or
//! helicopter may have a cabin. Two sources verify each other: the title's vehicle data, and rays cast by the title
//! just above the player's head, which only detect vehicles, glass and objects. Bridges and similar cover: see
//! cover.rs.

use crate::ammo::PLAYER_PED_ID;
use crate::ride::{Kind, VEHICLE_USING};
use crate::vh::Api;

/// DOES_VEHICLE_HAVE_ROOF (vehicle) -> bool; IS_VEHICLE_A_CONVERTIBLE (vehicle, whether one without its roof counts
/// too) -> bool; GET_CONVERTIBLE_ROOF_STATE (vehicle) -> index into [`STATES`]. Identified in the title's code (build
/// 1.0.2.1), which uses the same three for its conditions NoRoof, HasRoof, RoofIsDown (2) and RoofIsUp (0).
const HAS_ROOF: u64 = 0x1D78_6AA9_6BCE_2FAF;
const FOLDS: u64 = 0x4393_C2F1_8484_220C;
const STATE: u64 = 0xB0FD_0B99_6326_BA85;
const STATES: [&str; 7] = ["up", "going down", "down", "going up", "moving", "stuck up", "stuck down"];
/// IS_PED_SITTING_IN_ANY_VEHICLE (ped) -> bool: also true for a passenger, but not while entering or exiting.
const SITS: u64 = 0x1246_0107_7D95_5A79;
/// GET_PED_IN_VEHICLE_SEAT (vehicle, seat; -1: the driver's seat) -> ped.
const IN_SEAT: u64 = 0x8F49_AC99_44BF_22DD;
/// GET_PED_BONE_INDEX, GET_PED_BONE_COORDS (as in steps.rs); and the id of the head bone. The title uses the same bone
/// ids as RDR2.
const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
const HEAD: u64 = 21030;

/// Collision types that stop the rays: vehicles (2), objects (16), glass (64). Buildings are excluded, as a bridge is
/// not a roof of the vehicle.
const STOPS: u32 = 2 | 16 | 64;
/// Height of the ray origin above the head joint (m): about the crown, below the outer surface of any roof.
/// `SITTING`: height above the player's centre, used if the joint is not known.
const CROWN: f32 = 0.15;
const SITTING: f32 = 0.75;
/// Length of the rays (m).
const HIGH: f32 = 2.0;
/// Radius of the ring on which the rays start (m), and their number: a straight bar up to 10 cm wide covers at most two
/// of them.
const RING: f32 = 0.15;
const PLACES: usize = 5;
/// Minimum number of covered positions that indicates a roof; and maximum number at which the vehicle counts as open (a
/// roll bar, a frame). In between, the previous result is kept.
const TOP: usize = 4;
const BARS: usize = 2;
/// Time for which the result of the rays must be stable before it is used (s).
const STEADY: f32 = 1.0;

/// The seat occupied by the player.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Seat {
    pub me: [u64; 2],
    /// Zeros: not known.
    pub vehicle: [u64; 2],
    pub kind: Kind,
    pub drives: bool,
}

/// The player's seat. None: on foot. A passenger also counts as seated, regardless of what the title's trigger code
/// reports.
pub(crate) fn seat(api: &Api) -> Option<Seat> {
    let driving = crate::title::driving();
    let yes = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, cells)[0] & 0xFF != 0;
    let me = if api.has(PLAYER_PED_ID) { api.ask(PLAYER_PED_ID, &[]) } else { [0; 2] };
    let sits = me != [0; 2] && (driving || yes(SITS, &me));
    let vehicle = if sits && api.has(VEHICLE_USING) { api.ask(VEHICLE_USING, &[me[0], me[1], 0]) } else { [0; 2] };
    if !driving && vehicle == [0; 2] {
        return None;
    }
    // The known kind of the driven vehicle, or the kind determined from the model.
    let kind = if driving { crate::ride::kind() } else { crate::ride::kind_of(api, vehicle) };
    let kind = kind.unwrap_or(match (driving, crate::title::class()) {
        (true, 7) => Kind::Motorcycle,
        (true, 8) => Kind::Bicycle,
        (true, 9) => Kind::Boat,
        (true, 1) => Kind::Plane,
        (true, 5) => Kind::Helicopter,
        _ => Kind::Other,
    });
    let drives = vehicle == [0; 2] || !api.has(IN_SEAT) || api.ask(IN_SEAT, &[vehicle[0], vehicle[1], u64::from(-1i32 as u32)]) == me;
    Some(Seat { me, vehicle, kind, drives })
}

/// State of the roof as reported by the title.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Word {
    /// There is no roof.
    None,
    Up,
    Down,
}

/// Results of the three natives: the vehicle has a roof; the roof folds; its state (index into [`STATES`]).
type Says = (bool, bool, u32);

fn says(api: &Api, vehicle: [u64; 2]) -> Option<Says> {
    let [a, b] = vehicle;
    if vehicle == [0; 2] || ![HAS_ROOF, FOLDS, STATE].iter().all(|&id| api.has(id)) {
        return None;
    }
    let state = api.ask(STATE, &[a, b])[0] as u32;
    let [has, folds] = [api.ask(HAS_ROOF, &[a, b]), api.ask(FOLDS, &[a, b, 0])].map(|r| r[0] & 0xFF != 0);
    (state < STATES.len() as u32).then_some((has, folds, state))
}

/// While the roof is moving, its previous state is kept: it counts as open only when fully down, and as closed only
/// when fully up.
fn means((has, folds, state): Says, was: Option<Word>) -> Word {
    match state {
        2 | 6 if folds => Word::Down,
        1 | 3 | 4 if folds => was.unwrap_or(Word::Up),
        _ if has => Word::Up,
        _ => Word::None,
    }
}

/// Whether precipitation reaches the player. `rays`: whether the rays reach the sky; `proven`: the rays have detected a
/// roof before, so that a miss is reliable. The state reported by the title is of no use for boats, planes and
/// helicopters. In a car it takes priority, in particular a reported roof: only a passenger may sit outside of it (the
/// bed of a pickup).
fn open(kind: Kind, word: Option<Word>, rays: Option<bool>, proven: bool, drives: bool) -> bool {
    let sky = proven && rays == Some(true);
    match (kind, word) {
        (Kind::Motorcycle | Kind::Bicycle, _) | (Kind::Other, Some(Word::Down)) => true,
        (Kind::Other, Some(Word::None)) | (Kind::Boat, _) => rays != Some(false),
        (Kind::Other, Some(Word::Up)) => sky && !drives,
        (Kind::Other, None) | (Kind::Plane | Kind::Helicopter, _) => sky,
    }
}

/// Whether nothing is above the occupied seat, by the title's data alone and without delay (passing.rs).
pub(crate) fn bare(api: &Api, seat: &Seat) -> bool {
    open(seat.kind, says(api, seat.vehicle).map(|says| means(says, None)), None, false, seat.drives)
}

/// Results of the rays cast above the player's head.
struct Rays {
    /// For each position: whether a ray from below and a ray from above hit something.
    hits: [[bool; 2]; PLACES],
    /// Index of the next ray, and number of rays with a result so far.
    next: usize,
    answers: usize,
    /// Whether the sky is visible (None: not known yet); and the current result, with the time for which it has been
    /// stable (s).
    sky: Option<bool>,
    leans: (Option<bool>, f32),
}

impl Rays {
    const NEW: Self = Self { hits: [[false; 2]; PLACES], next: 0, answers: 0, sky: None, leans: (None, 0.0) };

    /// Casts the next ray. A ray from below can start inside the roof and miss it, a ray from above cannot, so both are
    /// used.
    fn ask(&mut self, api: &Api, me: [u64; 2], from: [f32; 3]) {
        let (place, above) = (self.next / 2, self.next % 2 == 1);
        let (y, x) = (std::f32::consts::TAU * place as f32 / PLACES as f32).sin_cos();
        let [low, high] = [from[2], from[2] + HIGH];
        let (z, to) = if above { (high, low) } else { (low, high) };
        // The ray ignores only the player, not the vehicle.
        if let Some(hit) = crate::cover::ray(api, [from[0] + x * RING, from[1] + y * RING, z], to, me, STOPS) {
            self.hits[place][usize::from(above)] = hit.is_some();
            self.next = (self.next + 1) % (2 * PLACES);
            self.answers += 1;
        }
    }

    fn covered(&self) -> usize {
        self.hits.iter().filter(|h| h[0] || h[1]).count()
    }

    fn step(&mut self, dt: f32) {
        let now = match self.covered() {
            _ if self.answers < 2 * PLACES => None,
            0..=BARS => Some(true),
            TOP.. => Some(false),
            _ => None,
        };
        if now != self.leans.0 {
            self.leans = (now, 0.0);
        }
        self.leans.1 += dt.clamp(0.0, 0.1);
        if now.is_some() && self.leans.1 >= STEADY {
            self.sky = now;
        }
    }
}

pub(crate) struct Top {
    /// The seat to which this state applies.
    seat: Option<Seat>,
    says: Option<Says>,
    word: Option<Word>,
    rays: Rays,
    /// The rays have detected a roof at least once, in any vehicle.
    proven: bool,
    open: bool,
    /// Whether the player's head joint is known, and its last known height above the player's centre.
    joint: bool,
    head: f32,
    /// The state last written to the log, and the number of entries.
    told: Option<(Option<Word>, Option<bool>, bool)>,
    lines: u32,
}

impl Top {
    pub(crate) const NEW: Self =
        Self { seat: None, says: None, word: None, rays: Rays::NEW, proven: false, open: false, joint: false, head: f32::NAN, told: None, lines: 0 };

    /// Resets the state, on foot or without precipitation.
    pub(crate) fn rest(&mut self) {
        if self.seat.is_some() {
            *self = Self { proven: self.proven, lines: self.lines, ..Self::NEW };
        }
    }

    /// Whether precipitation reaches the player, as last determined.
    pub(crate) fn open(&self) -> bool {
        self.open
    }

    /// Updates the state reported by the title; called about ten times per second.
    pub(crate) fn look(&mut self, api: &Api, seat: Seat) {
        if self.seat != Some(seat) {
            self.rest();
            self.joint = [BONE_INDEX, BONE_COORDS].iter().all(|&id| api.has(id)) && api.ask(BONE_INDEX, &[seat.me[0], seat.me[1], HEAD])[0] as i32 > 0;
        }
        self.seat = Some(seat);
        self.says = says(api, seat.vehicle);
        self.word = self.says.map(|says| means(says, self.word));
        self.decide();
    }

    /// Processes one frame. `from`: the player's centre, if this frame's ray is cast here.
    pub(crate) fn step(&mut self, api: &Api, from: Option<[f32; 3]>, dt: f32) {
        let Some(seat) = self.seat.filter(Self::unsure) else { return };
        if let Some(middle) = from.filter(|at| at.iter().all(|x| x.is_finite())) {
            let head = self.head(api, seat.me, middle);
            self.rays.ask(api, seat.me, head);
        }
        self.rays.step(dt);
        self.proven |= self.rays.sky == Some(false);
        self.decide();
    }

    /// Whether the vehicle can have a roof at all: motorcycles and bicycles cannot.
    pub(crate) fn unsure(seat: &Seat) -> bool {
        !matches!(seat.kind, Kind::Motorcycle | Kind::Bicycle)
    }

    fn decide(&mut self) {
        self.open = self.seat.is_some_and(|s| open(s.kind, self.word, self.rays.sky, self.proven, s.drives));
    }

    /// Starting point of the rays.
    fn head(&mut self, api: &Api, me: [u64; 2], [x, y, z]: [f32; 3]) -> [f32; 3] {
        if self.joint {
            let [xy, high] = api.ask(BONE_COORDS, &[me[0], me[1], HEAD, 0, 0]);
            let at = [xy as u32, (xy >> 32) as u32, high as u32].map(f32::from_bits);
            self.head = at[2] - z;
            if (at[0] - x).hypot(at[1] - y) < 1.0 && (0.2..1.2).contains(&self.head) {
                return [at[0], at[1], at[2] + CROWN];
            }
        }
        [x, y, z + SITTING]
    }

    /// For the log: the results of both sources, and the resulting state.
    pub(crate) fn tells(&self) -> String {
        let Some(seat) = self.seat.filter(Self::unsure) else { return String::new() };
        let seen = |i: usize| self.rays.hits.iter().filter(|h| h[i]).count();
        let sky = match self.rays.sky { Some(true) => "open", Some(false) => "covered", None => "not sure" };
        let word = match (self.word, self.says) {
            (Some(Word::None), Some(_)) => "no roof".into(),
            (Some(_), Some((_, true, state))) => format!("a roof that folds, {}", STATES[state as usize]),
            (Some(_), Some(_)) => "a roof".into(),
            _ => "not known".into(),
        };
        let agree = match (seat.kind, self.word, self.rays.sky) {
            (Kind::Other, Some(word), Some(sky)) if (word != Word::Up) != sky => ", they do not agree",
            _ => "",
        };
        format!(
            "top: rays {sky} ({} of {PLACES} covered, {} from below, {} from above{}), by the title {word}{agree}; {:?}, the player {}, head {:.2} m up: {}",
            self.rays.covered(), seen(0), seen(1), if self.proven { "" } else { "; no top seen yet" }, seat.kind,
            if seat.drives { "drives" } else { "is a passenger" }, self.head, if self.open { "open" } else { "closed" },
        )
    }

    /// The same, but only if something has changed since the last entry.
    pub(crate) fn news(&mut self) -> Option<String> {
        self.seat.filter(Self::unsure)?;
        let now = Some((self.word, self.rays.sky, self.open));
        if self.told == now || self.lines >= 200 {
            return None;
        }
        (self.told, self.lines) = (now, self.lines + 1);
        Some(self.tells())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// Values of the mock title: player seated in a vehicle, driving it, roof present, roof foldable, roof state.
    pub(crate) static SAYS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
    /// An obstacle above the mock vehicle: its extent in x and y, and its height (z).
    pub(crate) type Thing = ([f32; 2], [f32; 2], f32);
    pub(crate) static OVER: Mutex<Vec<Thing>> = Mutex::new(Vec::new());
    /// Nonzero: rays from below miss the obstacles, as if they started inside them.
    static WITHIN: AtomicU32 = AtomicU32::new(0);

    pub(crate) fn title(id: u64, cells: &[u64]) -> Option<[u64; 2]> {
        let says = |i: usize| Some([SAYS[i].load(Relaxed).into(), 0]);
        match id {
            SITS => says(0),
            IN_SEAT => {
                assert_eq!(cells, [9, 1, 0xFFFF_FFFF]);
                Some(if SAYS[1].load(Relaxed) != 0 { [7, 1] } else { [8, 1] })
            }
            HAS_ROOF | STATE => {
                assert_eq!(cells, [9, 1]);
                says(if id == STATE { 4 } else { 2 })
            }
            FOLDS => {
                assert_eq!(cells, [9, 1, 0]);
                says(3)
            }
            _ => None,
        }
    }

    /// Height at which a ray that detects vehicles ends.
    pub(crate) fn ends(x: f32, y: f32, from: f32, to: f32) -> Option<f32> {
        if to > from && WITHIN.load(Relaxed) != 0 {
            return None;
        }
        let over = OVER.lock().unwrap();
        over.iter().find(|t| (t.0[0]..t.0[1]).contains(&x) && (t.1[0]..t.1[1]).contains(&y) && (from.min(to)..from.max(to)).contains(&t.2)).map(|t| t.2)
    }

    const ROOF: Thing = ([-0.8, 0.8], [-1.0, 1.0], 6.0);
    const SEAT: Seat = Seat { me: [7, 1], vehicle: [9, 1], kind: Kind::Other, drives: true };

    fn is(says: [u32; 3], over: &[Thing]) {
        SAYS[2..].iter().zip(says).for_each(|(to, is)| to.store(is, Relaxed));
        *OVER.lock().unwrap() = over.to_vec();
    }

    fn api() -> Api {
        crate::vh::fake::game(Box::new(|id, cells| title(id, cells).or_else(|| crate::cover::tests::title(id, cells))))
    }

    /// Simulates `seconds` at 30 fps, a ray every other frame, the player's centre 5 m up: whether it is open then.
    fn runs(top: &mut Top, api: &Api, seat: Seat, seconds: f32) -> bool {
        for i in 0..(seconds * 30.0) as usize {
            if i % 3 == 0 {
                top.look(api, seat);
            }
            top.step(api, (i % 2 == 0).then_some([0.0, 0.0, 5.0]), 1.0 / 30.0);
        }
        top.open()
    }

    #[test]
    fn a_top_goes_down_and_up_again() {
        let api = api();
        let mut top = Top::NEW;
        // Closed from the first check on, and still closed once the rays have detected the roof.
        is([1, 1, 0], &[ROOF]);
        assert!(!runs(&mut top, &api, SEAT, 0.1) && !runs(&mut top, &api, SEAT, 3.0));
        assert_eq!((top.rays.sky, top.proven, top.rays.hits), (Some(false), true, [[true; 2]; 5]));
        assert!(top.news().unwrap().starts_with("top: rays covered (5 of 5 covered, 5 from below, 5 from above), by the title a roof that folds, up; Other, the player drives"));
        assert_eq!(top.news(), None, "once");
        // Roof folding down: the rays no longer detect it above the player, still closed. Fully down: open immediately.
        is([1, 1, 1], &[]);
        assert!(!runs(&mut top, &api, SEAT, 3.0));
        assert!(top.news().unwrap().contains("rays open (0 of 5 covered, 0 from below, 0 from above), by the title a roof that folds, going down, they do not agree"));
        is([1, 1, 2], &[]);
        assert!(runs(&mut top, &api, SEAT, 0.1));
        assert!(top.news().unwrap().ends_with(": open"));
        // Roof closing: open until it is fully up.
        is([1, 1, 3], &[ROOF]);
        assert!(runs(&mut top, &api, SEAT, 3.0));
        is([1, 1, 0], &[ROOF]);
        assert!(!runs(&mut top, &api, SEAT, 0.1));
        // The collision model of the roof may remain in place: the state reported by the title takes priority.
        is([1, 1, 2], &[ROOF]);
        assert!(runs(&mut top, &api, SEAT, 3.0));
        // The player enters while the roof is moving: closed until the state is known.
        assert_eq!([1, 3, 4].map(|s| means((true, true, s), None)), [Word::Up; 3]);
        assert_eq!((means((true, true, 6), None), means((true, true, 5), None), means((false, true, 2), None)), (Word::Down, Word::Up, Word::Down));
        is([0; 3], &[]);
    }

    #[test]
    fn bars_are_no_roof() {
        let api = api();
        // An 8 cm bar across, along or beside the player's head, at any position; and two crossing bars.
        for i in -30..=30 {
            let at = i as f32 / 100.0;
            for bar in [([-2.0, 2.0], [at, at + 0.08], 6.0), ([at, at + 0.08], [-2.0, 2.0], 6.0)] {
                let mut top = Top::NEW;
                top.proven = true;
                is([0, 0, 0], &[bar]);
                assert!(runs(&mut top, &api, SEAT, 3.0) && top.rays.sky == Some(true), "{at}: {:?}", top.rays.hits);
            }
        }
        // The title reports no roof, but there is a canopy (a golf cart): the rays take priority.
        let mut top = Top::NEW;
        is([0, 0, 0], &[ROOF]);
        assert!(runs(&mut top, &api, SEAT, 0.5));
        assert!(!runs(&mut top, &api, SEAT, 2.0));
        // An object passes above the player for half a second: no effect.
        is([0, 0, 0], &[]);
        assert!(runs(&mut top, &api, SEAT, 3.0));
        is([0, 0, 0], &[ROOF]);
        assert!(runs(&mut top, &api, SEAT, 0.5));
        is([0, 0, 0], &[]);
        assert!(runs(&mut top, &api, SEAT, 3.0));
    }

    #[test]
    fn a_closed_car_stays_closed() {
        let api = api();
        // No ray detects the roof, with or without an earlier detection: the player drives, the title reports a roof.
        for proven in [false, true] {
            let mut top = Top { proven, ..Top::NEW };
            is([1, 0, 0], &[]);
            assert!(!runs(&mut top, &api, SEAT, 5.0));
            // A passenger in the bed of a pickup is in the open, but only if the rays have detected a roof before.
            assert_eq!(runs(&mut top, &api, Seat { drives: false, ..SEAT }, 5.0), proven);
        }
        // Rays from below start inside the roof: those from above still detect it.
        WITHIN.store(1, Relaxed);
        is([1, 0, 0], &[ROOF]);
        let mut top = Top::NEW;
        assert!(!runs(&mut top, &api, Seat { drives: false, ..SEAT }, 5.0));
        assert_eq!((top.rays.hits, top.proven), ([[false, true]; 5], true));
        WITHIN.store(0, Relaxed);
        is([0; 3], &[]);
    }

    #[test]
    fn others_go_by_the_rays() {
        let api = api();
        let of = |kind: Kind, over: &[Thing], proven: bool| {
            let mut top = Top { proven, ..Top::NEW };
            is([1, 0, 0], over);
            let seat = Seat { kind, ..SEAT };
            [runs(&mut top, &api, seat, 0.1), runs(&mut top, &api, seat, 3.0)]
        };
        // A motorcycle needs no rays; a boat is open unless a cabin is detected; a helicopter is closed until the rays
        // reach the sky, and stays closed if they have never detected a roof.
        assert_eq!([Kind::Motorcycle, Kind::Bicycle].map(|k| of(k, &[ROOF], true)), [[true; 2]; 2]);
        assert_eq!((of(Kind::Boat, &[], false), of(Kind::Boat, &[ROOF], false)), ([true; 2], [true, false]));
        assert_eq!((of(Kind::Helicopter, &[ROOF], true), of(Kind::Helicopter, &[], true), of(Kind::Helicopter, &[], false)), ([false; 2], [false, true], [false; 2]));
        assert_eq!(of(Kind::Plane, &[], true), [false, true]);
        // The natives are not available: the rays alone decide.
        assert!(!open(Kind::Other, None, Some(true), false, true) && open(Kind::Other, None, Some(true), true, true) && !open(Kind::Other, None, None, true, true));
        is([0; 3], &[]);
    }

    #[test]
    fn a_passenger_does_not_walk() {
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            PLAYER_PED_ID => Some([7, 1]),
            VEHICLE_USING => Some([9, 1]),
            _ => title(id, cells),
        }));
        crate::title::as_if(false, (0, 0), [None; 2]);
        let of = |sits: u32, drives: u32| {
            (SAYS[0].store(sits, Relaxed), SAYS[1].store(drives, Relaxed));
            seat(&api)
        };
        assert_eq!((of(0, 0), of(1, 0)), (None, Some(Seat { drives: false, ..SEAT })));
        crate::title::as_if(true, (0, 0), [None; 2]);
        assert_eq!(of(0, 1).map(|s| (s.vehicle, s.drives)), Some(([9, 1], true)));
        crate::title::as_if(false, (0, 0), [None; 2]);
        of(0, 0);
    }

    #[test]
    fn the_rays_begin_at_the_head() {
        static JOINT: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);
        let api = crate::vh::fake::game(Box::new(|id, cells| match id {
            BONE_INDEX => Some([u64::from(cells == [7, 1, HEAD]), 0]),
            BONE_COORDS => {
                assert_eq!(cells, [7, 1, HEAD, 0, 0]);
                let [x, y, z] = JOINT.lock().unwrap().map(|x| u64::from(x.to_bits()));
                Some([x | y << 32, z])
            }
            _ => title(id, cells),
        }));
        let mut top = Top::NEW;
        top.look(&api, SEAT);
        let mut at = |joint: [f32; 3]| {
            *JOINT.lock().unwrap() = joint;
            top.head(&api, [7, 1], [10.0, 20.0, 5.0]).map(|x| (x * 100.0).round() / 100.0)
        };
        assert_eq!(at([10.2, 19.9, 5.5]), [10.2, 19.9, 5.65]);
        // Position not near the player, or not a number: the point above the player's centre is used.
        for wrong in [[0.0; 3], [10.0, 20.0, 4.0], [f32::NAN; 3]] {
            assert_eq!(at(wrong), [10.0, 20.0, 5.75]);
        }
    }
}
