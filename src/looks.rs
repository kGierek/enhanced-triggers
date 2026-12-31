//! Script side of the haptics for binoculars, cameras, the phone's camera and the scopes of guns, polled once per frame.
//! Events: the item is lifted to the eyes or lowered, the zoom passes a detent or reaches an end, a lens or a vision mode
//! is switched, a photograph is taken. haptics/small.rs generates the haptics; there are none while the zoom is at rest.
//!
//! The zoom position is derived from the field of view of the rendered picture. For a scope it is the zoom of the title's
//! aiming camera, from 0 to 1, as the field of view also changes with a shot or the aim itself. Of a scope only the zoom
//! is felt: the title keeps it while the scope is lowered, resets it for the last frames of that, and has haptics of its
//! own for raising and lowering a gun. Its detents are felt at the clicks of its ring in the title's sound, if there are any (haptics/small.rs).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::haptics::small::{Does, Look, does_since};
use crate::small::tell;
use crate::vh::Api;

/// _IS_WEAPON_BINOCULARS and _IS_WEAPON_CAMERA (weapon hash) -> bool; and the weapon hash of the binoculars.
const GLASSES: [u64; 2] = [0x895E_AD20_37AC_DCF1, 0x23E4_6AC6_F4B2_895F];
const BINOCULARS: u32 = 0xA120_AF7B;
/// IS_FIRST_PERSON_AIM_CAM_ACTIVE () -> bool: the player looks through the item, as through a gun's scope (magic.rs).
const AT_THE_EYES: u64 = 0xB491_3DED_09CE_CB3A;
/// _IS_CELL_CAM_ACTIVE_FOR_PED (ped) -> bool: the phone's camera is active.
const PHONES: u64 = 0xE2EB_7E2E_B1B8_BA6C;
/// GET_FINAL_RENDERED_CAM_FOV () -> float: field of view of the rendered picture, in degrees (watch.rs).
const WIDTH: u64 = 0xE1AF_7095_FB50_8868;
/// GET_USINGNIGHTVISION and GET_USINGSEETHROUGH () -> bool.
const VISIONS: [u64; 2] = [0x52AB_E06D_336C_E110, 0x0B15_CA92_A285_6813];
/// BEGIN_TAKE_HIGH_QUALITY_PHOTO () -> bool: called by the game's scripts when a photograph is taken.
const PHOTO: u64 = 0x5FE4_CB1E_5EA4_003F;
/// _GET_CAMERA_AIM_ZOOM_BLEND () -> float: zoom of the aiming camera, from 0 (zoomed out) to 1. It changes continuously,
/// at its highest speed over the whole range in 0.52 s.
const BLEND: u64 = 0x026A_E368_7124_01DA;
/// GET_CONTROL_NORMAL (pad 0, control) -> float (shot.rs); INPUT_AIM; and the controls of the zoom, by the hashes of
/// their names: INPUT_SNIPER_ZOOM, and INPUT_SNIPER_ZOOM_IN and _OUT, each plain and with the suffixes _ONLY, _SECONDARY
/// and _ALTERNATE.
const NORMAL: u64 = 0xACD8_4A9C_13C3_6472;
const AIM: u64 = 0xF84F_A74F;
const TURNERS: [u32; 9] = [0x316D_6D3B, 0x2FA1_7CC3, 0x47C3_9B18, 0x423E_DF7F, 0xD3B2_C54D, 0x8912_502D, 0xB838_B414, 0x9D83_806F, 0x5836_819D];
/// Minimum value at which a control counts as operated.
const PUSHED: f32 = 0.3;

/// What the player looks through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Through {
    Nothing,
    /// The item with this weapon hash, at the player's eyes.
    Glass(u32),
    /// The phone, held in front of the player.
    Phone,
    /// The scope of the gun with this weapon hash.
    Scope(u32),
}
use Through::*;

/// The state read in one frame.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seen {
    /// Time of the frame (s).
    at: f64,
    through: Through,
    /// Field of view (degrees), and the zoom of the aiming camera (0 to 1; None: not known).
    wide: f32,
    blend: Option<f32>,
    /// Whether the item is in use: not while the player lowers the scope or reloads the gun.
    used: bool,
    /// Active [`VISIONS`], one bit each, and the number of photographs taken.
    visions: u8,
    photos: u32,
}

/// A movement of the zoom: its start time (s), its start position (detents, and as the zoom of the aiming camera), its
/// direction (1 zooms in), and its highest speed (detents/s); whether it has passed a detent, and whether it is a single
/// step of a scope with fixed steps.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Turn {
    since: f64,
    from: f32,
    blend: Option<f32>,
    way: f32,
    pace: f32,
    ticked: bool,
    step: bool,
}

/// A change of the zoom within one frame: its time (s), the position before it (detents), and the event that is reported
/// once the item has remained in use for [`HELD`].
#[derive(Clone, Copy, PartialEq, Debug)]
struct Jump {
    at: f64,
    from: f32,
    what: Look,
}

struct Looks {
    through: Through,
    /// Since when this has been the case (s), and the time of a frame in which another camera was active.
    since: f64,
    blinks: Option<f64>,
    /// The state of the last frame; whether the picture has settled since the item was lifted, and for how many frames
    /// it has been at rest.
    seen: Seen,
    settled: bool,
    rests: u8,
    /// Zoom position (detents) and its time (s), position of the last detent passed, and time of the last tick (s).
    zoom: f32,
    when: f64,
    catch: f32,
    ticked: f64,
    turn: Option<Turn>,
    jump: Option<Jump>,
    /// The end positions of the zoom known for this item, zoomed out and in, and whether the zoom is at an end whose
    /// stop has been reported.
    ends: [Option<f32>; 2],
    of: Through,
    ended: bool,
    /// When the scripts last requested a photograph (s).
    shot: f64,
}

/// Ratio of the fields of view at two adjacent detents.
const CATCH: f32 = 1.07;
/// Minimum interval between two ticks (s): with a fast zoom, only every second or third detent is reported. A detent
/// passed longer ago than `OVER` (s) is omitted, as the game was stalled.
const APART: f64 = 0.045;
const OVER: f64 = 0.12;
/// The zoom is at rest if it moves by less than `RESTS` per frame (detents), or by less than the share `SLOWS` of its
/// highest speed.
const RESTS: f32 = 0.03;
const SLOWS: f32 = 0.12;
/// The field of view also changes while the item is lifted. This is not a zoom: changes are ignored until the picture
/// has been at rest for two frames, or for this long (s).
const SETTLES: f64 = 0.6;
/// A change within one frame above both values, in detents and in detents/s, is a change of the lens or a zoom with
/// fixed steps, not a continuous zoom.
const JUMPS: f32 = 3.5;
const TOO_FAST: f64 = 50.0;
/// As an item is lowered, its zoom changes within one frame as well, 70 to 90 ms before the title reports the end of its
/// use. Such a change is therefore reported only if the item is still in use after this time (s).
const HELD: f64 = 0.12;
/// Number of detents over the whole range of a scope's zoom; a change of this many within one frame, and a movement faster
/// than this (detents/s; 1.6 times the highest speed of a continuous zoom), are one step of a scope with fixed steps.
const NOTCHES: f32 = 8.0;
const NOTCH_JUMPS: f32 = 1.5;
const NOTCH_FAST: f64 = 25.0;
/// As [`RESTS`], for a scope: the zoom of the aiming camera is exact.
const NOTCH_RESTS: f32 = 0.002;
/// Minimum change of the aiming camera's zoom in a movement that ends at its limit.
const MOVED: f32 = 0.02;
/// End of the zoom: it stops although a control is still operated, after a movement of at least `LONG` (s) and `FAR`
/// (detents). A step of a zoom with fixed steps takes less time. A known end is reached within `THERE` and left beyond
/// `LEAVES` (detents).
const LONG: f64 = 0.35;
const FAR: f32 = 1.0;
const THERE: f32 = 0.1;
const LEAVES: f32 = 0.5;
/// The scripts may request a photograph in every frame until it is taken. Requests at most this far apart count as one
/// (s).
const ONE_PHOTO: f64 = 0.6;

impl Looks {
    const NEW: Self = Self {
        through: Nothing,
        since: 0.0,
        blinks: None,
        seen: Seen { at: 0.0, through: Nothing, wide: 0.0, blend: None, used: true, visions: 0, photos: 0 },
        settled: false,
        rests: 0,
        zoom: 0.0,
        when: 0.0,
        catch: 0.0,
        ticked: 0.0,
        turn: None,
        jump: None,
        ends: [None; 2],
        of: Nothing,
        ended: false,
        shot: -9.0,
    };

    /// One frame. `pushed`: whether a control of the zoom is operated; `says` receives each event and how long ago it
    /// happened (s).
    fn step(&mut self, now: Seen, pushed: impl FnOnce() -> bool, mut says: impl FnMut(Look, f32)) {
        if now.through == Nothing && self.through != Nothing && self.blinks.is_none() {
            // The title switches between its cameras: a single frame without the item does not end the use of it.
            self.blinks = Some(now.at);
            return;
        }
        let ago = self.blinks.take().map_or(0.0, |at| now.at - at);
        let was = std::mem::replace(&mut self.seen, now);
        if now.through != self.through {
            if matches!(self.through, Glass(_)) {
                says(Look::Lowers, ago as f32);
            }
            // A phone is not held to the eyes.
            if matches!(now.through, Glass(_)) {
                says(Look::Lifts, 0.0);
            }
            if now.through != Nothing && now.through != self.of {
                let ends = if matches!(now.through, Scope(_)) { [Some(0.0), Some(NOTCHES)] } else { [None; 2] };
                (self.of, self.ends, self.ended) = (now.through, ends, false);
            }
            (self.through, self.since, self.settled, self.rests, self.turn, self.jump) = (now.through, now.at, false, 0, None, None);
            return;
        }
        if now.through == Nothing {
            return;
        }
        let photo = now.photos != was.photos && now.at - std::mem::replace(&mut self.shot, now.at) > ONE_PHOTO;
        let scope = matches!(now.through, Scope(_));
        if (photo || now.visions != was.visions) && !scope {
            says(Look::Clicks, 0.0);
        }
        if let Some(zoom) = if scope { now.blend.map(|zoom| NOTCHES * zoom.clamp(0.0, 1.0)) } else { zoom(now.wide) } {
            self.turns(&now, was.blend, zoom, pushed, says);
        }
    }

    /// Whether a position (detents) is at a known end of the zoom.
    fn at_end(&self, zoom: f32, within: f32) -> bool {
        self.ends.iter().flatten().any(|end| (zoom - end).abs() < within)
    }

    /// Updates the zoom position (detents). `blend`: the zoom of the aiming camera in the previous frame.
    fn turns(&mut self, now: &Seen, blend: Option<f32>, zoom: f32, pushed: impl FnOnce() -> bool, mut says: impl FnMut(Look, f32)) {
        let (at, scope) = (now.at, matches!(now.through, Scope(_)));
        let (last, took) = (std::mem::replace(&mut self.zoom, zoom), at - std::mem::replace(&mut self.when, at));
        let by = zoom - last;
        // The detents of a scope have fixed positions, evenly between its ends.
        let (nearest, rests) = if scope { (zoom.round(), NOTCH_RESTS) } else { (zoom, RESTS) };
        if !now.used {
            (self.settled, self.rests, self.turn, self.jump) = (false, 0, None, None);
        }
        if !self.settled {
            self.rests = if by.abs() < rests { self.rests + 1 } else { 0 };
            self.settled = now.used && (self.rests >= 2 || at - self.since >= SETTLES);
            self.catch = nearest;
            return;
        }
        let (jumps, fast) = if scope { (NOTCH_JUMPS, NOTCH_FAST) } else { (JUMPS, TOO_FAST) };
        if by.abs() > jumps && f64::from(by.abs()) > fast * took {
            (self.catch, self.turn, self.ended) = (nearest, None, self.at_end(zoom, THERE));
            let what = if scope && self.ended { Look::Stops } else { Look::Clicks };
            // Back to the position before the last jump: another picture was shown for a moment.
            let back = self.jump.is_some_and(|jump| (zoom - jump.from).abs() < LEAVES);
            self.jump = (!back).then_some(Jump { at, from: last, what });
            return;
        }
        if let Some(jump) = self.jump {
            self.catch = nearest;
            if at - jump.at >= HELD {
                self.jump = None;
                says(jump.what, (at - jump.at) as f32);
            }
            return;
        }
        let (way, pace) = (by.signum(), by.abs() / (took as f32).max(1e-3));
        let mut turn = match self.turn {
            Some(turn) if turn.way == way => Turn { pace: turn.pace.max(pace), ..turn },
            _ => Turn { since: at - took, from: last, blend, way, pace, ticked: false, step: false },
        };
        let quick = scope && f64::from((zoom - turn.from).abs()) > NOTCH_FAST * (at - turn.since);
        // All detents passed since the last frame, their times interpolated between the two frames.
        while (zoom - self.catch).abs() >= 1.0 {
            self.catch += (zoom - self.catch).signum();
            let ago = took * f64::from(((zoom - self.catch) / by).clamp(0.0, 1.0));
            // At the end of a scope's zoom only the stop is felt.
            if scope && self.at_end(self.catch, THERE) {
                continue;
            }
            turn.step |= quick && !turn.ticked;
            let what = if !turn.step { Look::Turns } else if !turn.ticked { Look::Clicks } else { continue };
            turn.ticked = true;
            if ago < OVER && at - ago - self.ticked >= APART {
                self.ticked = at - ago;
                says(what, ago as f32);
            }
        }
        if by.abs() < rests.max(self.turn.map_or(0.0, |t| SLOWS * t.pace * took as f32)) {
            if let Some(turn) = self.turn.take()
                && !self.ended
            {
                let end = &mut self.ends[usize::from(turn.way > 0.0)];
                let long = at - took - turn.since >= LONG && (zoom - turn.from).abs() >= FAR;
                // The zoom of the aiming camera has changed, and is at its limit.
                let limit = now.blend.zip(turn.blend).is_some_and(|(is, was)| (is <= 0.0 || is >= 1.0) && (is - was).abs() > MOVED);
                if limit || end.is_some_and(|end| (zoom - end).abs() < THERE) || long && pushed() {
                    (*end, self.ended) = (Some(zoom), true);
                    // It reached the end by the previous frame.
                    says(Look::Stops, took as f32);
                }
            }
            return;
        }
        self.turn = Some(turn);
        self.ended &= self.at_end(zoom, LEAVES);
    }
}

/// Zoom position (detents) for a field of view (degrees), and the inverse. None: not a valid picture.
fn zoom(wide: f32) -> Option<f32> {
    (0.5..WIDEST).contains(&wide).then(|| (WIDEST / wide).ln() / CATCH.ln())
}

fn width(zoom: f32) -> f32 {
    WIDEST / CATCH.powf(zoom)
}
/// Largest field of view (degrees), at position 0.
const WIDEST: f32 = 170.0;

/// Number of photographs requested by the scripts.
static PHOTOS: AtomicU32 = AtomicU32::new(0);

/// Runs on the game's threads and only counts.
unsafe extern "C" fn takes(_: u64, _: *const u64, _: i32, _: *const u64) {
    PHOTOS.fetch_add(1, Relaxed);
}

/// Whether the item with this hash is one to look through. The title is queried once per item.
fn glass(api: &Api, thing: u32) -> bool {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let last = LAST.load(Relaxed);
    if last as u32 == thing {
        return last >> 32 != 0;
    }
    let is = thing == BINOCULARS || GLASSES.iter().any(|&id| api.has(id) && api.ask(id, &[thing.into()])[0] & 0xFF != 0);
    LAST.store(u64::from(thing) | u64::from(is) << 32, Relaxed);
    is
}

/// Registers for the photographs. Also called in the script's first frame (lib.rs).
pub(crate) fn listen(api: &Api) {
    let _ = api.has(PHOTO) && api.watch(PHOTO, takes);
}

/// Called by the script once per frame while these effects are enabled.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    static LOOKS: Mutex<Looks> = Mutex::new(Looks::NEW);
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    /// When the callback for photographs was last registered (ms, from 1 on). The registration is repeated every 10 s,
    /// as a reload of the script host discards it.
    static HEARS: AtomicU64 = AtomicU64::new(0);
    let at = BEGAN.elapsed().as_secs_f64();
    let ms = (at * 1000.0) as u64 + 1;
    if HEARS.load(Relaxed) == 0 || ms - HEARS.load(Relaxed) >= 10_000 {
        HEARS.store(ms, Relaxed);
        listen(api);
    }
    let flag = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, cells)[0] & 0xFF != 0;
    let number = |id: u64, cells: &[u64]| api.has(id).then(|| f32::from_bits(api.ask(id, cells)[0] as u32));
    let (thing, gun) = crate::title::gun();
    let holds = thing != 0 && glass(api, thing);
    let eyes = (holds || gun && !crate::title::driving()) && flag(AT_THE_EYES, &[]);
    let through = match () {
        _ if holds && eyes => Glass(thing),
        _ if flag(PHONES, &player) => Phone,
        _ if eyes => Scope(thing),
        _ => Nothing,
    };
    let mut seen = Seen { at, through, wide: 0.0, blend: None, used: true, visions: 0, photos: PHOTOS.load(Relaxed) };
    if through != Nothing {
        seen.wide = number(WIDTH, &[]).unwrap_or(0.0);
        seen.blend = number(BLEND, &[]).filter(|zoom| zoom.is_finite());
        seen.visions = VISIONS.iter().rev().fold(0, |all, &id| all << 1 | u8::from(flag(id, &[])));
    }
    if matches!(through, Scope(_)) {
        crate::haptics::small::scoped();
        seen.used = number(NORMAL, &[0, AIM]).is_none_or(|aims| aims > 0.0) && !crate::ammo::loading();
    }
    let pushed = || TURNERS.iter().any(|&of| number(NORMAL, &[0, of.into()]).is_some_and(|by| by.abs() > PUSHED));
    let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
    let (was, turn) = (looks.through, looks.turn);
    looks.step(seen, pushed, |what, ago| {
        does_since(Does::Looks(what), ago);
        if what != Look::Turns {
            tell(format_args!("{what:?}: {through:X?}, {:.2} degrees, zoom {:.2?}, visions {}, {} photographs", seen.wide, seen.blend, seen.visions, seen.photos));
        }
    });
    if crate::haptics::measure::ON {
        logs(api, &looks, was, turn, seen, holds, pushed);
    }
}

/// Diagnostic builds: records which of the title's sounds coincide with the use of the item (with IS_AIM_CAM_ACTIVE as
/// bit 2), and reports each movement of the zoom.
fn logs(api: &Api, looks: &Looks, was: Through, turn: Option<Turn>, seen: Seen, holds: bool, pushed: impl Fn() -> bool) {
    static TURNED: AtomicU32 = AtomicU32::new(0);
    if looks.turn.is_some() && turn.is_none() {
        TURNED.fetch_add(1, Relaxed);
    }
    let thing = if holds { crate::title::gun().0 } else { 0 };
    let aims = api.ask(0x46F6_1F88_9670_BA90, &[])[0] & 0xFF != 0;
    let state = u32::from(holds) | u32::from(looks.through != Nothing) << 1 | u32::from(aims) << 2 | TURNED.load(Relaxed) << 4;
    let scope = [looks.through, was].iter().any(|through| matches!(through, Scope(_)));
    if !scope && (holds || looks.through != Nothing || was != Nothing) {
        crate::haptics::probe::looks([state, thing]);
    }
    if let (Some(turn), None) = (turn, looks.turn) {
        let l2 = f32::from_bits(api.ask(NORMAL, &[0, AIM])[0] as u32);
        let (long, far) = (seen.at - turn.since, looks.zoom - turn.from);
        if scope {
            tell(format_args!(
                "the zoom of a scope went from {:.2?} to {:.2?} in {long:.2} s, {far:.1} catches, {:.1} a second at most; {:.2} degrees, one step {}, L2 {l2:.2}, at an end {}",
                turn.blend, seen.blend, turn.pace, seen.wide, turn.step, looks.ended,
            ));
            return;
        }
        tell(format_args!(
            "the zoom went from {:.2} to {:.2} degrees in {long:.2} s, {far:.1} catches, {:.1} a second at most; zoom {:.2?} to {:.2?}, pushed {}, L2 {l2:.2}, at an end {}, ends {:?}",
            width(turn.from), seen.wide, turn.pace, turn.blend, seen.blend, pushed(), looks.ended, looks.ends.map(|end| end.map(width)),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GLASS: Through = Glass(BINOCULARS);

    /// Events and their times (s).
    type Felt = Vec<(Look, f64)>;

    /// Simulates the use of an item at `fps` frames per second.
    struct Eyes {
        looks: Looks,
        fps: f64,
        n: u32,
        felt: Felt,
    }

    impl Eyes {
        fn new(fps: f64) -> Self {
            Self { looks: Looks::NEW, fps, n: 0, felt: vec![] }
        }

        fn at(&self) -> f64 {
            1.0 + f64::from(self.n) / self.fps
        }

        fn one(&mut self, through: Through, wide: f32, pushed: bool) {
            self.with(Seen { at: self.at(), through, wide, blend: None, used: true, visions: 0, photos: 0 }, pushed);
        }

        fn with(&mut self, seen: Seen, pushed: bool) {
            self.n += 1;
            let felt = &mut self.felt;
            self.looks.step(seen, || pushed, |what, ago| felt.push((what, seen.at - f64::from(ago))));
        }

        /// Runs for `long` seconds. `wide`: field of view by the time since the call; `pushed`: whether a control of
        /// the zoom is operated.
        fn goes(&mut self, through: Through, long: f64, wide: impl Fn(f64) -> f32, pushed: bool) -> Felt {
            let from = self.at();
            while self.at() < from + long {
                let wide = wide(self.at() - from);
                self.one(through, wide, pushed);
            }
            std::mem::take(&mut self.felt)
        }

        /// The item is lifted, and the picture has settled at this field of view.
        fn up(&mut self, through: Through, wide: f32) -> Felt {
            self.goes(Nothing, 0.3, |_| 45.0, false);
            self.goes(through, 1.0, |s| if s < 0.2 { 45.0 + (wide - 45.0) * (s / 0.2) as f32 } else { wide }, false)
        }
    }

    fn whats(felt: &Felt) -> Vec<Look> {
        felt.iter().map(|f| f.0).collect()
    }

    /// Number of detents between two fields of view.
    fn far(from: f32, to: f32) -> f32 {
        zoom(to).unwrap() - zoom(from).unwrap()
    }

    /// A zoom from one field of view to another at `pace` detents/s.
    fn runs(from: f32, to: f32, pace: f32) -> impl Fn(f64) -> f32 {
        let far = far(from, to);
        move |s| from / CATCH.powf(far.signum() * (pace * s as f32).min(far.abs()))
    }

    #[test]
    fn an_item_is_raised_and_lowered() {
        for fps in [24.0, 27.0, 41.0, 60.0] {
            let mut eyes = Eyes::new(fps);
            let up = eyes.up(GLASS, 21.0);
            assert_eq!(whats(&up), [Look::Lifts], "{fps}: the picture that comes closer by itself is no zoom");
            assert!(eyes.goes(GLASS, 3.0, |s| 21.0 + 0.02 * (9.0 * s as f32).sin(), false).is_empty(), "nothing while it rests");
            // Another camera is active for one frame; then the item is lowered.
            eyes.one(Nothing, 45.0, false);
            assert!(eyes.goes(GLASS, 1.0, |_| 21.0, false).is_empty(), "{fps}");
            let from = eyes.at();
            let down = eyes.goes(Nothing, 1.0, |_| 45.0, false);
            let &[(Look::Lowers, at)] = &down[..] else { panic!("{fps}: {down:?}") };
            assert!((at - from).abs() < 1e-6, "the time of it: {at} {from}");
        }
        // The phone's camera has no contact with the eyes.
        let mut eyes = Eyes::new(30.0);
        assert!(eyes.up(Phone, 60.0).is_empty() && eyes.goes(Nothing, 1.0, |_| 45.0, false).is_empty());
    }

    /// One tick per detent (7%), at the time at which it is passed, not at the time of the frame, and as regular as the
    /// zoom.
    #[test]
    fn each_detent_of_the_zoom_is_reported_when_it_is_passed() {
        for (fps, pace) in [24.0, 27.0, 41.0, 60.0].into_iter().flat_map(|fps| [3.0, 8.0, 15.0, 21.0].map(|pace| (fps, pace))) {
            for (from, to) in [(40.0, 8.0), (8.0, 40.0)] {
                let mut eyes = Eyes::new(fps);
                eyes.up(GLASS, from);
                let all = far(from, to).abs();
                let felt = eyes.goes(GLASS, f64::from(all / pace) + 0.5, runs(from, to, pace), false);
                assert!(felt.iter().all(|f| f.0 == Look::Turns), "{fps} {pace}: {felt:?}");
                assert_eq!(felt.len(), all as usize, "{fps} {pace} from {from} to {to}");
                let apart: Vec<f64> = felt.windows(2).map(|two| two[1].1 - two[0].1).collect();
                assert!(apart.iter().all(|a| (a - f64::from(1.0 / pace)).abs() < 0.004), "{fps} {pace}: {apart:.3?}");
            }
        }
        // A faster zoom has fewer ticks, also at regular intervals.
        for (pace, every) in [(26.0, 2.0), (40.0, 2.0), (47.0, 3.0)] {
            let mut eyes = Eyes::new(27.0);
            eyes.up(GLASS, 40.0);
            let felt = eyes.goes(GLASS, 2.0, runs(40.0, 5.0, pace), false);
            let apart: Vec<f64> = felt.windows(2).map(|two| two[1].1 - two[0].1).collect();
            // The zoom stops within a frame: its last detent is timed as if it had continued.
            let (last, all) = apart.split_last().unwrap();
            assert!(felt.len() > 8 && *last >= APART && all.iter().all(|a| *a >= APART && (a - f64::from(every / pace)).abs() < 0.004), "{pace}: {apart:.3?}");
        }
    }

    /// An oscillation smaller than a detent, or around one, does not cause repeated ticks.
    #[test]
    fn a_zoom_that_trembles_is_not_felt() {
        let mut eyes = Eyes::new(27.0);
        eyes.up(GLASS, 20.0);
        assert!(eyes.goes(GLASS, 5.0, |s| 20.0 * (1.0 + 0.03 * (7.0 * s as f32).sin()), true).is_empty());
        // Three detents in, then back to the start position.
        let of = |by: f32| 20.0 / CATCH.powf(by);
        let felt = eyes.goes(GLASS, 2.0, |s| of(3.2 * (1.0 - (s as f32 * std::f32::consts::PI).cos()) / 2.0), false);
        assert_eq!(felt.len(), 5, "three on the way in, and two of them again on the way out: {felt:?}");
    }

    /// The zoom ends while a control is still operated: one stop, and another one only after the zoom has left the end.
    #[test]
    fn the_zoom_has_a_stop_at_each_end() {
        for fps in [24.0, 27.0, 60.0] {
            let mut eyes = Eyes::new(fps);
            eyes.up(GLASS, 30.0);
            let close = eyes.goes(GLASS, 3.0, runs(30.0, 6.0, 14.0), true);
            let took = f64::from(far(30.0, 6.0) / 14.0);
            let &(Look::Stops, at) = close.last().unwrap() else { panic!("{close:?}") };
            assert_eq!(close.iter().filter(|f| f.0 == Look::Stops).count(), 1, "{fps}: once, for any length of the push");
            let from = close[0].1 - f64::from(1.0 / 14.0);
            assert!((-0.002..1.05 / fps).contains(&(at - from - took)), "{fps}: {} s late", at - from - took);
            // Out and in again: at a known end, no minimum duration applies. Then the other end.
            assert_eq!(whats(&eyes.goes(GLASS, 0.4, runs(6.0, 7.0, 14.0), false)), [Look::Turns]);
            assert_eq!(whats(&eyes.goes(GLASS, 0.4, runs(7.0, 6.0, 14.0), false)), [Look::Turns, Look::Stops]);
            let wide = eyes.goes(GLASS, 4.0, runs(6.0, 40.0, 14.0), true);
            assert_eq!((wide.last().unwrap().0, wide.iter().filter(|f| f.0 == Look::Stops).count()), (Look::Stops, 1));
            // Released between the ends; then lifted again with the zoom at an end.
            assert!(!whats(&eyes.goes(GLASS, 2.0, runs(40.0, 15.0, 14.0), false)).contains(&Look::Stops));
            eyes.goes(GLASS, 3.0, runs(15.0, 6.0, 14.0), true);
            eyes.goes(Nothing, 1.0, |_| 45.0, false);
            assert_eq!(whats(&eyes.up(GLASS, 6.0)), [Look::Lifts], "{fps}");
            assert!(eyes.goes(GLASS, 1.0, |_| 6.0, true).is_empty(), "it stands there already");
        }
    }

    /// A zoom with fixed steps of a quarter of a second, with the control still operated afterwards.
    #[test]
    fn a_step_of_a_zoom_is_no_end() {
        for fps in [24.0, 27.0, 60.0] {
            let mut eyes = Eyes::new(fps);
            eyes.up(GLASS, 32.0);
            for (from, to) in [(32.0, 16.0), (16.0, 8.0), (8.0, 16.0), (16.0, 8.0)] {
                let felt = eyes.goes(GLASS, 0.9, runs(from, to, far(from, to).abs() / 0.25), true);
                assert!((3..=6).contains(&felt.len()) && felt.iter().all(|f| f.0 == Look::Turns), "{fps}: {felt:?}");
            }
            // A change within one frame.
            assert_eq!(whats(&eyes.goes(GLASS, 0.9, |_| 32.0, true)), [Look::Clicks]);
        }
    }

    const SCOPE: Through = Scope(0x2F82_4957);
    /// Highest speed of a scope's zoom, of the whole range per second.
    const FULL: f32 = 1.92;

    impl Eyes {
        /// Runs for `long` seconds with the aiming camera's zoom by the time since the call. `used`: the scope is neither
        /// being lowered nor the gun reloaded. The field of view changes as with a shot.
        fn aims(&mut self, through: Through, long: f64, blend: impl Fn(f64) -> f32, used: bool) -> Felt {
            let from = self.at();
            while self.at() < from + long {
                let s = self.at() - from;
                self.with(Seen { at: self.at(), through, wide: 20.0 + (7.0 * s as f32).sin(), blend: Some(blend(s)), used, visions: 0, photos: 0 }, false);
            }
            std::mem::take(&mut self.felt)
        }

        /// The scope is raised with this zoom.
        fn raises(&mut self, blend: f32) -> Felt {
            self.goes(Nothing, 0.3, |_| 45.0, false);
            self.aims(SCOPE, 1.0, |_| blend, true)
        }
    }

    /// A zoom of the aiming camera from one value to another at `pace` per second.
    fn zooms(from: f32, to: f32, pace: f32) -> impl Fn(f64) -> f32 {
        move |s| if to > from { (from + pace * s as f32).min(to) } else { (from - pace * s as f32).max(to) }
    }

    /// Eight steps over the whole range, the last one of which is the stop; nothing while the zoom is at rest, and
    /// nothing for the field of view.
    #[test]
    fn each_step_of_a_scopes_zoom_is_felt_and_its_ends() {
        for (fps, pace) in [24.0, 30.0, 35.0, 60.0].into_iter().flat_map(|fps| [0.2, 0.9, FULL].map(|pace| (fps, pace))) {
            let mut eyes = Eyes::new(fps);
            assert_eq!(eyes.raises(0.0), []);
            for (from, to) in [(0.0, 1.0), (1.0, 0.0)] {
                let felt = eyes.aims(SCOPE, f64::from(1.0 / pace) + 1.0, zooms(from, to, pace), true);
                assert_eq!(whats(&felt), [&[Look::Turns; 7][..], &[Look::Stops]].concat(), "{fps} {pace} from {from}");
                let apart: Vec<f64> = felt.windows(2).map(|two| two[1].1 - two[0].1).collect();
                let step = f64::from(1.0 / (NOTCHES * pace));
                assert!(apart[..6].iter().all(|a| (a - step).abs() < 0.004), "{fps} {pace}: {apart:.3?}");
                assert!((step - 0.004..step + 1.05 / fps).contains(&apart[6]), "{fps} {pace}: the stop {:.3} s after the last step", apart[6]);
            }
            // A part of the range has steps only, at the same places in both directions.
            assert_eq!(whats(&eyes.aims(SCOPE, 3.5, zooms(0.0, 0.55, pace), true)), [Look::Turns; 4]);
            assert_eq!(whats(&eyes.aims(SCOPE, 3.5, zooms(0.55, 0.30, pace), true)), [Look::Turns; 1]);
            assert_eq!(eyes.aims(SCOPE, 2.0, |s| 0.30 + 0.05 * (9.0 * s as f32).sin(), true), []);
        }
    }

    /// The scope is raised with the zoom that it had. As it is lowered, the title resets the zoom for the last two or
    /// three frames; the same with binoculars, whose picture becomes the usual one.
    #[test]
    fn raising_or_lowering_is_no_zoom() {
        for fps in [24.0, 30.0, 35.0, 60.0] {
            let mut eyes = Eyes::new(fps);
            for zoom in [1.0, 0.4, 0.12, 0.05, 0.0] {
                assert_eq!(eyes.raises(zoom), [], "{fps}: raised at {zoom}");
                assert_eq!(eyes.aims(SCOPE, 0.09, |_| 0.0, false), [], "{fps}: lowered at {zoom}");
                assert_eq!(eyes.goes(Nothing, 1.0, |_| 45.0, false), []);
                // Aimed again before it is down.
                eyes.raises(zoom);
                eyes.aims(SCOPE, 0.09, |_| 0.0, false);
                assert_eq!(eyes.aims(SCOPE, 1.0, |_| zoom, true), [], "{fps}: {zoom}");
            }
            // The title lowers it while L2 is still held.
            eyes.raises(1.0);
            assert_eq!(eyes.aims(SCOPE, 0.09, |_| 0.0, true), []);
            assert_eq!(eyes.goes(Nothing, 1.0, |_| 45.0, false), []);
            // Binoculars.
            assert_eq!(whats(&eyes.up(GLASS, 25.0)), [Look::Lifts]);
            let felt = [eyes.goes(GLASS, 0.09, |_| 47.53, false), eyes.goes(Nothing, 1.0, |_| 45.0, false)].concat();
            assert_eq!(whats(&felt), [Look::Lowers], "{fps}");
        }
    }

    /// Fixed steps, within one frame or within a tenth of a second: one click for each, a stop at the ends.
    #[test]
    fn a_scope_with_fixed_steps_clicks_once_for_each() {
        for fps in [24.0, 30.0, 35.0, 60.0] {
            let mut eyes = Eyes::new(fps);
            eyes.raises(0.0);
            for (to, what) in [(0.33, Look::Clicks), (0.67, Look::Clicks), (1.0, Look::Stops), (0.67, Look::Clicks), (0.33, Look::Clicks), (0.0, Look::Stops)] {
                let from = eyes.at();
                let felt = eyes.aims(SCOPE, 0.6, |_| to, true);
                assert!(whats(&felt) == [what] && (felt[0].1 - from).abs() < 1e-6, "{fps} {to}: {felt:?}, changed at {from}");
            }
            for (from, to) in [(0.0, 0.33), (0.33, 0.67), (0.67, 0.33)] {
                assert_eq!(whats(&eyes.aims(SCOPE, 0.6, zooms(from, to, 3.4), true)), [Look::Clicks], "{fps}: {from} to {to}");
            }
            eyes.aims(SCOPE, 0.6, |_| 0.67, true);
            assert_eq!(whats(&eyes.aims(SCOPE, 0.6, zooms(0.67, 1.0, 3.4), true)), [Look::Clicks, Look::Stops], "{fps}");
        }
    }

    /// The limit of the aiming camera's zoom is the end of the zoom of binoculars, whichever control is used. A value that
    /// does not change with the zoom is none.
    #[test]
    fn the_aiming_cameras_limit_is_the_end_of_the_zoom() {
        for (fps, moves) in [24.0, 30.0, 60.0].into_iter().flat_map(|fps| [(fps, true), (fps, false)]) {
            let mut eyes = Eyes::new(fps);
            eyes.up(GLASS, 25.0);
            let mut to = |from: f32, to: f32| {
                let start = eyes.at();
                while eyes.at() < start + 2.0 {
                    let zoom = zooms(from, to, 1.0)(eyes.at() - start);
                    let wide = 25.0 / 3.2f32.powf(zoom);
                    eyes.with(Seen { at: eyes.at(), through: GLASS, wide, blend: Some(if moves { zoom } else { 0.0 }), used: true, visions: 0, photos: 0 }, false);
                }
                whats(&std::mem::take(&mut eyes.felt)).iter().filter(|what| **what == Look::Stops).count()
            };
            assert_eq!([to(0.0, 0.5), to(0.5, 1.0), to(1.0, 0.3), to(0.3, 0.0)], if moves { [0, 1, 0, 1] } else { [0; 4] }, "{fps} {moves}");
        }
    }

    #[test]
    fn each_switch_and_each_photograph_is_one_click() {
        let mut eyes = Eyes::new(30.0);
        eyes.up(Phone, 60.0);
        let mut felt = |frames: u32, visions: u8, photos: &dyn Fn(u32) -> u32| {
            for n in 0..frames {
                eyes.with(Seen { at: eyes.at(), through: Phone, wide: 60.0, blend: None, used: true, visions, photos: photos(n) }, false);
            }
            whats(&std::mem::take(&mut eyes.felt))
        };
        // The scripts request the photograph for a second.
        assert_eq!(felt(60, 0, &|n| n.min(30)), [Look::Clicks]);
        assert_eq!(felt(30, 0, &|_| 30), []);
        for (visions, photos) in [(0, 31), (1, 31), (2, 31), (0, 31)] {
            assert_eq!(felt(30, visions, &|_| photos), [Look::Clicks], "{visions} {photos}");
        }
        // A photograph taken while nothing is held to the eyes, as in a mission.
        eyes.goes(Nothing, 0.5, |_| 45.0, false);
        eyes.with(Seen { at: eyes.at(), through: Nothing, wide: 45.0, blend: None, used: true, visions: 0, photos: 99 }, false);
        eyes.with(Seen { at: eyes.at(), through: Phone, wide: 60.0, blend: None, used: true, visions: 0, photos: 99 }, false);
        eyes.with(Seen { at: eyes.at(), through: Phone, wide: 60.0, blend: None, used: true, visions: 0, photos: 99 }, false);
        assert_eq!(eyes.felt, []);
    }

    /// An invalid field of view is ignored, and no value causes an endless loop.
    #[test]
    fn invalid_values_are_ignored() {
        let mut eyes = Eyes::new(27.0);
        eyes.up(GLASS, 20.0);
        for wide in [0.0, f32::NAN, -5.0, f32::INFINITY, 1e-30, 20.0, 1e9, 20.0] {
            assert_eq!(eyes.goes(GLASS, 0.2, |_| wide, true), [], "{wide}");
        }
        assert!(eyes.goes(GLASS, 0.2, |_| 169.9, true).len() == 1 && eyes.goes(GLASS, 0.2, |_| 0.51, true).len() == 1);
        assert!(eyes.looks.zoom.is_finite() && eyes.looks.catch.is_finite());
        // The clock does not advance; then a frame that takes a second, whose detents are omitted.
        let seen = Seen { at: eyes.at(), through: GLASS, wide: 12.0, blend: None, used: true, visions: 0, photos: 0 };
        (0..3).for_each(|n| eyes.with(Seen { wide: 12.0 - n as f32, ..seen }, true));
        eyes.with(Seen { at: seen.at + 1.0, wide: 40.0, ..seen }, true);
        assert!(eyes.felt.len() < 6, "{:?}", eyes.felt);
    }

    /// The title is queried once per item.
    #[test]
    fn the_held_item_is_read() {
        let asked = std::sync::Arc::new(AtomicU32::new(0));
        let api = {
            let asked = asked.clone();
            crate::vh::fake::game(Box::new(move |id, cells| {
                asked.fetch_add(1, Relaxed);
                match (id, cells) {
                    (_, [0x1111]) if id == GLASSES[1] => Some([1, 0]),
                    (_, [_]) if GLASSES.contains(&id) => Some([0, 0]),
                    _ => panic!("{id:x} {cells:?}"),
                }
            }))
        };
        assert_eq!([0x1111, 0x1111, 0x2222, 0x2222, BINOCULARS, 0x1111].map(|thing| glass(&api, thing)), [true, true, false, false, true, true]);
        assert_eq!(asked.load(Relaxed), 6, "a camera is the second question; the binoculars are known");
    }
}
