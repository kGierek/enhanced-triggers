//! What the light bar shows: the engine, the police, health, the weather and the rest; at first
//! only a blink at full gas or brake (issue #5). Only its colour is changed, never its setup.

use std::time::{Duration, Instant};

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

/// Whether the vehicle is driven on the road: a car or a motorcycle. Boats and aircraft have an
/// option of their own (see [`Craft`]): their revs are near the redline all the time (from an
/// in-game log: a helicopter at 458 of 458 rpm, the bar constantly red; the same for boats). A
/// bicycle, a kayak and an inflatable have nothing to display.
fn road(now: &Now) -> bool {
    now.in_vehicle && !now.paused && !now.kayak && !now.inflatable && !now.jetski && matches!(now.kind, Kind::Other | Kind::Motorcycle)
}

/// What the light bar goes by in a boat, a plane or a helicopter, where one is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Craft {
    /// The engine's speed, in the colours it has in a car.
    Engine,
    /// How fast it goes against its top speed, in the same colours.
    Speed,
    /// How far L2 and R2 are pulled.
    Throttle,
    /// A flash about once a second, as the red light on an aircraft.
    Beacon,
}

/// The pedal held full now; `was`: the one before, for the hysteresis.
pub(crate) fn pedal(now: &Now, was: Option<Pedal>) -> Option<Pedal> {
    if !road(now) || now.held_up || now.starting.is_some() {
        return None;
    }
    // What L2 does: the gas reversing; nothing on two wheels pushed back.
    let l2 = if now.kind == Kind::Motorcycle && now.rolls == Rolls::Back {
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
    /// How near the redline a car with one gear is, while the shift light is chosen: there it
    /// shines steadily (it would blink for as long as you go flat out).
    pub flat: Option<f32>,
}

pub(crate) const RED: [u8; 3] = [255, 0, 0];

/// The colours to choose from (the last: dark), in the order of settings.rs' `COLOUR_NAMES`.
pub(crate) const PALETTE: [[u8; 3]; 16] = [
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
    [70, 110, 170],
    [150, 100, 220],
    [0; 3],
];

/// What the light bar can show; the first that has something to show does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// The player's last heartbeats.
    Dying,
    /// People shot down or killed by the player.
    Hits,
    /// The Criminal Profile, and the relationship.
    Profile,
    Love,
    /// The player switches to Jason or Lucia.
    Who,
    /// Low health, and healed.
    Weak,
    Police,
    /// The flashlight is on.
    Torch,
    /// An adrenaline shot works.
    Adrenaline,
    /// A joint, or cocaine, until it works.
    Joint,
    /// Full gas or brake, or the engine's speed.
    Drive,
    /// Lightning in the sky.
    Storm,
    /// The player is in the water: this is the bar's colour without an effect, so nothing of lower
    /// priority is shown there.
    Water,
}

/// In the order of settings.rs' `LIGHTS`.
pub(crate) const EFFECTS: [Effect; 13] = [
    Effect::Dying,
    Effect::Weak,
    Effect::Hits,
    Effect::Profile,
    Effect::Love,
    Effect::Who,
    Effect::Adrenaline,
    Effect::Joint,
    Effect::Police,
    Effect::Drive,
    Effect::Water,
    Effect::Storm,
    Effect::Torch,
];

/// Each half as a chase begins (ms): 2.9 flashes a second, still under the 3 that can harm.
pub(crate) const QUICK: u64 = 170;
/// Duration of each half period of the bar and of the stars (ms) while the police have lost the
/// player: much slower than during the chase.
pub(crate) const SEARCH: u64 = 1200;

/// One of them but the driving, as it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alert {
    Weak,
    /// The player is dead: the last heartbeats, then dark.
    Death,
    /// Back at half the health.
    Healed,
    /// A short one for something that has just happened: which (a number of its own), and whether
    /// it is a long one.
    Flash(u8, Flash, bool),
    /// The player has just switched to Jason or Lucia; fade-out progress in tenths.
    Who(bool, u8),
    /// A chase begins: quick changes, a few.
    Begins,
    /// The police see the player.
    Chase,
    /// The police are searching for the player.
    Search,
    /// A lightning: which, and whether it is a strong one.
    Bolt(u8, bool),
    Adrenaline,
    /// The player is smoking a joint or has just finished; fade-out progress in tenths.
    Joint(u8),
    /// The player is taking cocaine, and it has not taken effect yet.
    Cocaine,
    Torch,
    /// They hold hands: in no place of the order, only where nothing else is shown.
    Hands,
}

impl Alert {
    /// What `effect` has to show now.
    pub fn of(effect: Effect, seen: Seen) -> Option<Alert> {
        match effect {
            Effect::Dying => seen.dead.then_some(Alert::Death),
            Effect::Hits | Effect::Profile | Effect::Love => seen.flash.filter(|f| f.1.effect() == effect).map(|(n, flash, long)| Alert::Flash(n, flash, long)),
            Effect::Who => seen.who.map(|(lucia, over)| Alert::Who(lucia, over)),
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
            // Until it works: the adrenaline's then.
            Effect::Joint if seen.adrenaline => None,
            Effect::Joint => seen.joint.map(Alert::Joint).or(seen.cocaine.then_some(Alert::Cocaine)),
            Effect::Torch => seen.torch.then_some(Alert::Torch),
            Effect::Drive | Effect::Water => None,
        }
    }

    /// How long each half lasts; None: it has no halves. Not under [`APART`] but for the
    /// few of [`Alert::Begins`].
    pub fn half(self) -> Option<Duration> {
        match self {
            Alert::Begins => Some(Duration::from_millis(QUICK)),
            Alert::Chase => Some(Duration::from_millis(250)),
            Alert::Search => Some(Duration::from_millis(SEARCH)),
            Alert::Weak | Alert::Death | Alert::Healed | Alert::Flash(..) | Alert::Who(..) | Alert::Bolt(..) | Alert::Adrenaline | Alert::Joint(_) | Alert::Cocaine | Alert::Torch | Alert::Hands => None,
        }
    }

    /// How far it has given way to what comes after it, in tenths.
    pub fn over(self) -> u8 {
        match self {
            Alert::Who(_, over) | Alert::Joint(over) => over,
            _ => 0,
        }
    }

    /// Whether `other` is the same one, however far it has given way.
    pub fn is(self, other: Alert) -> bool {
        match (self, other) {
            (Alert::Who(a, _), Alert::Who(b, _)) => a == b,
            (Alert::Joint(_), Alert::Joint(_)) => true,
            _ => self == other,
        }
    }

    /// Its colour, in its second half or not, `since` it began, over what was shown before (or,
    /// where it gives way little by little, what comes after it).
    pub fn colour(self, look: &Look, second: bool, since: Duration, under: [u8; 3]) -> [u8; 3] {
        match self {
            Alert::Begins | Alert::Chase | Alert::Search => look.police[usize::from(second)],
            Alert::Torch => look.torch,
            Alert::Hands => hearts(look.hearts, since),
            Alert::Weak => pulse(look.weak, since),
            Alert::Death => heartbeat(look.death, since),
            Alert::Healed => look.healed,
            Alert::Flash(_, flash, long) => blaze(look.flash[flash as usize], under, since, flash.pace(long)),
            Alert::Who(lucia, over) => mix(look.who[usize::from(lucia)].map(f32::from), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Adrenaline => look.adrenaline,
            Alert::Cocaine => look.cocaine,
            Alert::Joint(over) => mix(look.joint.map(f32::from), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Bolt(_, strong) => fade(look.bolt, under, strong, since),
        }
    }
}

/// Heartbeat colours of two characters holding hands: pink and cyan, the colours of Vice City.
pub(crate) const HEARTS: [[u8; 3]; 2] = [PALETTE[11], PALETTE[6]];

/// It `since` they do: the first colour at its first beat, the other at the second, each fading.
/// In time with the one in R2 ([`crate::hands::beats`]). Two flashes a second.
fn hearts(two: [[u8; 3]; 2], since: Duration) -> [u8; 3] {
    const SECOND: u64 = 280;
    const STEP: u64 = 40;
    let ms = since.as_millis() as u64 % 1000 / STEP * STEP;
    let (rgb, left) = match ms {
        0..SECOND => (two[0], 1.0 - ms as f32 / SECOND as f32),
        _ => (two[1], 1.0 - (ms - SECOND) as f32 / 480.0),
    };
    rgb.map(|v| (f32::from(v) * left.max(0.0)).round() as u8)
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

/// Short flashes for events that the game also marks on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Flash {
    /// A person shot by the player can no longer fight, but is alive.
    Down,
    Killed,
    /// The Criminal Profile: a violent action (the game's purple devil), or a professional one
    /// (its yellow one).
    ProfileDown,
    ProfileUp,
    /// Jason and Lucia's relationship: the broken heart, or the pink one.
    LoveDown,
    LoveUp,
    /// The Criminal Profile is another one now, each with a devil of its own colour.
    Professional,
    Hardened,
    Violent,
    Psycho,
    Irredeemable,
}

impl Flash {
    pub const ALL: [Flash; 11] = [
        Flash::Down,
        Flash::Killed,
        Flash::ProfileDown,
        Flash::ProfileUp,
        Flash::LoveDown,
        Flash::LoveUp,
        Flash::Professional,
        Flash::Hardened,
        Flash::Violent,
        Flash::Psycho,
        Flash::Irredeemable,
    ];

    pub fn effect(self) -> Effect {
        match self {
            Flash::Down | Flash::Killed => Effect::Hits,
            Flash::LoveDown | Flash::LoveUp => Effect::Love,
            _ => Effect::Profile,
        }
    }

    /// Timing of the flash; `long`: for a whole level. The relationship's flashes are longer (the one for
    /// a hug was too short). A profile change stands out in a chase: dark first, then slow (Hardened's
    /// orange, 0.3 s at a time, was not noticeable between the red of the police and the red of a
    /// kill).
    pub fn pace(self, long: bool) -> Pace {
        let (dark, each, times) = match (self.effect(), long) {
            (Effect::Love, false) => (0, 1480, 1),
            (Effect::Love, true) => (0, 1000, 3),
            (_, false) => (0, FLASH, 1),
            (_, true) => (240, 1120, 3),
        };
        Pace { dark, each, times }
    }
}

/// How a flash goes: how long it is dark before it, how long one takes, its own dark end with it
/// (ms), and how many there are in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    dark: u64,
    each: u64,
    times: u64,
}

impl Pace {
    /// All of it (ms).
    pub fn lasts(self) -> u64 {
        self.dark + self.each * self.times
    }
}

/// How long most of them last (ms).
pub(crate) const FLASH: u64 = 700;

/// `rgb`, then in steps into the dark, as `pace` has it; after the last one `under` comes back
/// from it. So it is seen over any colour, its own too.
fn blaze(rgb: [u8; 3], under: [u8; 3], since: Duration, pace: Pace) -> [u8; 3] {
    const STEP: u64 = 60;
    const OUT: u64 = 180;
    const BACK: u64 = 220;
    let Pace { dark: first, each, times } = pace;
    let (full, dark) = (each - BACK - OUT, each - BACK);
    let Some(ms) = (since.as_millis().min(60_000) as u64).checked_sub(first) else { return [0; 3] };
    let round = (ms / each).min(times - 1);
    let last = round + 1 == times;
    let ms = (ms - round * each) / STEP * STEP;
    let (rgb, share) = if ms < full {
        (rgb, 1.0)
    } else if ms < dark {
        (rgb, 1.0 - (ms - full + STEP) as f32 / OUT as f32)
    } else if !last {
        (rgb, 0.0)
    } else {
        (under, ((ms - dark + STEP) as f32 / BACK as f32).min(1.0))
    };
    rgb.map(|v| (f32::from(v) * share).round() as u8)
}

/// How long the colour of the character switched to is shown.
pub(crate) const WHO: u64 = 2000;

/// How far it has given way `ms` after the switch, in tenths: in its last 0.6 s. None: over.
pub(crate) fn who_over(ms: u64) -> Option<u8> {
    const OVER: u64 = 600;
    (ms < WHO).then(|| (ms.saturating_sub(WHO - OVER) * 10 / OVER) as u8)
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
    /// Boats and what flies: L2's and R2's while they are pulled, and the beacon's.
    pub throttle: [[u8; 3]; 2],
    pub beacon: [u8; 3],
    pub shift: [u8; 3],
    /// The shift light between its flashes, as [`shade`]'s: 1 dimmed, 2 dark.
    pub shift_level: u8,
    /// Low revs, the middle, near the redline.
    pub revs: [[u8; 3]; 3],
    pub weak: [u8; 3],
    pub healed: [u8; 3],
    /// By [`Flash`].
    pub flash: [[u8; 3]; Flash::ALL.len()],
    /// In turn while they hold hands.
    pub hearts: [[u8; 3]; 2],
    /// The colours of Jason and Lucia, shown when the player switches to them.
    pub who: [[u8; 3]; 2],
    pub bolt: [u8; 3],
    pub adrenaline: [u8; 3],
    pub joint: [u8; 3],
    pub cocaine: [u8; 3],
    pub death: [u8; 3],
    /// In turn while the police are after the player.
    pub police: [[u8; 3]; 2],
    pub torch: [u8; 3],
    /// While nothing else is shown; None: the launcher's own.
    pub base: Option<[u8; 3]>,
    /// The bar's brightness in percent, whatever it shows (see [`dim`]).
    pub bright: u8,
    /// What comes first.
    pub order: [Effect; EFFECTS.len()],
}

/// The order that the tests go by, whatever the mod's own is.
const TRIED: [Effect; EFFECTS.len()] = {
    use Effect::*;
    [Dying, Hits, Profile, Love, Who, Weak, Police, Torch, Adrenaline, Joint, Drive, Storm, Water]
};

impl Default for Look {
    fn default() -> Self {
        Look { gas: None, brake: None, throttle: [PALETTE[1], PALETTE[7]], beacon: RED, shift: RED, shift_level: 2, revs: [dim(PALETTE[2], 70), PALETTE[1], RED], weak: RED, healed: PALETTE[4], joint: PALETTE[4], cocaine: PALETTE[12], flash: [PALETTE[2], RED, PALETTE[9], PALETTE[7], PALETTE[13], PALETTE[11], PALETTE[2], PALETTE[1], PALETTE[9], PALETTE[14], PALETTE[13]], hearts: HEARTS, who: [PALETTE[7], PALETTE[10]], bolt: PALETTE[12], adrenaline: PALETTE[2], death: RED, police: [RED, PALETTE[8]], torch: PALETTE[12], base: None, bright: 100, order: TRIED }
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

/// `mode`: 0 off, 1 the shift light, 2 the colours, 3 both.
pub(crate) fn rev(now: &Now, engine: Option<Engine>, mode: u8) -> Option<Rev> {
    let e = engine.filter(|e| mode != 0 && road(now) && turns(e))?;
    let geared = e.top != 1;
    let up = geared && (1..e.top).contains(&e.gear);
    let share = e.rpm / e.redline;
    Some(Rev {
        t: (mode >= 2).then(|| revs(&e)),
        near: (mode != 2 && up).then_some(share),
        flat: (mode != 2 && !geared).then_some(share),
    })
}

/// The engine runs: it turns, or, with one gear, it is an electric one that is on.
fn on(e: &Engine) -> bool {
    e.rpm > 0.0 || e.top <= 1 && e.on
}

/// The engine runs, and its numbers make sense.
fn turns(e: &Engine) -> bool {
    on(e) && e.redline > e.idle && e.redline > 0.0
}

/// From idle (0) to the redline (1).
fn revs(e: &Engine) -> f32 {
    ((e.rpm - e.idle) / (e.redline - e.idle)).clamp(0.0, 1.0)
}

/// `by`, the option selected for the boat or aircraft the player is in, as it is displayed now: by
/// engine speed or by the craft's own speed (`share` of its top speed) in the colours of a car's
/// [`Rev`]; otherwise unchanged. Nothing before the engine is started.
pub(crate) fn craft(now: &Now, engine: Option<Engine>, share: Option<f32>, by: Option<Craft>) -> (Option<Rev>, Option<Craft>) {
    let by = by.filter(|_| now.in_vehicle && !now.paused && !now.air_start && !now.kayak && !now.inflatable);
    let t = match by {
        Some(Craft::Engine) => engine.filter(turns).map(|e| revs(&e)),
        Some(Craft::Speed) => share,
        _ => None,
    };
    (t.map(|t| Rev { t: Some(t), near: None, flat: None }), by.filter(|by| matches!(by, Craft::Throttle | Craft::Beacon)))
}

/// How far L2 and R2 are pulled, for the light (0 to 1), `passed` seconds after `was`: up at
/// once, down within about a second, so that a trigger pumped fast does not make it flicker.
pub(crate) fn pulled(was: [f32; 2], pulls: [u8; 2], passed: f32) -> [f32; 2] {
    const UP: f32 = 0.15;
    const DOWN: f32 = 1.2;
    std::array::from_fn(|i| {
        let to = (f32::from(pulls[i].saturating_sub(10)) / 235.0).min(1.0);
        if to > was[i] { to.min(was[i] + passed / UP) } else { to.max(was[i] - passed / DOWN) }
    })
}

/// L2's colour and R2's take turns no faster than this.
pub(crate) const SIDES: Duration = Duration::from_millis(350);

/// `under` giving way to L2's and R2's colours as far as they are pulled, in steps, that of
/// `top` (0 or 1) over the other; None: neither is pulled.
pub(crate) fn throttle(pulled: [f32; 2], top: usize, colours: [[u8; 3]; 2], under: [u8; 3]) -> Option<[u8; 3]> {
    const STEPS: f32 = 24.0;
    let share = pulled.map(|p| (p * STEPS).round() / STEPS);
    let mut rgb = under.map(f32::from);
    for i in [1 - top.min(1), top.min(1)] {
        rgb = std::array::from_fn(|c| rgb[c] + (f32::from(colours[i][c]) - rgb[c]) * share[i]);
    }
    (share != [0.0; 2]).then(|| rgb.map(|v| v.round() as u8))
}

/// From one flash of the beacon to the next (ms): one a second, as the menu says.
pub(crate) const TURN: u64 = 1000;

/// The beacon `ms` after it was turned on, over what the bar shows without it.
pub(crate) fn beacon(rgb: [u8; 3], under: [u8; 3], ms: u64) -> [u8; 3] {
    fade(rgb, under, true, Duration::from_millis(ms % TURN))
}

/// Whether the shift light is on; `was`: it is already.
pub(crate) fn shift(rev: Option<Rev>, was: bool) -> bool {
    rev.and_then(|r| r.near).is_some_and(|n| over(n, was))
}

/// Near the redline, or still.
pub(crate) fn over(share: f32, was: bool) -> bool {
    share >= if was { SHIFTED } else { SHIFT }
}

/// The colour for an engine speed (0 to 1): the first of `revs`, from below the middle onwards via
/// the second to the third near the redline (the first is dimmed as configured).
pub(crate) fn tint(t: f32, revs: [[u8; 3]; 3]) -> [u8; 3] {
    const STOPS: [f32; 3] = [0.45, 0.72, 0.92];
    match STOPS.iter().position(|&s| t < s) {
        None => revs[2],
        Some(0) => revs[0],
        Some(i) => mix(revs[i - 1].map(f32::from), revs[i].map(f32::from), (t - STOPS[i - 1]) / (STOPS[i] - STOPS[i - 1])),
    }
}

/// The five player lights for `stars` (1 to 6), filled from the right as the stars in the game are;
/// the lowest bit is the leftmost light. `since`: how long they have been shown in this state.
/// Six stars: all five lights, the middle one blinking; `lost`: all blink, as the stars in the game
/// do. The third-highest bit (0x20): applied at once, without fade-in.
pub(crate) fn stars(stars: u8, lost: bool, since: Duration) -> u8 {
    let dark = since.as_millis() / if lost { u128::from(SEARCH) } else { 500 } % 2 == 1;
    0x20 | match (stars, dark) {
        (_, true) if lost => 0,
        (6.., true) => 0x1B,
        (n, _) => 0x1F & !(0x1F >> n.min(5)),
    }
}

/// From which bit on, beside the player lights, their brightness is kept as the pad has it: 0
/// full, 1 the middle one, 2 the least.
pub(crate) const LEVEL: u8 = 6;

/// How long each half of the blink lasts: 2 a second at full gas, 2.2 at full brake.
pub(crate) fn half(p: Pedal) -> Duration {
    Duration::from_millis(if p == Pedal::Gas { 250 } else { 225 })
}

/// No two changes of the colour come closer than this, whatever the pedals do (a start,
/// a flip, the end, gas and brake in turn): flashes 3 a second and over can harm, so
/// there are 2.2 at most.
pub(crate) const APART: Duration = Duration::from_millis(225);

/// Keeps the bar from flashing too fast, whatever its effects do together: its light, or the
/// red in it, may turn (from rising to falling or back, by a tenth of the most there is) six
/// times within a second. That is three flashes.
#[derive(Clone, Copy)]
pub(crate) struct Turns {
    /// Of the light, and of its red: whether it rises, and how far it got. None: no colour yet.
    way: Option<[(Option<bool>, f32); 2]>,
    /// The last six, the oldest first.
    at: [Option<Instant>; 6],
}

impl Turns {
    pub const NEW: Turns = Turns { way: None, at: [None; 6] };

    /// None yet, and `rgb` on the pad (None: nobody knows).
    pub fn none(rgb: Option<[u8; 3]>) -> Turns {
        Turns { way: rgb.map(|rgb| Turns::light(rgb).map(|v| (None, v))), ..Turns::NEW }
    }

    /// How bright `rgb` looks, and how red it is (0 to 1).
    pub fn light(rgb: [u8; 3]) -> [f32; 2] {
        let [r, g, b] = rgb.map(|v| f32::from(v) / 255.0);
        [0.2126 * r + 0.7152 * g + 0.0722 * b, (r - g - b).max(0.0)]
    }

    /// As it is once the pad has `rgb`, at `at`; None: it is too soon for that colour.
    pub fn then(mut self, rgb: [u8; 3], at: Instant) -> Option<Turns> {
        let now = Turns::light(rgb);
        let mut turns = false;
        let way = self.way.get_or_insert(now.map(|v| (None, v)));
        for (way, v) in way.iter_mut().zip(now) {
            match *way {
                (Some(true), peak) if v >= peak => way.1 = v,
                (Some(false), peak) if v <= peak => way.1 = v,
                (_, peak) if (v - peak).abs() >= 0.1 => (*way, turns) = ((Some(v > peak), v), true),
                _ => {}
            }
        }
        if turns {
            if self.at[0].is_some_and(|t| at.saturating_duration_since(t) < Duration::from_secs(1)) {
                return None;
            }
            self.at.rotate_left(1);
            self.at[5] = Some(at);
        }
        Some(self)
    }
}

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

/// `rgb` at `percent` of its brightness, as the eye has it: half looks half as bright with a
/// quarter of the light.
pub(crate) fn dim(rgb: [u8; 3], percent: u8) -> [u8; 3] {
    let share = (f32::from(percent.min(100)) / 100.0).powi(2);
    rgb.map(|v| (f32::from(v) * share).round() as u8)
}

/// How long the bar's default colour takes to go dark with a storm, and to come back (s).
const GONE: f32 = 1.0;
const BACK: f32 = 3.0;

/// How much of the default colour there is (0 to 1), `passed` seconds after it was `was`.
/// With a lightning that is seen it goes at once, under the flash.
pub(crate) fn calm(was: f32, passed: f32, storm: bool, flash: bool) -> f32 {
    match (storm, flash) {
        (true, true) => 0.0,
        (true, false) => (was - passed / GONE).max(0.0),
        (false, _) => (was + passed / BACK).min(1.0),
    }
}

/// Fade-in and fade-out time of the water colour (s): waves over the player's head cause no flashes.
const SOAK: f32 = 0.7;

/// How much of the water's colour there is (0 to 1), `passed` seconds after it was `was`.
pub(crate) fn soaked(was: f32, passed: f32, water: bool) -> f32 {
    if water { (was + passed / SOAK).min(1.0) } else { (was - passed / SOAK).max(0.0) }
}

/// `share` (0 to 1) of `b`, the rest of `a`.
pub(crate) fn mix(a: [f32; 3], b: [f32; 3], share: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * share).round() as u8)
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
        // L2 as the gas: reversing.
        let back = Now { titles: [Some(Trigger::Off), None], ..car([240, 0]) };
        assert_eq!(pedal(&back, None), Some(Pedal::Gas));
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
            Now { kayak: true, ..full },
            Now { inflatable: true, ..full },
            Now { kind: Kind::Motorcycle, jetski: true, ..full },
            Now { kind: Kind::Bicycle, ..full },
            Now { kind: Kind::Boat, ..full },
            Now { kind: Kind::Plane, ..full },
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
        let e = |rpm: f32, gear| Some(Engine { rpm, redline: 7000.0, idle: 1000.0, gear, top: 5, on: true });
        let now = car([0, 200]);
        assert_eq!(rev(&now, e(4000.0, 2), 0), None);
        assert_eq!(rev(&now, None, 3), None);
        assert_eq!(rev(&now, e(0.0, 1), 3), None, "the engine is off");
        assert_eq!(rev(&now, e(4000.0, 2), 2), Some(Rev { t: Some(0.5), near: None, flat: None }));
        let near = |rpm, gear, mode, was| shift(rev(&now, e(rpm, gear), mode), was);
        assert!(!near(6300.0, 2, 1, false) && near(6500.0, 2, 1, false) && near(6300.0, 2, 3, true) && !near(6000.0, 2, 3, true));
        assert!(!near(7000.0, 5, 1, false), "the top gear: nothing to shift to");
        assert!(!near(7000.0, -1, 3, false) && !near(7000.0, 2, 2, false));
        for n in [
            Now { paused: true, ..now }, Now { in_vehicle: false, ..now }, Now { kayak: true, ..now }, Now { inflatable: true, ..now }, Now { jetski: true, ..now },
            Now { kind: Kind::Bicycle, ..now }, Now { kind: Kind::Boat, ..now }, Now { kind: Kind::Plane, ..now }, Now { kind: Kind::Helicopter, ..now },
        ] {
            assert_eq!(rev(&n, e(4000.0, 2), 3), None);
        }
        // An electric car has one gear: the colours, and the shift light steady.
        let one = rev(&now, Some(Engine { rpm: 7900.0, redline: 8000.0, idle: 500.0, gear: 1, top: 1, on: true }), 3).unwrap();
        assert!(one.t.unwrap() > 0.9 && one.near.is_none() && one.flat.unwrap() > 0.9, "{one:?}");
        // Standing still its engine does not turn: on by the title's word alone.
        let still = |on| Some(Engine { rpm: 0.0, redline: 8000.0, idle: 500.0, gear: 1, top: 1, on });
        assert!(rev(&now, still(true), 3).unwrap().t == Some(0.0));
        assert!(rev(&now, still(false), 3).is_none());
        // A car in its top gear has some, and nothing to shift up to.
        assert!(rev(&now, e(6800.0, 5), 1).unwrap().flat.is_none());
        let of = |t| tint(t, Look::default().revs);
        assert_eq!((of(0.0), of(0.45), of(0.72), of(0.82), of(0.92), of(1.0)), ([108, 74, 0], [108, 74, 0], PALETTE[1], [255, 35, 0], RED, RED));
        let other = [PALETTE[8], PALETTE[9], PALETTE[12]];
        assert_eq!((tint(0.0, other), tint(0.44, other), tint(0.72, other), tint(1.0, other)), (PALETTE[8], PALETTE[8], PALETTE[9], PALETTE[12]));
        assert_eq!(tint(0.585, other), mix(PALETTE[8].map(f32::from), PALETTE[9].map(f32::from), 0.5));
    }

    #[test]
    fn nothing_turns_more_than_six_times_a_second() {
        let t0 = Instant::now();
        let run = |every: u64, colours: [[u8; 3]; 2]| {
            let mut turns = Turns::NEW;
            let mut shown: Vec<(u64, [u8; 3])> = Vec::new();
            for ms in 0..5000 {
                let c = colours[(ms / every % 2) as usize];
                if shown.last().is_none_or(|l| l.1 != c) {
                    if let Some(t) = turns.then(c, t0 + Duration::from_millis(ms)) {
                        turns = t;
                        shown.push((ms, c));
                    }
                }
            }
            shown
        };
        // The quickest there is of the mod's own, a chase that begins: as it is.
        let chase = run(QUICK, [RED, PALETTE[8]]);
        assert!(chase.len() == 30 && chase.windows(2).all(|w| w[1].0 - w[0].0 == QUICK), "{chase:?}");
        // Faster: held back to that. Red and another colour as bright are a flash too.
        for colours in [[RED, [0; 3]], [PALETTE[12], [0; 3]], [RED, [0, 76, 0]]] {
            let shown = run(40, colours);
            assert!(shown.len() > 25 && shown.windows(7).all(|w| w[6].0 - w[0].0 >= 1000 || w[0].0 == 0), "{shown:?}");
        }
        // Small steps are no flash, however many.
        assert_eq!(run(10, [[100; 3], [110; 3]]).len(), 500);
    }

    #[test]
    fn the_waters_colour_comes_and_goes_slowly() {
        assert!((soaked(0.0, 0.35, true) - 0.5).abs() < 0.001 && soaked(0.0, 9.0, true) == 1.0);
        assert!((soaked(1.0, 0.35, false) - 0.5).abs() < 0.001 && soaked(1.0, 9.0, false) == 0.0);
        assert_eq!(mix([0.0, 100.0, 200.0], [100.0, 100.0, 0.0], 0.25), [25, 100, 150]);
    }

    #[test]
    fn a_boat_and_what_flies_go_by_what_is_chosen() {
        let e = Some(Engine { rpm: 4250.0, redline: 8000.0, idle: 500.0, gear: 0, top: 0, on: true });
        let heli = Now { kind: Kind::Helicopter, ..car([0, 200]) };
        let t = |by| craft(&heli, e, Some(0.25), by).0.and_then(|r| r.t);
        assert_eq!((t(None), t(Some(Craft::Engine)), t(Some(Craft::Speed))), (None, Some(0.5), Some(0.25)));
        assert_eq!(craft(&heli, None, None, Some(Craft::Speed)), (None, None), "not told");
        for by in [Craft::Throttle, Craft::Beacon] {
            assert_eq!(craft(&heli, e, Some(0.25), Some(by)), (None, Some(by)));
            for n in [Now { paused: true, ..heli }, Now { in_vehicle: false, ..heli }, Now { air_start: true, ..heli }, Now { kayak: true, ..heli }, Now { inflatable: true, ..heli }] {
                assert_eq!(craft(&n, e, Some(0.25), Some(by)), (None, None));
            }
        }
    }

    #[test]
    fn the_throttle_lights_up_as_far_as_it_is_pulled() {
        let near = |a: [f32; 2], b: [f32; 2]| (0..2).all(|i| (a[i] - b[i]).abs() < 0.001);
        assert!(near(pulled([0.0; 2], [0, 255], 0.075), [0.0, 0.5]) && near(pulled([0.0; 2], [9, 245], 1.0), [0.0, 1.0]));
        assert!(near(pulled([0.0, 1.0], [0, 0], 0.6), [0.0, 0.5]) && near(pulled([0.0, 1.0], [0, 0], 9.0), [0.0, 0.0]), "down slower");
        let of = |pulled, top| throttle(pulled, top, [[240, 0, 0], [0, 0, 240]], [0; 3]);
        assert_eq!((of([0.0; 2], 1), of([0.0, 0.5], 1), of([1.0, 0.0], 0)), (None, Some([0, 0, 120]), Some([240, 0, 0])));
        assert_eq!((of([1.0, 1.0], 0), of([1.0, 1.0], 1)), (Some([240, 0, 0]), Some([0, 0, 240])), "the last one pulled");
        assert_eq!(throttle([0.0, 0.5], 1, [[0; 3], [200; 3]], [100; 3]), Some([150; 3]), "over what there is");
    }

    #[test]
    fn the_beacon_flashes_once_a_second() {
        let at = |ms| beacon([200, 0, 0], [0; 3], ms)[0];
        let rises: Vec<_> = (0..12_000).step_by(20).filter(|&ms| at(ms) == 200 && (ms == 0 || at(ms - 20) == 0)).collect();
        assert_eq!(rises, (0..12).map(|i| i * 1000).collect::<Vec<_>>());
        assert_eq!((at(500), at(900)), (0, 0));
    }

    #[test]
    fn two_hearts_beat_in_turn() {
        let at = |ms| hearts(HEARTS, Duration::from_millis(ms));
        assert_eq!([at(0), at(280), at(760), at(960)], [PALETTE[11], PALETTE[6], [0; 3], [0; 3]]);
        assert_eq!((at(7000), at(7280)), (at(0), at(280)), "every second");
        assert!(at(120) < at(40) && at(240) < at(120) && at(600)[1] < at(320)[1]);
        // As R2's: a beat there is one here, and only then does it get brighter.
        let lit = |ms| at(ms).map(u32::from).iter().sum::<u32>();
        let begins = (1..3000).filter(|&ms| lit(ms) > lit(ms - 1)).collect::<Vec<_>>();
        assert_eq!(begins, (1..3000).filter(|&ms| crate::hands::beats(ms) && !crate::hands::beats(ms - 1)).collect::<Vec<_>>());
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
    fn brightness_goes_as_the_eye_has_it() {
        assert_eq!(dim([255, 70, 1], 100), [255, 70, 1], "as it is");
        assert_eq!((dim([255, 70, 0], 50), dim([255; 3], 0), dim([220; 3], 200)), ([64, 18, 0], [0; 3], [220; 3]));
        let all: Vec<_> = (0..=20).map(|i| dim([255; 3], i * 5)[0]).collect();
        assert!(all.windows(2).all(|w| w[0] < w[1]), "every step is another: {all:?}");
    }

    #[test]
    fn a_storm_takes_the_default_colour_and_gives_it_back() {
        assert_eq!((calm(1.0, 0.25, true, false), calm(0.2, 5.0, true, false)), (0.75, 0.0));
        assert_eq!(calm(1.0, 0.0, true, true), 0.0, "at once under a flash");
        assert_eq!((calm(0.0, 1.5, false, false), calm(0.9, 5.0, false, false)), (0.5, 1.0));
        assert_eq!(calm(1.0, 0.0, false, true), 1.0, "not where it is to stay");
    }

    #[test]
    fn six_stars_on_five_lights() {
        let at = |n, lost, ms| stars(n, lost, Duration::from_millis(ms)) & 0x1F;
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, false, 0)), [0b10000, 0b11000, 0b11100, 0b11110, 31, 31], "from the right");
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, false, 500)), [0b10000, 0b11000, 0b11100, 0b11110, 31, 0b11011]);
        assert_eq!((at(3, true, 1199), at(3, true, 1200), at(6, true, 1300), at(6, true, 2400)), (0b11100, 0, 0, 31));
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
