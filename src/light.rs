//! The light bar at full gas or full brake (issue #5): it blinks in the launcher's own
//! colour, and gets it back as you let go. Only its colour is changed, never its setup.

use std::time::Duration;

use crate::feel::Now;
use crate::ride::{Kind, Rolls};
use crate::telemetry::Engine;
use crate::trigger as t;
use crate::watch::{Police, Seen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pedal {
    Gas,
    Brake,
    /// The engine near its redline, with a gear to shift up to (see [`rev`]).
    Shift,
}

/// A trigger this far down (of 255) is full; it stays so until it is under `LET_GO`.
const FULL: u8 = 235;
const LET_GO: u8 = 217;

/// Whether the driven vehicle has an engine speed or gears to display. A bicycle, a kayak and an
/// inflatable have neither; a helicopter's rotor turns at its redline for as long as it flies
/// (from an in-game log: 458 of 458 rpm, the bar constantly red). There the bar is as on foot.
fn engined(now: &Now) -> bool {
    now.in_vehicle && !now.paused && !now.kayak && !now.inflatable && !matches!(now.kind, Kind::Bicycle | Kind::Helicopter)
}

/// The pedal held full now; `was`: the one before, for the hysteresis.
pub(crate) fn pedal(now: &Now, was: Option<Pedal>) -> Option<Pedal> {
    if !engined(now) || now.held_up || now.starting.is_some() || now.air_start {
        return None;
    }
    // What L2 does: the throttle back in the air, astern in a boat, the gas reversing; nothing on two wheels pushed back.
    let l2 = if now.jetski && now.rolls != Rolls::Forward || now.kind == Kind::Boat {
        Some(Pedal::Gas)
    } else if now.kind == Kind::Motorcycle && now.rolls == Rolls::Back {
        None
    } else if now.kind == Kind::Other && !now.titles[0].is_some_and(t::is_vehicle_brake) {
        Some(Pedal::Gas)
    } else {
        Some(Pedal::Brake)
    };
    let full = |pull: u8, p: Pedal| pull >= FULL || was == Some(p) && pull >= LET_GO;
    match l2 {
        Some(p) if full(now.pulls[0], p) => Some(p),
        _ => full(now.pulls[1], Pedal::Gas).then_some(Pedal::Gas),
    }
}

/// The bar where the layer sets no colour: the pad's default, as SDL and VODKA have it.
pub(crate) const DEFAULT: [u8; 3] = [0, 0, 0x40];

/// The engine's speed for the light bar (`rpm_light`), where it is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rev {
    /// From idle (0) to the redline (1), for the colours; None: not chosen.
    pub t: Option<f32>,
    /// How near the redline it is, while the shift light is chosen and there is a gear to
    /// shift up to; None else (in the top gear it would blink for as long as you drive).
    pub near: Option<f32>,
    /// How near the redline a vehicle without gears to shift is, while the shift light is
    /// chosen: there it shines steadily (it would blink for as long as you go flat out).
    pub flat: Option<f32>,
}

pub(crate) const RED: [u8; 3] = [255, 0, 0];

/// The colours to choose from (the last: dark), in the order of settings.rs' `COLOUR_NAMES`.
pub(crate) const PALETTE: [[u8; 3]; 14] = [
    RED,
    [255, 70, 0],
    [220, 150, 0],
    [130, 255, 0],
    [0, 255, 0],
    [0, 255, 90],
    [0, 200, 200],
    [0, 110, 255],
    [0, 0, 255],
    [120, 0, 255],
    [255, 0, 255],
    [255, 30, 120],
    [220, 220, 220],
    [0; 3],
];

/// What the light bar can show; the first that has something to show does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Low health.
    Weak,
    Police,
    /// Lightning in the sky.
    Storm,
    /// An adrenaline shot works.
    Adrenaline,
    /// The flashlight is on.
    Torch,
    /// Full gas or brake, or the engine's speed.
    Drive,
}

/// In the order of settings.rs' `LIGHTS`.
pub(crate) const EFFECTS: [Effect; 6] = [Effect::Weak, Effect::Police, Effect::Storm, Effect::Adrenaline, Effect::Torch, Effect::Drive];

/// Each half as a chase begins (ms): 2.9 flashes a second, still under the 3 that can harm.
pub(crate) const QUICK: u64 = 170;

/// One of them but the driving, as it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alert {
    Weak,
    /// The player is dead: the last heartbeats, then dark. Takes priority over everything else.
    Death,
    /// Back at half the health.
    Healed,
    /// A chase begins: quick changes, a few.
    Begins,
    /// The police see the player.
    Chase,
    /// The police are searching for the player.
    Search,
    /// A lightning: which, and whether it is a strong one.
    Bolt(u8, bool),
    Adrenaline,
    Torch,
}

impl Alert {
    /// What `effect` has to show now.
    pub fn of(effect: Effect, seen: Seen) -> Option<Alert> {
        match effect {
            Effect::Weak if seen.healed => Some(Alert::Healed),
            Effect::Weak => seen.weak.then_some(Alert::Weak),
            Effect::Police => match seen.police {
                Police::None | Police::Reported => None,
                Police::Begins => Some(Alert::Begins),
                Police::See => Some(Alert::Chase),
                Police::Search => Some(Alert::Search),
            },
            Effect::Storm => seen.bolt.map(|(which, strong)| Alert::Bolt(which, strong)),
            Effect::Adrenaline => seen.adrenaline.then_some(Alert::Adrenaline),
            Effect::Torch => seen.torch.then_some(Alert::Torch),
            Effect::Drive => None,
        }
    }

    /// How long each half lasts; None: it has no halves. Not under [`APART`] but for the
    /// few of [`Alert::Begins`].
    pub fn half(self) -> Option<Duration> {
        match self {
            Alert::Begins => Some(Duration::from_millis(QUICK)),
            Alert::Chase => Some(Duration::from_millis(250)),
            Alert::Search => Some(Duration::from_millis(500)),
            Alert::Weak | Alert::Death | Alert::Healed | Alert::Bolt(..) | Alert::Adrenaline | Alert::Torch => None,
        }
    }

    /// Its colour, in its second half or not, `since` it began, over what was shown before.
    pub fn colour(self, look: &Look, second: bool, since: Duration, under: [u8; 3]) -> [u8; 3] {
        match self {
            Alert::Begins | Alert::Chase | Alert::Search => look.police[usize::from(second)],
            Alert::Torch => look.torch,
            Alert::Weak => pulse(look.weak, since),
            Alert::Death => heartbeat(look.death, since),
            Alert::Healed => look.healed,
            Alert::Adrenaline => look.adrenaline,
            Alert::Bolt(_, strong) => fade(look.bolt, under, strong, since),
        }
    }
}

/// Three heartbeats of two beats each, every pair fainter; dark between and after them.
/// Two flashes in 1.2 s.
fn heartbeat(rgb: [u8; 3], since: Duration) -> [u8; 3] {
    const PAIR: u64 = 1200;
    const STEP: u64 = 40;
    let ms = since.as_millis().min(60_000) as u64 / STEP * STEP;
    let pair = [1.0, 0.5, 0.2].get((ms / PAIR) as usize).copied().unwrap_or(0.0_f32);
    let beat = match ms % PAIR {
        t @ 0..280 => 1.0 - t as f32 / 280.0,
        t @ 320..600 => 0.75 * (1.0 - (t - 320) as f32 / 280.0),
        _ => 0.0,
    };
    rgb.map(|v| (f32::from(v) * pair * beat).round() as u8)
}

/// How long a lightning's light takes to fade.
pub(crate) const BOLT: Duration = Duration::from_millis(720);

/// `bolt` at once (half of it, where it is a faint one), fading into the dark in steps, then
/// `under` comes back. The two never mix: white over the red of high revs would be pink.
fn fade(bolt: [u8; 3], under: [u8; 3], strong: bool, since: Duration) -> [u8; 3] {
    const STEP: u64 = 60;
    const DARK: u64 = 480;
    let end = BOLT.as_millis() as u64;
    let ms = (since.as_millis() as u64 / STEP * STEP).min(end);
    let (rgb, share) = if ms < DARK {
        let left = 1.0 - ms as f32 / DARK as f32;
        (bolt, left * left * if strong { 1.0 } else { 0.5 })
    } else {
        (under, (ms - DARK) as f32 / (end - DARK) as f32)
    };
    rgb.map(|v| (f32::from(v) * share).round() as u8)
}

/// `rgb` swelling and fading once in 1.6 s, in steps, bright first.
fn pulse(rgb: [u8; 3], since: Duration) -> [u8; 3] {
    const PULSE: u128 = 1600;
    const STEP: u128 = 80;
    let t = (since.as_millis() % PULSE / STEP * STEP) as f32 / PULSE as f32;
    let share = 0.55 + 0.45 * (t * std::f32::consts::TAU).cos();
    rgb.map(|v| (f32::from(v) * share).round() as u8)
}

/// The colours chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// At full gas and full brake; None: the launcher's own.
    pub gas: Option<[u8; 3]>,
    pub brake: Option<[u8; 3]>,
    /// Full throttle in boats and in the air: 0 nothing, 1 a few blinks, 2 on and on.
    pub air: u8,
    pub shift: [u8; 3],
    /// The shift light between its flashes, as [`shade`]'s: 1 dimmed, 2 dark.
    pub shift_level: u8,
    /// Low revs, the middle, near the redline.
    pub revs: [[u8; 3]; 3],
    pub weak: [u8; 3],
    pub healed: [u8; 3],
    pub bolt: [u8; 3],
    pub adrenaline: [u8; 3],
    pub death: [u8; 3],
    /// In turn while the police are after the player.
    pub police: [[u8; 3]; 2],
    pub torch: [u8; 3],
    /// While nothing else is shown; None: the launcher's own.
    pub base: Option<[u8; 3]>,
    /// What comes first.
    pub order: [Effect; 6],
}

impl Default for Look {
    fn default() -> Self {
        Look { gas: None, brake: None, air: 0, shift: RED, shift_level: 2, revs: [PALETTE[4], PALETTE[2], RED], weak: RED, healed: PALETTE[4], bolt: PALETTE[12], adrenaline: PALETTE[2], death: RED, police: [RED, PALETTE[8]], torch: PALETTE[12], base: None, order: EFFECTS }
    }
}

impl Look {
    /// What it blinks in for `p`; None: in what is shown without it.
    pub fn of(&self, p: Pedal) -> Option<[u8; 3]> {
        match p {
            Pedal::Gas => self.gas,
            Pedal::Brake => self.brake,
            Pedal::Shift => Some(self.shift),
        }
    }
}

/// The shift light comes on from this share of the redline, and goes under the second.
const SHIFT: f32 = 0.92;
const SHIFTED: f32 = 0.87;
/// The colour follows the engine in steps of this, and no faster than [`STEP`].
pub(crate) const APART_T: f32 = 0.04;
pub(crate) const STEP: Duration = Duration::from_millis(60);

/// Whether it has gears to shift: not in the air, whatever the title counts there, and
/// a boat only where it has more than one.
pub(crate) fn geared(now: &Now, engine: Option<Engine>) -> bool {
    let top = engine.map_or(0, |e| e.top);
    match now.kind {
        Kind::Plane | Kind::Helicopter => false,
        Kind::Boat => top > 1,
        _ if now.jetski => top > 1,
        _ => top != 1,
    }
}

/// `mode`: 0 off, 1 the shift light, 2 the colours, 3 both.
pub(crate) fn rev(now: &Now, engine: Option<Engine>, mode: u8) -> Option<Rev> {
    let e = engine.filter(|e| mode != 0 && engined(now) && e.rpm > 0.0 && e.redline > e.idle && e.redline > 0.0)?;
    let geared = geared(now, engine);
    let up = geared && (1..e.top).contains(&e.gear);
    let share = e.rpm / e.redline;
    Some(Rev {
        t: (mode >= 2).then(|| ((e.rpm - e.idle) / (e.redline - e.idle)).clamp(0.0, 1.0)),
        near: (mode != 2 && up).then_some(share),
        flat: (mode != 2 && !geared).then_some(share),
    })
}

/// Whether the shift light is on; `was`: it is already.
pub(crate) fn shift(rev: Option<Rev>, was: bool) -> bool {
    rev.and_then(|r| r.near).is_some_and(|n| over(n, was))
}

/// Near the redline, or still.
pub(crate) fn over(share: f32, was: bool) -> bool {
    share >= if was { SHIFTED } else { SHIFT }
}

/// The colour of an engine speed (0 to 1): the first of `revs`, dim at idle, by the second
/// to the third near the redline.
pub(crate) fn tint(t: f32, revs: [[u8; 3]; 3]) -> [u8; 3] {
    let of = |i: usize, share: f32| revs[i].map(|v| f32::from(v) * share);
    let stops = [(0.0, of(0, 0.236)), (0.45, of(0, 0.785)), (0.72, of(1, 1.0)), (0.92, of(2, 1.0))];
    let Some(i) = stops.iter().position(|s| t < s.0) else { return revs[2] };
    let (a, b) = (stops[i.max(1) - 1], stops[i.max(1)]);
    let k = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    std::array::from_fn(|c| (a.1[c] + (b.1[c] - a.1[c]) * k).round() as u8)
}

/// The five player lights for `stars` (1 to 6), from the left; `since` they are shown so.
/// Six are all five, the middle one blinking; `lost`: all blink, as the game's do. The
/// top bit but two (0x20): at once, not faded in.
pub(crate) fn stars(stars: u8, lost: bool, since: Duration) -> u8 {
    let dark = since.as_millis() / 500 % 2 == 1;
    0x20 | match (stars, dark) {
        (_, true) if lost => 0,
        (6.., true) => 0x1B,
        (n, _) => (1 << n.min(5)) - 1,
    }
}

/// Three blinks (their halves 250 or 225 ms), for [`Look::air`].
pub(crate) const FEW: Duration = Duration::from_millis(1480);

/// How long each half of the blink lasts: 2 a second at full gas, 2.2 at full brake.
pub(crate) fn half(p: Pedal) -> Duration {
    Duration::from_millis(if p == Pedal::Gas { 250 } else { 225 })
}

/// No two changes of the colour come closer than this, whatever the pedals do (a start,
/// a flip, the end, gas and brake in turn): flashes 3 a second and over can harm, so
/// there are 2.2 at most.
pub(crate) const APART: Duration = Duration::from_millis(225);

/// The colour to show: theirs, or in the dark half a quarter of it (1) or none (2). A dim
/// colour (the default blue) keeps more: a quarter of it looked as dark as none.
pub(crate) fn shade(theirs: [u8; 3], level: u8, dark: bool) -> [u8; 3] {
    match level {
        _ if !dark => theirs,
        1 => {
            let most = f32::from(theirs.into_iter().max().unwrap_or(0).max(1));
            let share = (40.0 / most).clamp(0.25, 0.6);
            theirs.map(|v| (f32::from(v) * share) as u8)
        }
        _ => [0; 3],
    }
}

/// The other mod that has the light bar, if any: DualSense PS5 (its own answer,
/// `ps5`; none from a version without it, before it drove the bar) or DualSense+.
pub(crate) fn owner(ps5: Option<u8>, plus: bool) -> Option<&'static str> {
    if ps5.is_some_and(|v| v != 0) {
        Some("DualSense PS5")
    } else if plus {
        Some("DualSense+")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::Trigger;

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);

    fn car(pulls: [u8; 2]) -> Now {
        Now { in_vehicle: true, titles: [Some(BRAKE), None], rolls: Rolls::Forward, pulls, ..Now::default() }
    }

    #[test]
    fn full_gas_and_full_brake_are_found() {
        assert_eq!(pedal(&car([0, 240]), None), Some(Pedal::Gas));
        assert_eq!(pedal(&car([240, 0]), None), Some(Pedal::Brake));
        assert_eq!(pedal(&car([240, 240]), None), Some(Pedal::Brake), "both: L2's");
        assert_eq!(pedal(&car([200, 230]), None), None);
        // Let go a little: still full, until under LET_GO.
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Gas)), Some(Pedal::Gas));
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Brake)), None);
        assert_eq!(pedal(&car([220, 0]), Some(Pedal::Brake)), Some(Pedal::Brake));
        assert_eq!(pedal(&car([0, 216]), Some(Pedal::Gas)), None);
        // L2 as the gas: reversing, a boat astern, a jet ski backwards.
        let back = Now { titles: [Some(Trigger::Off), None], ..car([240, 0]) };
        assert_eq!(pedal(&back, None), Some(Pedal::Gas));
        assert_eq!(pedal(&Now { kind: Kind::Boat, ..car([240, 0]) }, None), Some(Pedal::Gas));
        let jetski = Now { kind: Kind::Motorcycle, jetski: true, ..car([240, 0]) };
        assert_eq!(pedal(&Now { rolls: Rolls::Unknown, ..jetski }, None), Some(Pedal::Gas));
        assert_eq!(pedal(&jetski, None), Some(Pedal::Brake));
        // In a plane: the throttle forward, and back.
        let air = |pulls| Now { kind: Kind::Plane, titles: [Some(Trigger::Off); 2], ..car(pulls) };
        assert_eq!((pedal(&air([0, 240]), None), pedal(&air([240, 0]), None)), (Some(Pedal::Gas), Some(Pedal::Brake)));
        // A motorcycle pushed back: L2 is nothing, R2 still the gas.
        let bike = Now { kind: Kind::Motorcycle, rolls: Rolls::Back, ..car([240, 0]) };
        assert_eq!(pedal(&bike, None), None);
        assert_eq!(pedal(&Now { pulls: [240, 240], ..bike }, None), Some(Pedal::Gas));
        assert_eq!(pedal(&Now { rolls: Rolls::Forward, ..bike }, None), Some(Pedal::Brake));
    }

    #[test]
    fn not_where_nothing_is_driven() {
        let full = car([255, 255]);
        for now in [
            Now { in_vehicle: false, ..full },
            Now { paused: true, ..full },
            Now { held_up: true, ..full },
            Now { starting: Some(crate::feel::Start::Bike), ..full },
            Now { air_start: true, ..full },
            Now { kayak: true, ..full },
            Now { inflatable: true, ..full },
            Now { kind: Kind::Bicycle, ..full },
            Now { kind: Kind::Helicopter, ..full },
        ] {
            assert_eq!(pedal(&now, Some(Pedal::Brake)), None, "{now:?}");
        }
    }

    #[test]
    fn it_blinks_about_twice_a_second() {
        assert_eq!(half(Pedal::Gas), Duration::from_millis(250));
        assert_eq!(half(Pedal::Brake), Duration::from_millis(225));
        // Under 3 flashes a second, the halves never under the least gap.
        for p in [Pedal::Gas, Pedal::Brake, Pedal::Shift] {
            assert!(half(p) >= APART);
        }
        assert!(Duration::from_millis(2 * QUICK) > Duration::from_secs(1) / 3);
        for a in [Alert::Chase, Alert::Search] {
            assert!(a.half().unwrap() >= APART);
        }
        // A flash is two changes: dark and back.
        assert!(APART * 2 > Duration::from_secs(1) / 3);
    }

    #[test]
    fn the_engines_speed_has_its_colours() {
        let e = |rpm: f32, gear| Some(Engine { rpm, redline: 7000.0, idle: 1000.0, gear, top: 5 });
        let now = car([0, 200]);
        assert_eq!(rev(&now, e(4000.0, 2), 0), None);
        assert_eq!(rev(&now, None, 3), None);
        assert_eq!(rev(&now, e(0.0, 1), 3), None, "the engine is off");
        assert_eq!(rev(&now, e(4000.0, 2), 2), Some(Rev { t: Some(0.5), near: None, flat: None }));
        let near = |rpm, gear, mode, was| shift(rev(&now, e(rpm, gear), mode), was);
        assert!(!near(6300.0, 2, 1, false) && near(6500.0, 2, 1, false) && near(6300.0, 2, 3, true) && !near(6000.0, 2, 3, true));
        assert!(!near(7000.0, 5, 1, false), "the top gear: nothing to shift to");
        assert!(!near(7000.0, -1, 3, false) && !near(7000.0, 2, 2, false));
        for n in [Now { paused: true, ..now }, Now { in_vehicle: false, ..now }, Now { kayak: true, ..now }, Now { inflatable: true, ..now }, Now { kind: Kind::Bicycle, ..now }, Now { kind: Kind::Helicopter, ..now }] {
            assert_eq!(rev(&n, e(4000.0, 2), 3), None);
        }
        // A boat has one gear: the colours, never the shift light.
        let boat = rev(&Now { kind: Kind::Boat, ..now }, Some(Engine { rpm: 7900.0, redline: 8000.0, idle: 500.0, gear: 1, top: 1 }), 3).unwrap();
        assert!(boat.t.unwrap() > 0.9 && boat.near.is_none() && boat.flat.unwrap() > 0.9, "{boat:?}");
        // One with gears is as a car.
        let boat = rev(&Now { kind: Kind::Boat, ..now }, e(6800.0, 1), 1).unwrap();
        assert!(boat.near.is_some() && boat.flat.is_none());
        // A plane's gears are nothing to shift; a car in its top gear has some.
        assert!(rev(&Now { kind: Kind::Plane, ..now }, e(6800.0, 1), 1).unwrap().near.is_none());
        assert!(rev(&now, e(6800.0, 5), 1).unwrap().flat.is_none());
        let of = |t| tint(t, Look::default().revs);
        assert_eq!((of(0.0), of(0.45), of(0.72), of(0.92), of(1.0)), ([0, 60, 0], [0, 200, 0], [220, 150, 0], RED, RED));
        let other = [PALETTE[8], PALETTE[9], PALETTE[12]];
        assert_eq!((tint(0.0, other), tint(0.72, other), tint(1.0, other)), ([0, 0, 60], PALETTE[9], PALETTE[12]));
    }

    #[test]
    fn three_heartbeats_each_fainter() {
        let at = |ms| heartbeat([200, 0, 0], Duration::from_millis(ms))[0];
        // Every rise from dark: when, and how bright.
        let beats: Vec<_> = (0..20_000).step_by(20).filter(|&ms| at(ms) > 0 && (ms == 0 || at(ms - 20) == 0)).map(|ms| (ms, at(ms))).collect();
        assert_eq!(beats, [(0, 200), (320, 150), (1200, 100), (1520, 75), (2400, 40), (2720, 30)]);
        assert_eq!((at(280), at(700), at(3500), at(100_000)), (0, 0, 0, 0));
    }

    #[test]
    fn a_lightning_goes_dark_then_what_was_there_comes_back() {
        let at = |strong, ms| fade([200, 200, 200], [240, 0, 0], strong, Duration::from_millis(ms));
        assert_eq!((at(true, 0), at(false, 0)), ([200; 3], [100; 3]));
        let all: Vec<_> = (0..9).map(|i| at(true, i * 60)).collect();
        assert!(all.windows(2).all(|w| w[1][0] < w[0][0]) && all[8] == [0; 3], "{all:?}");
        assert_eq!([540, 600, 719, 720, 5000].map(|ms| at(true, ms)), [[60, 0, 0], [120, 0, 0], [180, 0, 0], [240, 0, 0], [240, 0, 0]]);
        // Never between the two colours.
        assert!((0..900).all(|ms| { let [r, g, b] = at(ms % 2 == 0, ms); g == b && (g == r || g == 0) }));
    }

    #[test]
    fn six_stars_on_five_lights() {
        let at = |n, lost, ms| stars(n, lost, Duration::from_millis(ms)) & 0x1F;
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, false, 0)), [1, 3, 7, 15, 31, 31]);
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, false, 500)), [1, 3, 7, 15, 31, 27]);
        assert_eq!((at(3, true, 499), at(3, true, 500), at(6, true, 600), at(6, true, 1000)), (7, 0, 0, 31));
    }

    #[test]
    fn the_pulse_swells_and_fades() {
        let at = |ms| pulse([200, 100, 0], Duration::from_millis(ms));
        assert_eq!((at(0), at(79), at(800), at(1600)), ([200, 100, 0], [200, 100, 0], [20, 10, 0], [200, 100, 0]));
        assert!(at(400)[0] < at(240)[0] && at(1200)[0] > at(960)[0]);
    }

    #[test]
    fn dimmed_or_dark() {
        let theirs = [200, 100, 7];
        assert_eq!(shade(theirs, 1, false), theirs);
        assert_eq!(shade(theirs, 2, false), theirs);
        assert_eq!(shade(theirs, 1, true), [50, 25, 1]);
        assert_eq!(shade(DEFAULT, 1, true), [0, 0, 38], "dimmed, not dark");
        assert_eq!(shade(RED, 1, true), [63, 0, 0]);
        assert_eq!(shade(theirs, 2, true), [0; 3]);
    }

    #[test]
    fn another_mods_light_bar_is_left_alone() {
        assert_eq!(owner(None, false), None);
        assert_eq!(owner(Some(0), false), None, "DualSense PS5 with its lights off");
        assert_eq!(owner(Some(1), false), Some("DualSense PS5"));
        assert_eq!(owner(Some(0), true), Some("DualSense+"));
        assert_eq!(owner(Some(1), true), Some("DualSense PS5"));
    }
}
