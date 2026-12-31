//! Colours of the light bar for the state of the game: driving (issue #5), police, health, weather and other events;
//! and the player lights for the wanted stars. This module determines the colours only, the reports are created in
//! out.rs.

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

/// Position (of 255) from which on a trigger counts as fully pressed, and the position below which it no longer does.
const FULL: u8 = 235;
const LET_GO: u8 = 217;

/// Whether the vehicle is driven on the road: a car or a motorcycle. Boats and aircraft have an option of their own
/// (see [`Craft`]): their engine speed is near the redline all the time (measured: a helicopter at 458 of 458 rpm). A
/// bicycle, a kayak and an inflatable have nothing to display.
fn road(now: &Now) -> bool {
    now.in_vehicle && !now.paused && !now.kayak && !now.inflatable && !now.jetski && matches!(now.kind, Kind::Other | Kind::Motorcycle)
}

/// What the light bar shows in a boat, a plane or a helicopter, if configured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Craft {
    /// The engine speed, in the colours used for a car.
    Engine,
    /// The speed as a share of the top speed, in the same colours.
    Speed,
    /// The travel of L2 and R2.
    Throttle,
    /// One flash per second, like the red light of an aircraft.
    Beacon,
}

/// The pedal that is fully pressed; `was`: the previous one, for the hysteresis.
pub(crate) fn pedal(now: &Now, was: Option<Pedal>) -> Option<Pedal> {
    if !road(now) || now.held_up || now.starting.is_some() {
        return None;
    }
    // What L2 is: the throttle in reverse; nothing on a motorcycle that is pushed back.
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

/// Colour of the light bar if the layer sets none: the controller's default, as in SDL and some layers.
pub(crate) const DEFAULT: [u8; 3] = [0, 0, 0x40];

/// The engine speed for the light bar (`rpm_light`), if it is available.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rev {
    /// From idle (0) to the redline (1), for the colours; None: not enabled.
    pub t: Option<f32>,
    /// Share of the redline, if the shift light is enabled and there is a higher gear; otherwise None (in the highest
    /// gear the light would blink permanently).
    pub near: Option<f32>,
    /// Share of the redline of a car with a single gear, if the shift light is enabled: the light is then steady (it
    /// would blink permanently at full throttle).
    pub flat: Option<f32>,
}

pub(crate) const RED: [u8; 3] = [255, 0, 0];

/// The available colours (the last one: dark), in the order of `COLOUR_NAMES` in settings.rs, which has the player's own colours
/// after them: by hue, then the pale ones.
/// The values are the levels of the LEDs, which are proportional to the light.
pub(crate) const PALETTE: [[u8; 3]; 27] = [
    RED,
    [255, 58, 32],
    [255, 70, 0],
    [255, 115, 0],
    [220, 150, 0],
    [230, 215, 0],
    [130, 255, 0],
    [0, 255, 0],
    [0, 255, 90],
    [0, 235, 145],
    [0, 200, 200],
    [0, 110, 255],
    [0, 45, 255],
    [0, 0, 255],
    [50, 0, 255],
    [120, 0, 255],
    [255, 0, 255],
    [255, 0, 140],
    [255, 30, 120],
    [230, 0, 24],
    [220, 220, 220],
    [255, 165, 85],
    [85, 185, 255],
    [16, 40, 103],
    [78, 32, 183],
    [23, 31, 38],
    [0; 3],
];

/// The effects of the light bar; the first active one in the configured order is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// The last heartbeats when the player dies.
    Dying,
    /// A ped is shot down or killed by the player.
    Hits,
    /// A change of the Criminal Profile, and of the relationship.
    Profile,
    Love,
    /// A switch to Jason or Lucia.
    Who,
    /// Focus, the title's slow motion, is active.
    Focus,
    /// Low health, and health restored to half.
    Weak,
    Police,
    /// The flashlight is on.
    Torch,
    /// The rag of the molotov cocktail in the player's hand burns.
    Flame,
    /// An adrenaline shot, cocaine or a joint is in effect.
    Adrenaline,
    /// A joint or cocaine before it takes effect.
    Joint,
    /// The driving effects: a pedal that is fully pressed, the engine speed, and the effects of boats and aircraft.
    Drive,
    /// Lightning.
    Storm,
    /// The player is under water: the light bar has the water colour without an effect, so effects of lower priority are
    /// not shown there.
    Water,
}

/// In the order of `LIGHTS` in settings.rs.
pub(crate) const EFFECTS: [Effect; 15] = [
    Effect::Dying,
    Effect::Weak,
    Effect::Hits,
    Effect::Profile,
    Effect::Love,
    Effect::Who,
    Effect::Focus,
    Effect::Adrenaline,
    Effect::Joint,
    Effect::Police,
    Effect::Drive,
    Effect::Water,
    Effect::Storm,
    Effect::Torch,
    Effect::Flame,
];

/// Duration of each half period at the start of a chase (ms): 2.9 flashes per second, below the 3 per second from which
/// on flashes can be harmful.
pub(crate) const QUICK: u64 = 170;
/// Duration of each half period of the light bar and of the stars (ms) while the police have lost the player: much
/// slower than during the chase.
pub(crate) const SEARCH: u64 = 1200;

/// How the light bar and the stars blink while the police search for the player: the further from the middle of the area, the
/// slower and the darker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hunt {
    /// The player's distance from the middle, in percent of the radius of the area; None: not known, or not to be shown.
    pub apart: Option<u8>,
    /// The second half period, in which the stars are dark; and when it began.
    pub second: bool,
    pub from: Instant,
}

impl Hunt {
    /// Brightness in the middle of the area (percent).
    const MIDDLE: u8 = 80;

    pub fn new(apart: Option<u8>, at: Instant) -> Hunt {
        Hunt { apart, second: false, from: at }
    }

    /// Duration of each half period: [`SEARCH`] in the middle, twice as long at the edge.
    pub fn half(apart: Option<u8>) -> Duration {
        Duration::from_millis(SEARCH + SEARCH * u64::from(apart.unwrap_or(0).min(100)) / 100)
    }

    /// Brightness (percent), `edge` at the edge. Without a distance it is not reduced.
    pub fn bright(apart: Option<u8>, edge: Option<u8>) -> u8 {
        let Some((apart, edge)) = apart.zip(edge) else { return 100 };
        (i32::from(Self::MIDDLE) + (i32::from(edge) - i32::from(Self::MIDDLE)) * i32::from(apart.min(100)) / 100) as u8
    }

    /// The state at `at`. A new distance applies from the next half period on.
    pub fn at(self, at: Instant, apart: Option<u8>) -> Hunt {
        if at.saturating_duration_since(self.from) < Self::half(self.apart) { self } else { Hunt { apart, second: !self.second, from: at } }
    }
}

/// The colour of the light bar while the lamps of the turn signals are lit.
pub(crate) const AMBER: [u8; 3] = [255, 110, 0];

/// An effect other than the driving effects, with its current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alert {
    Weak,
    /// The player's air under water runs out; whether none is left.
    Air(bool),
    /// The player is dead: the last heartbeats, then dark.
    Death,
    /// Health has been restored to half.
    Healed,
    /// A short effect for a single event: its number, its kind, and whether it is a long one.
    Flash(u8, Flash, bool),
    /// The player has just switched to Jason (false) or Lucia (true); fade-out progress in tenths.
    Who(bool, u8),
    /// Focus is active; how much of it is left (percent), if known.
    Focus(Option<u8>),
    /// A chase begins: a few quick changes.
    Begins,
    /// The police see the player.
    Chase,
    /// The police are searching for the player: how far from the middle of the area, in percent of its radius, if that is shown.
    Search(Option<u8>),
    /// The player gets into a car that the police know: a few quick changes.
    Known,
    /// A flash of lightning: its number, and whether it is a strong one.
    Bolt(u8, bool),
    Adrenaline,
    /// The player is smoking a joint or has just finished; fade-out progress in tenths.
    Joint(u8),
    /// The player is taking cocaine, and it has not taken effect yet.
    Cocaine,
    Torch,
    /// The rag of a molotov cocktail: the number of the flame, and the fade-out progress in tenths.
    Flame(u8, u8),
    /// A flashbang has just exploded near the player; fade-out progress in tenths. Not part of the configured order: it
    /// takes precedence over all effects except the last heartbeats.
    Dazed(u8),
    /// A stun gun has the player: the number of the stun, and the fade-out progress in tenths. Takes precedence like
    /// [`Alert::Dazed`].
    Shock(u8, u8),
    /// The driver of an oncoming vehicle flashes the headlights at the player: the number of the flash, and its brightness
    /// (percent). Not part of the configured order: every other alert takes precedence, but not the driving effects.
    Beams(u8, u8),
    /// The two characters are holding hands, or have just let go; fade-out progress in tenths. Not part of the configured
    /// order: shown only while no other effect is active.
    Hands(u8),
}

impl Alert {
    /// The current state of `effect`, if it is active.
    pub fn of(effect: Effect, seen: Seen) -> Option<Alert> {
        match effect {
            Effect::Dying => seen.dead.then_some(Alert::Death),
            Effect::Hits | Effect::Profile | Effect::Love => seen.flash.filter(|f| f.1.effect() == effect).map(|(n, flash, long)| Alert::Flash(n, flash, long)),
            Effect::Who => seen.who.map(|(lucia, over)| Alert::Who(lucia, over)),
            Effect::Focus => seen.focus.map(Alert::Focus),
            Effect::Weak if seen.healed => Some(Alert::Healed),
            // Both are a danger to life; the health is what is left once the air is used up.
            Effect::Weak => seen.weak.then_some(Alert::Weak).or(seen.air.map(|(_, out)| Alert::Air(out))),
            Effect::Police if seen.known && seen.police != Police::Begins => Some(Alert::Known),
            Effect::Police => match seen.police {
                Police::None | Police::Reported => None,
                Police::Begins => Some(Alert::Begins),
                Police::See => Some(Alert::Chase),
                Police::Search => Some(Alert::Search(seen.apart)),
            },
            Effect::Storm => seen.bolt.map(|(which, strong)| Alert::Bolt(which, strong)),
            Effect::Adrenaline => seen.adrenaline.then_some(Alert::Adrenaline),
            // Only until it takes effect: the adrenaline effect is shown from then on.
            Effect::Joint if seen.adrenaline => None,
            Effect::Joint => seen.joint.map(Alert::Joint).or(seen.cocaine.then_some(Alert::Cocaine)),
            Effect::Torch => seen.torch.then_some(Alert::Torch),
            Effect::Flame => seen.flame.map(|(n, _, over)| Alert::Flame(n, over)),
            Effect::Drive | Effect::Water => None,
        }
    }

    /// Duration of each half period; None: the effect does not alternate. Not below [`APART`], except for the few
    /// changes of [`Alert::Begins`] and [`Alert::Known`]. That of [`Alert::Search`] is shared with the stars ([`Hunt`]).
    pub fn half(self) -> Option<Duration> {
        match self {
            Alert::Begins | Alert::Known => Some(Duration::from_millis(QUICK)),
            Alert::Chase => Some(Duration::from_millis(250)),
            Alert::Search(apart) => Some(Hunt::half(apart)),
            Alert::Weak | Alert::Air(_) | Alert::Beams(..) | Alert::Death | Alert::Healed | Alert::Flash(..) | Alert::Who(..) | Alert::Focus(_) | Alert::Bolt(..) | Alert::Adrenaline | Alert::Joint(_) | Alert::Cocaine | Alert::Torch | Alert::Flame(..) | Alert::Dazed(_) | Alert::Shock(..) | Alert::Hands(_) => None,
        }
    }

    /// Progress of the fade-out to the colour that follows, in tenths.
    pub fn over(self) -> u8 {
        match self {
            Alert::Who(_, over) | Alert::Joint(over) | Alert::Flame(_, over) | Alert::Dazed(over) | Alert::Shock(_, over) | Alert::Hands(over) => over,
            _ => 0,
        }
    }

    /// Whether `other` is the same effect, regardless of the progress of the fade-out.
    pub fn is(self, other: Alert) -> bool {
        match (self, other) {
            (Alert::Who(a, _), Alert::Who(b, _)) => a == b,
            (Alert::Flame(a, _), Alert::Flame(b, _)) | (Alert::Shock(a, _), Alert::Shock(b, _)) | (Alert::Beams(a, _), Alert::Beams(b, _)) => a == b,
            (Alert::Search(_), Alert::Search(_)) | (Alert::Air(_), Alert::Air(_)) => true,
            (Alert::Focus(_), Alert::Focus(_)) | (Alert::Joint(_), Alert::Joint(_)) | (Alert::Dazed(_), Alert::Dazed(_)) | (Alert::Hands(_), Alert::Hands(_)) => true,
            _ => self == other,
        }
    }

    /// Whether this state after `was` counts as a change of the colour ([`APART`]). A steady colour whose level follows a value
    /// of the title changes all the time, but only a little; it must not hold back other effects.
    pub fn steps(self, was: Alert) -> bool {
        self != was && !matches!((was, self), (Alert::Focus(_), Alert::Focus(_)) | (Alert::Search(_), Alert::Search(_)))
    }

    /// The colour of the effect at the time `since` its start, in its second half period if `second`. `before`: the colour
    /// that was shown as it began. `under`: the colour that was shown before it and before others of the same kind directly
    /// before it, or the one that follows it if it fades out gradually.
    pub fn colour(self, look: &Look, second: bool, since: Duration, [before, under]: [[u8; 3]; 2]) -> [u8; 3] {
        match self {
            Alert::Begins | Alert::Chase | Alert::Known => look.police[usize::from(second)],
            Alert::Search(apart) => dim(look.police[usize::from(second)], Hunt::bright(apart, look.edge)),
            Alert::Torch => look.torch,
            Alert::Hands(over) => mix(hearts(look.hearts, since).map(f32::from), under.map(f32::from), hidden(since, APPEARS, over)),
            Alert::Flame(n, over) => mix(flame(look.flame, n, since), under.map(f32::from), hidden(since, CATCHES, over)),
            // Without the clock of the heart (out.rs) at the calmest rate.
            Alert::Air(out) => gasp(look.air[usize::from(out)], under, since),
            Alert::Weak => throb(look.weak, Duration::from_millis(since.as_millis() as u64 % CALMEST), CALMEST),
            Alert::Death => heartbeat(look.death, since),
            Alert::Healed => look.healed,
            Alert::Flash(_, flash, long) => {
                let (rgb, pace) = (look.flash[flash as usize], flash.pace(long));
                match flash.effect() {
                    // Unlike the others, it appears once and slowly goes out.
                    Effect::Profile if flash == Flash::Irredeemable => wanes(rgb, [before, under], since, pace),
                    Effect::Profile if !long => glow(dim(rgb, DEED), [before, under], since, pace),
                    Effect::Love if flash == Flash::LoveDown => wanes(rgb, [before, under], since, pace),
                    Effect::Love => dawns(rgb, [before, under], since, pace),
                    _ => blaze(rgb, under, since, pace),
                }
            }
            Alert::Who(lucia, over) => mix(look.who[usize::from(lucia)].map(f32::from), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Focus(left) => dim(look.focus, left.map_or(100, |left| LEAST + (u16::from(100 - LEAST) * u16::from(left.min(100)) / 100) as u8)),
            Alert::Adrenaline => adrenaline_pulse(look.adrenaline, since),
            Alert::Cocaine => look.cocaine,
            Alert::Joint(over) => mix(look.joint.map(f32::from), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Dazed(over) => mix(look.dazed.map(f32::from), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Shock(n, over) => mix(crackle(look.stun, n, since), under.map(f32::from), f32::from(over.min(10)) / 10.0),
            Alert::Bolt(_, strong) => fade(look.bolt, under, strong, since),
            Alert::Beams(_, bright) => flare(bright, under, since),
        }
    }
}

/// Colour of the flash of an oncoming vehicle; its duration (ms), and the part of it in which it fades out.
const BEAMS: [u8; 3] = PALETTE[21];
pub(crate) const FLARES: u64 = 200;
const SOFTLY: f32 = 120.0;

fn flare(bright: u8, under: [u8; 3], since: Duration) -> [u8; 3] {
    let left = ((FLARES as f32 - since.as_millis().min(10_000) as f32) / SOFTLY).clamp(0.0, 1.0);
    mix(under.map(f32::from), dim(BEAMS, bright).map(f32::from), left * left * (3.0 - 2.0 * left))
}

/// The colours of the flashes while the air under water runs out, and once none is left; and the share of the colour of the
/// water that the bar has between them. Without it a light blue would hardly stand out near the surface.
pub(crate) const AIR: [[u8; 3]; 2] = [[45, 150, 255], RED];
pub(crate) const BETWEEN: f32 = 0.4;
/// A flash while the air runs out, over the colour of the water: rise time, time at full brightness and decay time (ms).
const GASP: [f32; 3] = [70.0, 70.0, 330.0];

fn gasp(rgb: [u8; 3], under: [u8; 3], since: Duration) -> [u8; 3] {
    let [rise, full, falls] = GASP;
    let ms = since.as_millis().min(60_000) as f32;
    let share = if ms < rise { ms / rise } else { 1.0 - ((ms - rise - full) / falls).clamp(0.0, 1.0) };
    mix(under.map(|v| BETWEEN * f32::from(v)), rgb.map(f32::from), share * share * (3.0 - 2.0 * share))
}

/// The engine of the player's car has drowned: the time in which the colour of its speed turns into that of the water, then two
/// dark moments with the colour between them, and the time in which its rest goes out (ms).
const SOAKS: f32 = 2000.0;
const GUTTERS: [f32; 3] = [180.0, 320.0, 180.0];
const EXPIRES: f32 = 700.0;
/// The brightness between the dark moments, and of that rest.
const GUTTERED: [f32; 2] = [0.85, 0.55];

/// The colour at the time `since` then. `from`: the colour that was shown.
pub(crate) fn drowns(from: [u8; 3], water: [u8; 3], since: Duration) -> [u8; 3] {
    let ms = since.as_millis().min(60_000) as f32;
    let lit = |share: f32| mix([0.0; 3], water.map(f32::from), share);
    let [first, between, second] = GUTTERS;
    match ms - SOAKS {
        over if over < 0.0 => mix(from.map(f32::from), water.map(f32::from), soft(ms / SOAKS)),
        over if over < first => [0; 3],
        over if over < first + between => lit(GUTTERED[0]),
        over if over < first + between + second => [0; 3],
        over => lit(GUTTERED[1] * (1.0 - soft((over - first - between - second) / EXPIRES))),
    }
}

/// Brightness of the colour of Focus when nothing of it is left (percent).
const LEAST: u8 = 15;

/// The share of the colour below that an effect leaves visible while it appears within the first `appears` seconds, and while it
/// fades out (`over`, in tenths).
fn hidden(since: Duration, appears: f32, over: u8) -> f32 {
    (1.0 - since.as_secs_f32() / appears).max(f32::from(over.min(10)) / 10.0).clamp(0.0, 1.0)
}

/// Time in which the flame of a rag appears (s).
const CATCHES: f32 = 0.3;
/// Its highest brightness, relative to that of the light bar in the same colour, and the share of it by which it dims at most.
const FLAME: f32 = 0.32;
const DIMS: f32 = 0.30;
/// The dimmer, the deeper its hue: at most by this share the weaker components of the colour lose more than the strongest one.
const DEEPER: f32 = 0.35;
/// The brightness moves smoothly between a bright and a dim level in turn, one in each period of [`SWAYS`] ms, up to [`LATE`]
/// ms after its beginning. The levels are thus 340 to 620 ms apart, and the brightness reverses at most three times per second.
const SWAYS: u64 = 480;
const LATE: u64 = 140;

/// The colour of a flame at its brightest.
pub(crate) fn brightest_flame(rgb: [u8; 3]) -> [u8; 3] {
    rgb.map(|v| (FLAME * f32::from(v)).round() as u8)
}

/// A flame `since` it was lit, in the colour `rgb`: a soft glow that dims a little at irregular intervals. `n`: its number, as
/// each flame moves differently.
fn flame(rgb: [u8; 3], n: u8, since: Duration) -> [f32; 3] {
    const STEP: u64 = 20;
    // A random number from 0 to 1 for each period, the same at every call.
    let random = |period: u64, which: u32| {
        let mut x = (period as u32).wrapping_mul(0x9E37_79B9) ^ (u32::from(n) << 1 | which).wrapping_mul(0x85EB_CA6B);
        for by in [0x2C1B_3C6D_u32, 0x297A_2D39] {
            x = (x ^ x >> 15).wrapping_mul(by);
        }
        (x ^ x >> 15) as f32 / u32::MAX as f32
    };
    let at = |period: u64| period * SWAYS + (random(period, 0) * LATE as f32) as u64;
    // How far it dims is different each time. It is dim when it is lit, and grows within the first half second.
    let dips = |period: u64| if period % 2 == 0 { 0.25 * random(period, 1) } else { 0.5 + 0.5 * random(period, 1) };
    let ms = since.as_millis().min(3_600_000) as u64 / STEP * STEP + SWAYS;
    let from = ms / SWAYS - u64::from(ms < at(ms / SWAYS));
    let passed = (ms - at(from)) as f32 / (at(from + 1) - at(from)) as f32;
    let dip = dips(from) + (dips(from + 1) - dips(from)) * (0.5 - 0.5 * (std::f32::consts::PI * passed).cos());
    let (full, most) = (rgb.map(f32::from), f32::from(rgb.into_iter().max().unwrap_or(0).max(1)));
    let deep = full.map(|v| v * (1.0 - DEEPER * dip * (1.0 - v / most)));
    // The deeper hue does not make it dimmer than intended.
    let share = FLAME * (1.0 - DIMS * dip) * luminance(full) / luminance(deep).max(0.001);
    deep.map(|v| v * share)
}

/// Colours of the two hearts while the characters hold hands: by default those of Jason and Lucia.
pub(crate) const HEARTS: [[u8; 3]; 2] = [PALETTE[11], PALETTE[16]];

/// Time in which the hearts appear (s).
const APPEARS: f32 = 0.8;
/// Level of the light between two heartbeats, and at the two maxima of a heartbeat: a quiet heart at rest.
const RESTS: f32 = 0.32;
const BEATS: [f32; 2] = [0.58, 0.48];
/// Times (ms): one heartbeat per [`CALM`]. The light starts to rise with the two beats in R2 ([`crate::hands::beats`], twice as
/// often), rises for [`RISES`] and falls for [`FALLS`]. The colour changes in the pause, from [`PASSES`] on.
const CALM: u64 = 2000;
const BEGINS: [f32; 2] = [0.0, 280.0];
const RISES: f32 = 200.0;
const FALLS: [f32; 2] = [300.0, 900.0];
const PASSES: f32 = 1100.0;

/// The colour at the time `since` the characters began to hold hands: slow, soft heartbeats, in the two colours in turn. The
/// light is never dark, and neither its level nor its colour changes abruptly.
fn hearts(two: [[u8; 3]; 2], since: Duration) -> [u8; 3] {
    const STEP: u64 = 20;
    let ms = since.as_millis() as u64 / STEP * STEP;
    let at = (ms % CALM) as f32;
    let beat = |i: usize| {
        let t = at - BEGINS[i];
        let share = if t < RISES { soft(t / RISES) } else { 1.0 - soft((t - RISES) / FALLS[i]) };
        RESTS + (BEATS[i] - RESTS) * share
    };
    let level = beat(0).max(beat(1));
    let this = usize::from(ms / CALM % 2 == 1);
    let next = soft((at - PASSES) / (CALM as f32 - PASSES));
    std::array::from_fn(|i| (level * (f32::from(two[this][i]) * (1.0 - next) + f32::from(two[1 - this][i]) * next)).round() as u8)
}

/// The last heartbeats when the player dies: for each pair of beats its beginning, the delay of its second beat (ms), and the
/// level of the light. The heart becomes slower and weaker. It has stopped before the title's picture of the death ends,
/// which lasts 7.5 s. The times are also those of the actuators (haptics/heart.rs).
pub(crate) const LAST_BEATS: [(u64, u64, f32); 4] = [(0, 320, 1.0), (1200, 400, 0.62), (2720, 480, 0.36), (4520, 560, 0.18)];

/// End of the pulse as adrenaline takes effect (ms after the heartbeat that is felt then, haptics/heart.rs); the colour is
/// steady from then on.
pub(crate) const ADRENALINE_END: u64 = 1200;

/// The adrenaline colour at the time `since` that heartbeat: it appears at full brightness, dims once and returns.
pub(crate) fn adrenaline_pulse(rgb: [u8; 3], since: Duration) -> [u8; 3] {
    const STEP: u64 = 40;
    /// End of the full brightness, time of the minimum (ms), and its level.
    const FLASH: f32 = 120.0;
    const LOWEST: f32 = 360.0;
    const DIPS: f32 = 0.35;
    let ms = (since.as_millis().min(60_000) as u64 / STEP * STEP) as f32;
    let dips = if ms < LOWEST { soft((ms - FLASH) / (LOWEST - FLASH)) } else { 1.0 - soft((ms - LOWEST) / (ADRENALINE_END as f32 - LOWEST)) };
    rgb.map(|v| (f32::from(v) * (1.0 - (1.0 - DIPS) * dips)).round() as u8)
}

/// A smooth course from 0 to 1 for `x` from 0 to 1.
fn soft(x: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * x.clamp(0.0, 1.0)).cos()
}

/// The colour at the time `since` the player died ([`LAST_BEATS`]); dark in between and afterwards.
pub(crate) fn heartbeat(rgb: [u8; 3], since: Duration) -> [u8; 3] {
    const STEP: u64 = 40;
    const FADES: f32 = 280.0;
    let ms = since.as_millis().min(60_000) as u64 / STEP * STEP;
    let Some((begins, dub, level)) = LAST_BEATS.into_iter().rev().find(|pair| pair.0 <= ms) else { return [0; 3] };
    let t = ms - begins;
    let beat = |after: u64| (1.0 - t.checked_sub(after).map_or(1.0, |t| t as f32 / FADES)).max(0.0);
    let level = level * beat(0).max(0.75 * beat(dub));
    rgb.map(|v| (f32::from(v) * level).round() as u8)
}

/// Short flashes for events that the title also marks on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Flash {
    /// A ped shot by the player can no longer fight but is alive.
    Down,
    Killed,
    /// The Criminal Profile: a violent action (a purple devil in the title), or a professional one (a yellow one).
    ProfileDown,
    ProfileUp,
    /// The relationship of Jason and Lucia: it has decreased (a broken heart in the title), or increased (a pink
    /// heart).
    LoveDown,
    LoveUp,
    /// The Criminal Profile has reached another level; the title marks each of them with a devil of a different colour.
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

    /// Timing of the flash; `long`: for a whole level. The flashes of the relationship and of the profile are longer, as
    /// [`FLASH`] is too short for them. A new level of the profile is dark first and then slow, so that it stands out in a
    /// chase: at 0.3 s each, the orange of [`Flash::Hardened`] is not noticeable between the red of the police and the red of
    /// a kill.
    pub fn pace(self, long: bool) -> Pace {
        let (dark, each, times) = match (self.effect(), long) {
            (Effect::Love, false) => (0, 2600, 1),
            (Effect::Love, true) => (0, 1200, 3),
            (Effect::Profile, long) if self == Flash::Irredeemable => (0, if long { 5400 } else { 2600 }, 1),
            (Effect::Profile, false) => (0, 1480, 1),
            (_, false) => (0, FLASH, 1),
            (_, true) => (240, 1120, 3),
        };
        Pace { dark, each, times }
    }
}

/// Timing of a flash (ms): the dark time before it, the duration of one repetition including its dark end, and the
/// number of repetitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    dark: u64,
    each: u64,
    times: u64,
}

impl Pace {
    /// Total duration (ms).
    pub fn lasts(self) -> u64 {
        self.dark + self.each * self.times
    }
}

/// Duration of most flashes (ms).
pub(crate) const FLASH: u64 = 700;

/// Brightness of the colour for a change of the profile that is not a new level (percent of the perceived one).
const DEED: u8 = 65;

/// The colour `before` turns softly into `rgb`, which stays and fades out to `under`, within the duration of `pace`.
fn glow(rgb: [u8; 3], [before, under]: [[u8; 3]; 2], since: Duration, pace: Pace) -> [u8; 3] {
    const STEP: u64 = 40;
    const RISES: f32 = 240.0;
    const FALLS: f32 = 640.0;
    let ms = (since.as_millis().min(60_000) as u64 / STEP * STEP) as f32;
    if ms < RISES {
        return mix(before.map(f32::from), rgb.map(f32::from), soft(ms / RISES));
    }
    mix(under.map(f32::from), rgb.map(f32::from), soft((pace.lasts() as f32 - ms) / FALLS))
}

/// Brightness of the repetitions of [`wanes`] and, in reverse order, of [`dawns`] (percent of the perceived one).
const TOPS: [f32; 3] = [100.0, 70.0, 45.0];

/// The bar goes dark and lights up slowly in `rgb`: to the eye it becomes evenly brighter, stays for a moment and gives way to
/// `under`. If it is repeated, it is brighter each time.
fn dawns(rgb: [u8; 3], [before, under]: [[u8; 3]; 2], since: Duration, pace: Pace) -> [u8; 3] {
    const STEP: u64 = 40;
    const DARK: u64 = 160;
    const STAYS: u64 = 200;
    const FALLS: u64 = 240;
    let ms = since.as_millis().min(60_000) as u64 / STEP * STEP;
    let round = (ms / pace.each).min(pace.times - 1);
    let (ms, last) = (ms - round * pace.each, round + 1 == pace.times);
    let top = TOPS[((pace.times - 1 - round) as usize).min(TOPS.len() - 1)];
    let full = pace.each - FALLS - STAYS;
    if ms < DARK {
        let from = if round == 0 { before } else { [0; 3] };
        mix(from.map(f32::from), [0.0; 3], soft(ms as f32 / (DARK - STEP) as f32))
    } else if ms < full + STAYS {
        dim(rgb, (top * (((ms - DARK) as f32) / (full - DARK) as f32).min(1.0)).round() as u8)
    } else {
        let to = if last { under } else { [0; 3] };
        mix(dim(rgb, top as u8).map(f32::from), to.map(f32::from), soft((ms - full - STAYS) as f32 / FALLS as f32))
    }
}

/// The colour `before` turns into `rgb`, which goes out slowly, like a light that dies: to the eye it becomes evenly dimmer until
/// the bar is dark. If it is repeated, it is dimmer each time. In the end `under` returns.
fn wanes(rgb: [u8; 3], [before, under]: [[u8; 3]; 2], since: Duration, pace: Pace) -> [u8; 3] {
    const STEP: u64 = 40;
    const RISES: u64 = 200;
    const STAYS: u64 = 120;
    const DARK: u64 = 160;
    const RETURNS: u64 = 280;
    let ms = since.as_millis().min(60_000) as u64 / STEP * STEP;
    let round = (ms / pace.each).min(pace.times - 1);
    let (ms, last) = (ms - round * pace.each, round + 1 == pace.times);
    let top = TOPS[(round as usize).min(TOPS.len() - 1)];
    let goes_out = pace.each - DARK - if last { RETURNS } else { 0 };
    let from = if round == 0 { before } else { [0; 3] };
    if ms < RISES {
        mix(from.map(f32::from), dim(rgb, top as u8).map(f32::from), soft(ms as f32 / RISES as f32))
    } else if ms < goes_out {
        let left = 1.0 - ms.saturating_sub(RISES + STAYS) as f32 / (goes_out - RISES - STAYS) as f32;
        dim(rgb, (top * left.min(1.0)).round() as u8)
    } else if ms < goes_out + DARK {
        [0; 3]
    } else {
        mix([0.0; 3], under.map(f32::from), soft((ms - goes_out - DARK) as f32 / RETURNS as f32))
    }
}

/// `rgb`, then a fade to dark in steps, timed by `pace`; after the last repetition a fade from dark to `under`. The
/// dark phase makes the flash visible over any colour, including its own.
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

/// Duration of the colour of the character to whom the player has switched (ms).
pub(crate) const WHO: u64 = 2000;

/// Progress of its fade-out `ms` after the switch, in tenths: it takes the last 0.6 s. None: ended.
pub(crate) fn who_over(ms: u64) -> Option<u8> {
    const OVER: u64 = 600;
    (ms < WHO).then(|| (ms.saturating_sub(WHO - OVER) * 10 / OVER) as u8)
}

/// Progress of the fade-out of the light of a flashbang `ms` after it, in tenths, for a total duration of `lasts` (ms):
/// fast at first, then slower. None: ended.
pub(crate) fn dazed_over(ms: u64, lasts: u64) -> Option<u8> {
    /// Time at full brightness (ms).
    const WHOLE: u64 = 250;
    let part = ms.saturating_sub(WHOLE) as f32 / lasts.saturating_sub(WHOLE).max(1) as f32;
    (ms < lasts).then(|| (10.0 * (1.0 - (1.0 - part).powi(2))) as u8)
}

/// Duration of a flash of lightning, including the return of the previous colour.
pub(crate) const BOLT: Duration = Duration::from_millis(720);

/// `bolt` at once (at half brightness if it is a faint one), fading to dark in steps, then `under` fades in. The two
/// colours are never mixed: white over the red of a high engine speed would be pink.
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

/// Interval between two beats of the heart at the threshold of low health (ms).
const CALMEST: u64 = 1200;

/// The pulse of low health becomes dimmer while the player is not hurt again: for how long it has its full brightness, how long
/// it takes to become dimmer (ms), and the brightness that remains.
const CALMS: (u64, u64, f32) = (4000, 3000, 0.35);

/// Brightness of the pulse this long after the last damage (ms), in steps, as every change is a report to the controller.
pub(crate) fn calms(since: u64) -> f32 {
    const STEPS: f32 = 12.0;
    let (full, takes, left) = CALMS;
    let part = (since.saturating_sub(full) as f32 / takes as f32).min(1.0);
    1.0 - (1.0 - left) * (part * STEPS).floor() / STEPS
}

/// One beat of the heart in `rgb`, `since` it began, with `every` ms to the next one: the light rises quickly and fades until
/// shortly before the next beat. One flash per beat, so 1.4 per second at most. A beat that is late stays dim.
pub(crate) fn throb(rgb: [u8; 3], since: Duration, every: u64) -> [u8; 3] {
    const STEP: u64 = 40;
    const RISES: f32 = 80.0;
    const DIM: f32 = 0.12;
    let ms = (since.as_millis().min(60_000) as u64 / STEP * STEP) as f32;
    let falls = 0.75 * every as f32 - RISES;
    // Most of the rise is in its first step, so that its brightness and its red component turn at the same time ([`Turns`]).
    let share = if ms < RISES { (std::f32::consts::FRAC_PI_2 * ms / RISES).sin() } else { (1.0 - (ms - RISES) / falls.max(1.0)).max(0.0).powi(2) };
    rgb.map(|v| (f32::from(v) * (DIM + (1.0 - DIM) * share)).round() as u8)
}

/// The colour of an electric shock `since` it began: arcs at irregular intervals, each at once at its brightest, nearly white,
/// and gone within a tenth of a second, over a faint glow. The first one is the strongest. Two arcs are at least 340 ms apart,
/// so that there are at most three flashes per second; the flicker of the glow is too small to count as one ([`Turns`]).
/// `n`: the number of the shock, as each one is different.
fn crackle(rgb: [u8; 3], n: u8, since: Duration) -> [f32; 3] {
    const STEP: u64 = 30;
    const EVERY: u64 = 400;
    const LATE: f32 = 60.0;
    const FADES: f32 = 70.0;
    const GLOW: [f32; 2] = [0.12, 0.20];
    let random = |of: u64, which: u32| {
        let mut x = (of as u32).wrapping_mul(0x9E37_79B9) ^ (u32::from(n) << 2 | which).wrapping_mul(0x85EB_CA6B);
        for by in [0x2C1B_3C6D_u32, 0x297A_2D39] {
            x = (x ^ x >> 15).wrapping_mul(by);
        }
        (x ^ x >> 15) as f32 / u32::MAX as f32
    };
    let ms = since.as_millis().min(60_000) as u64 / STEP * STEP;
    let begins = |arc: u64| arc * EVERY + if arc == 0 { 0 } else { (random(arc, 0) * LATE) as u64 };
    let arc = ms / EVERY - u64::from(ms < begins(ms / EVERY));
    let level = if arc == 0 { 1.0 } else { 0.65 + 0.35 * random(arc, 1) } * (-((ms - begins(arc)) as f32) / FADES).exp();
    let glow = GLOW[0] + (GLOW[1] - GLOW[0]) * random(ms / STEP, 2);
    // The brighter, the whiter.
    let full = rgb.map(f32::from);
    let white = f32::from(rgb.into_iter().max().unwrap_or(0));
    full.map(|v| (v + (white - v) * 0.6 * level) * (glow + (1.0 - glow) * level))
}

/// The configured colours and options of the light bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// For full throttle and for full brake; None: the colour that is shown without the blinking, or the layer's if
    /// that is black.
    pub gas: Option<[u8; 3]>,
    pub brake: Option<[u8; 3]>,
    /// Boats and aircraft: the colours of L2 and of R2 while they are pulled, and that of the beacon.
    pub throttle: [[u8; 3]; 2],
    pub beacon: [u8; 3],
    pub shift: [u8; 3],
    /// For low and medium engine speeds and for those near the redline.
    pub revs: [[u8; 3]; 3],
    pub weak: [u8; 3],
    pub healed: [u8; 3],
    /// Indexed by [`Flash`].
    pub flash: [[u8; 3]; Flash::ALL.len()],
    /// In alternation while the two characters are holding hands.
    pub hearts: [[u8; 3]; 2],
    /// The colours of Jason and Lucia, shown when the player switches to them.
    pub who: [[u8; 3]; 2],
    pub bolt: [u8; 3],
    pub adrenaline: [u8; 3],
    pub joint: [u8; 3],
    pub cocaine: [u8; 3],
    pub death: [u8; 3],
    pub dazed: [u8; 3],
    /// In alternation while the police are after the player.
    pub police: [[u8; 3]; 2],
    pub torch: [u8; 3],
    pub flame: [u8; 3],
    /// Without an effect; None: the layer's own colour.
    pub base: Option<[u8; 3]>,
    /// The metal detector's lamp is shown as fast as it flashes, without the limit of [`Turns`].
    pub exact: bool,
    /// Brightness of the light bar in percent, for everything that it shows (see [`dim`]).
    pub bright: u8,
    /// How braking changes the colour of the engine speed; None: not at all.
    pub braking: Option<Braking>,
    /// The colour of the handbrake at a standstill; None: it is not shown.
    pub handbrake: Option<[u8; 3]>,
    /// Whether the gauges run once through their range as the engine starts, and whether the bar goes dark at a gear change.
    pub gauges: bool,
    pub cuts: bool,
    /// The depth at which the water colour is darkest (m); None: it is the same at every depth.
    pub depth: Option<f32>,
    /// While the air runs out, and once none is left.
    pub air: [[u8; 3]; 2],
    /// The colour of the water at its surface.
    pub water: [u8; 3],
    pub focus: [u8; 3],
    pub stun: [u8; 3],
    /// Brightness at the edge of the area that the police search (percent); None: the same everywhere.
    pub edge: Option<u8>,
    /// Priority of the effects, highest first.
    pub order: [Effect; EFFECTS.len()],
}

/// How braking changes the colour of the engine speed: it gets darker ([`brakes`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Braking {
    /// The colour flashes while the ABS works.
    pub flashes: bool,
}

/// The order in [`Look::default`], used by the unit tests; the mod's own order comes from settings.rs.
const TRIED: [Effect; EFFECTS.len()] = {
    use Effect::*;
    [Dying, Hits, Profile, Love, Who, Focus, Weak, Police, Torch, Flame, Adrenaline, Joint, Drive, Storm, Water]
};

impl Default for Look {
    fn default() -> Self {
        Look { gas: None, brake: None, throttle: [PALETTE[2], PALETTE[11]], beacon: RED, shift: RED, revs: [dim(PALETTE[4], 50), PALETTE[2], RED], weak: RED, healed: PALETTE[7], joint: PALETTE[6], cocaine: PALETTE[20], flash: [PALETTE[4], RED, PALETTE[15], PALETTE[4], PALETTE[24], PALETTE[17], PALETTE[4], PALETTE[2], PALETTE[15], PALETTE[24], PALETTE[25]], hearts: HEARTS, who: [PALETTE[11], PALETTE[16]], bolt: PALETTE[20], adrenaline: PALETTE[4], death: RED, dazed: PALETTE[20], police: [RED, PALETTE[13]], torch: PALETTE[20], flame: PALETTE[2], base: None, exact: false, bright: 100, braking: Some(Braking { flashes: true }), handbrake: Some(PALETTE[4]), gauges: true, cuts: true, air: AIR, water: PALETTE[10], depth: Some(40.0), focus: PALETTE[15], stun: PALETTE[22], edge: Some(20), order: TRIED }
    }
}

impl Look {
    /// The colour to blink in for `p`; None: the colour that is shown without the blinking.
    pub fn of(&self, p: Pedal) -> Option<[u8; 3]> {
        match p {
            Pedal::Gas => self.gas,
            Pedal::Brake => self.brake,
            Pedal::Shift => Some(self.shift),
        }
    }
}

/// Share of the redline from which on the shift light is on, and the share below which it goes off again.
const SHIFT: f32 = 0.92;
const SHIFTED: f32 = 0.87;
/// Minimum change of the engine speed (0 to 1, from idle to the redline) for a new colour, and the minimum time between
/// two such changes.
pub(crate) const APART_T: f32 = 0.04;
pub(crate) const STEP: Duration = Duration::from_millis(60);

/// The engine speed for the light bar. `mode` (`rpm_light`): 0 off, 1 the shift light, 2 the colours, 3 both. None:
/// disabled, not a road vehicle, or no valid values.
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

/// Whether the engine runs: it turns, or it is an electric one (a single gear) that is switched on.
fn on(e: &Engine) -> bool {
    e.rpm > 0.0 || e.top <= 1 && e.on
}

/// The same without the starter, which turns the engine at less than half of its idle speed (pedals.rs).
pub(crate) fn runs(e: &Engine) -> bool {
    on(e) && (e.rpm >= 0.5 * e.idle || e.top <= 1)
}

/// Whether the engine runs and its values are plausible.
fn turns(e: &Engine) -> bool {
    on(e) && e.redline > e.idle && e.redline > 0.0
}

/// Engine speed from idle (0) to the redline (1).
fn revs(e: &Engine) -> f32 {
    ((e.rpm - e.idle) / (e.redline - e.idle)).clamp(0.0, 1.0)
}

/// The light bar in a boat or an aircraft, as configured by `by`: for the engine speed and for the speed (`share` of
/// the top speed) a [`Rev`], shown in the colours of a car; for the others the effect itself. Nothing before the engine
/// is started.
pub(crate) fn craft(now: &Now, engine: Option<Engine>, share: Option<f32>, by: Option<Craft>) -> (Option<Rev>, Option<Craft>) {
    let by = by.filter(|_| now.in_vehicle && !now.paused && !now.air_start && !now.kayak && !now.inflatable);
    let t = match by {
        Some(Craft::Engine) => engine.filter(turns).map(|e| revs(&e)),
        Some(Craft::Speed) => share,
        _ => None,
    };
    (t.map(|t| Rev { t: Some(t), near: None, flat: None }), by.filter(|by| matches!(by, Craft::Throttle | Craft::Beacon)))
}

/// Travel of L2 and R2 as shown by the light bar (0 to 1), `passed` seconds after it was `was`: it rises in 0.15 s and
/// falls in 1.2 s, so that the light does not flicker if a trigger is pressed in quick succession.
pub(crate) fn pulled(was: [f32; 2], pulls: [u8; 2], passed: f32) -> [f32; 2] {
    const UP: f32 = 0.15;
    const DOWN: f32 = 1.2;
    std::array::from_fn(|i| {
        let to = (f32::from(pulls[i].saturating_sub(10)) / 235.0).min(1.0);
        if to > was[i] { to.min(was[i] + passed / UP) } else { to.max(was[i] - passed / DOWN) }
    })
}

/// Minimum time between two changes between the colours of L2 and R2.
pub(crate) const SIDES: Duration = Duration::from_millis(350);

/// `under` blended with the colours of L2 and R2 according to their travel, in steps; that of `top` (0 or 1) covers the
/// other one. None: neither is pulled.
pub(crate) fn throttle(pulled: [f32; 2], top: usize, colours: [[u8; 3]; 2], under: [u8; 3]) -> Option<[u8; 3]> {
    const STEPS: f32 = 24.0;
    let share = pulled.map(|p| (p * STEPS).round() / STEPS);
    let mut rgb = under.map(f32::from);
    for i in [1 - top.min(1), top.min(1)] {
        rgb = std::array::from_fn(|c| rgb[c] + (f32::from(colours[i][c]) - rgb[c]) * share[i]);
    }
    (share != [0.0; 2]).then(|| rgb.map(|v| v.round() as u8))
}

/// Period of the beacon (ms): one flash per second.
pub(crate) const TURN: u64 = 1000;

/// The colour of the beacon `ms` after it was switched on, over `under`, the colour that is shown without it.
pub(crate) fn beacon(rgb: [u8; 3], under: [u8; 3], ms: u64) -> [u8; 3] {
    fade(rgb, under, true, Duration::from_millis(ms % TURN))
}

/// Whether the shift light is on; `was`: its previous state.
pub(crate) fn shift(rev: Option<Rev>, was: bool) -> bool {
    rev.and_then(|r| r.near).is_some_and(|n| over(n, was))
}

/// Whether the engine speed (`share` of the redline) counts as near the redline; `was`: the previous state, for the
/// hysteresis.
pub(crate) fn over(share: f32, was: bool) -> bool {
    share >= if was { SHIFTED } else { SHIFT }
}

/// The colour for an engine speed (0 to 1): the first one of `revs` up to 0.45, then gradually the second one (0.72)
/// and the third one (0.92).
pub(crate) fn tint(t: f32, revs: [[u8; 3]; 3]) -> [u8; 3] {
    const STOPS: [f32; 3] = [0.45, 0.72, 0.92];
    match STOPS.iter().position(|&s| t < s) {
        None => revs[2],
        Some(0) => revs[0],
        Some(i) => mix(revs[i - 1].map(f32::from), revs[i].map(f32::from), (t - STOPS[i - 1]) / (STOPS[i] - STOPS[i - 1])),
    }
}

/// The bit of the player lights with which they are applied at once, without a fade-in.
pub(crate) const AT_ONCE: u8 = 0x20;

/// The five player lights for `stars` (1 to 6), filled from the right like the stars in the game; the lowest bit is the
/// leftmost light. `since`: how long they have been shown in this state. Six stars: all five lights, the middle one
/// blinking. `lost`: the police search for the player, and whether the stars are dark at the moment: all blink, like the stars
/// in the game ([`Hunt`]).
pub(crate) fn stars(stars: u8, lost: Option<bool>, since: Duration) -> u8 {
    let dark = since.as_millis() / 500 % 2 == 1;
    AT_ONCE | match (stars, lost) {
        (_, Some(true)) => 0,
        (6.., None) if dark => 0x1B,
        (n, _) => 0x1F & !(0x1F >> n.min(5)),
    }
}

/// While the title loads, one player light after the other is lit, from the left to the right and back: from this time on (ms), and how
/// long each of them.
const LOADED: u64 = 1000;
const EACH: u64 = 300;

/// The player lights after `ms` of loading. None: not yet.
pub(crate) fn runner(ms: u64) -> Option<u8> {
    let step = ms.checked_sub(LOADED)? / EACH % 8;
    Some(AT_ONCE | 1 << if step < 5 { step } else { 8 - step })
}

/// The fuel in the tank, for the player lights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fuel {
    /// Content of the tank, in thousandths.
    pub share: u16,
    /// The tank is being filled.
    pub fills: bool,
}

impl Fuel {
    /// Number of lights that are lit: each stands for a fifth of the tank and is lit as long as there is something left of it.
    pub fn lit(self) -> u8 {
        self.share.min(1000).div_ceil(200) as u8
    }

    /// The player lights, filled from the left, so that they go out from right to left. Under a tenth of the tank the last one
    /// blinks: it is dark for one second out of two.
    pub fn lights(self, since: Duration) -> u8 {
        let low = self.share < 100 && !self.fills;
        gauge(if low { u8::from(since.as_millis() / 1000 % 2 == 0) } else { self.lit() })
    }
}

/// The player lights with the first `lit` of them from the left.
pub(crate) fn gauge(lit: u8) -> u8 {
    AT_ONCE | ((1 << lit.min(5)) - 1)
}

/// Duration of the gauge check as an engine starts: from low revs to the redline, and the same time back (ms).
pub(crate) const SWEEP: u64 = 600;

/// The engine speed (0 to 1) that the light bar shows `ms` after the check began. None: it is over.
pub(crate) fn swept(ms: u64) -> Option<f32> {
    let t = ms as f32 / SWEEP as f32;
    (ms < 2 * SWEEP).then(|| if t < 1.0 { t } else { 2.0 - t })
}

/// Number of player lights at that time: all of them until the revs fall, then one after the other goes out down to `left`.
pub(crate) fn drops(ms: u64, left: u8) -> u8 {
    let gone = ms.saturating_sub(SWEEP) as f32 / SWEEP as f32;
    let left = left.min(5);
    left + (f32::from(5 - left) * (1.0 - gone)).ceil().max(0.0) as u8
}

/// Bit position from which on the brightness of the player lights is stored beside them, with the controller's values:
/// 0 full, 1 medium, 2 low.
pub(crate) const LEVEL: u8 = 6;

/// Duration of each half period of the blinking: 2 flashes per second at full throttle, 2.2 at full brake and for the
/// shift light.
pub(crate) fn half(p: Pedal) -> Duration {
    Duration::from_millis(if p == Pedal::Gas { 250 } else { 225 })
}

/// Minimum time between two changes of the colour, whatever the pedals do (start, change of the half period, end,
/// throttle and brake in alternation): 3 flashes per second or more can be harmful, so there are 2.2 at most.
pub(crate) const APART: Duration = Duration::from_millis(225);

/// Limits the flashes of the light bar for any combination of effects: its brightness, or the red component in it, may
/// reverse (from rising to falling or back, by a tenth of the maximum) six times within a second. That is three
/// flashes.
#[derive(Clone, Copy)]
pub(crate) struct Turns {
    /// For the brightness and for the red component: whether it rises, and the last extreme value. None: no colour yet.
    way: Option<[(Option<bool>, f32); 2]>,
    /// Times of the last six reversals, the oldest first.
    at: [Option<Instant>; 6],
}

/// Perceived brightness of a colour, in the unit of its components.
fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

impl Turns {
    pub const NEW: Turns = Turns { way: None, at: [None; 6] };

    /// No reversal yet, with `rgb` on the controller (None: unknown).
    pub fn none(rgb: Option<[u8; 3]>) -> Turns {
        Turns { way: rgb.map(|rgb| Turns::light(rgb).map(|v| (None, v))), ..Turns::NEW }
    }

    /// Perceived brightness of `rgb`, and its red component (0 to 1).
    pub fn light(rgb: [u8; 3]) -> [f32; 2] {
        let [r, g, b] = rgb.map(|v| f32::from(v) / 255.0);
        [luminance([r, g, b]), (r - g - b).max(0.0)]
    }

    /// The state after the controller has received `rgb` at the time `at`; None: it is too soon for that colour.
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

/// Level of [`shade`] for the shift light: it dims between its flashes.
pub(crate) const SHIFT_LEVEL: u8 = 1;

/// The colour to show: `theirs`, or in the dark half (`dark`) a quarter of it (level 1) or none (2). A dim colour, such
/// as the default blue, keeps more, as a quarter of it looks as dark as none.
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

/// `rgb` at `percent` of its perceived brightness: half of it is a quarter of the light.
pub(crate) fn dim(rgb: [u8; 3], percent: u8) -> [u8; 3] {
    let share = (f32::from(percent.min(100)) / 100.0).powi(2);
    rgb.map(|v| (f32::from(v) * share).round() as u8)
}

/// Time in which the default colour goes dark during a storm, and time in which it returns (s).
const GONE: f32 = 1.0;
const BACK: f32 = 3.0;

/// Share of the default colour (0 to 1), `passed` seconds after it was `was`. With a visible flash of lightning
/// (`flash`) it is 0 at once, as the flash covers the change.
pub(crate) fn calm(was: f32, passed: f32, storm: bool, flash: bool) -> f32 {
    match (storm, flash) {
        (true, true) => 0.0,
        (true, false) => (was - passed / GONE).max(0.0),
        (false, _) => (was + passed / BACK).min(1.0),
    }
}

/// Fade-in and fade-out time of the water colour (s): waves over the player's head cause no flashes.
const SOAK: f32 = 0.7;

/// Share of the water colour (0 to 1), `passed` seconds after it was `was`.
pub(crate) fn soaked(was: f32, passed: f32, water: bool) -> f32 {
    if water { (was + passed / SOAK).min(1.0) } else { (was - passed / SOAK).max(0.0) }
}

/// The colour `rgb` of the water at a depth of `m` metres: blue at 15 m, and darker from there on, down to `deepest`.
pub(crate) fn deep(rgb: [u8; 3], m: f32, deepest: f32) -> [u8; 3] {
    const BLUE: [f32; 3] = [0.0, 0.0, 255.0];
    const BLUE_AT: f32 = 15.0;
    const DARKEST: f32 = 15.0;
    let blue = mix(rgb.map(f32::from), BLUE, (m / BLUE_AT).clamp(0.0, 1.0));
    let down = ((m - BLUE_AT) / (deepest - BLUE_AT).max(1.0)).clamp(0.0, 1.0);
    dim(blue, (100.0 - (100.0 - DARKEST) * down).round() as u8)
}

/// The share of the travel of L2 from which on braking makes the colour of the engine speed darker, and the brightness of that
/// colour at the end of the travel (percent).
const BRAKES_FROM: f32 = 0.5;
pub(crate) const BRAKED_TO: u8 = 15;

/// How far L2 brakes a car or a motorcycle, from [`BRAKES_FROM`] to the end of its travel (0 to 1). None: it does not brake (in
/// reverse, on foot, or while the wheels spin on the spot).
pub(crate) fn brakes(now: &Now) -> Option<f32> {
    let brake = match now.kind {
        Kind::Motorcycle => now.rolls != Rolls::Back,
        _ => now.titles[0].is_some_and(t::is_vehicle_brake),
    };
    let way = (f32::from(now.pulls[0]) / 255.0 - BRAKES_FROM) / (1.0 - BRAKES_FROM);
    (road(now) && brake && !now.held_up && now.starting.is_none() && !now.burnout && way > 0.0).then_some(way.min(1.0))
}

/// How dark the colour of the engine speed is because of the brake (0 to 1), `passed` seconds after it was `was`: it follows L2
/// within 0.15 s, and the light returns within 0.8 s.
pub(crate) fn braked(was: f32, to: f32, passed: f32) -> f32 {
    const DOWN: f32 = 0.15;
    const UP: f32 = 0.8;
    if to > was { to.min(was + passed / DOWN) } else { to.max(was - passed / UP) }
}

/// The colour flashes while the ABS works: duration of each bright and each dark phase, and brightness of the bright one
/// (percent), relative to the brightest form of the colour ([`full`]): that of low revs is dimmed already.
pub(crate) const FLASHES: Duration = Duration::from_millis(300);
pub(crate) const FLASHED: u8 = 80;

/// `rgb` as bright as the light bar can show it.
pub(crate) fn full(rgb: [u8; 3]) -> [u8; 3] {
    let most = f32::from(rgb.into_iter().max().unwrap_or(0).max(1));
    rgb.map(|v| (f32::from(v) * 255.0 / most).round() as u8)
}

/// Mixture of `a` and `b`; `share`: that of `b` (0 to 1).
pub(crate) fn mix(a: [f32; 3], b: [f32; 3], share: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * share).round() as u8)
}

/// A colour with this hue (degrees), saturation and brightness (0 to 1). The brightness is the level of the strongest LED, not
/// the perceived one as in [`dim`]: a tenth of it still has 26 levels instead of 3, so that hues 5 degrees apart differ, and
/// can be told from the stored colour later.
pub(crate) fn mixed(hue: f32, saturation: f32, brightness: f32) -> [u8; 3] {
    [5.0, 3.0, 1.0].map(|n| {
        let k = (n + hue / 60.0) % 6.0;
        let less = saturation * k.min(4.0 - k).clamp(0.0, 1.0);
        (255.0 * brightness * (1.0 - less)).round() as u8
    })
}

/// The hue (0 for a grey), the saturation and the brightness of a colour: the reverse of [`mixed`].
pub(crate) fn made_of(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(f32::from);
    let most = r.max(g).max(b);
    let span = most - r.min(g).min(b);
    let sixth = match span {
        0.0 => 0.0,
        _ if most == r => (g - b) / span,
        _ if most == g => 2.0 + (b - r) / span,
        _ => 4.0 + (r - g) / span,
    };
    [(sixth * 60.0).rem_euclid(360.0), span / most.max(1.0), most / 255.0]
}

/// The colour of a screen that looks like the light bar with `rgb`, for the samples in the menu. The levels of the LEDs are
/// proportional to their light, and at the same level the green and the blue one contribute more to a white than the red one:
/// the bar looks white with equal levels ("white", a cold one) as well as with 0.65 of green and 0.33 of blue ("warm white").
/// The white of a screen is taken as the middle of the two, which makes green count 1.2 times and blue 1.5 times as much as
/// red. The strongest channel is at its maximum, as even a faint light does not look like a dark surface; the brightness only
/// makes the sample a little darker.
pub(crate) fn on_screen(rgb: [u8; 3]) -> [u8; 3] {
    let whites = [PALETTE[20], PALETTE[21]].map(|white| white.map(|v| f32::from(v) / f32::from(white[0])));
    let light: [f32; 3] = std::array::from_fn(|i| f32::from(rgb[i]) / (whites[0][i] + whites[1][i]));
    let most = light.into_iter().fold(f32::MIN_POSITIVE, f32::max);
    let level = f32::from(rgb.into_iter().max().unwrap_or(0)) / 255.0;
    light.map(|v| {
        // The transfer curve of sRGB.
        let v = v / most;
        let v = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (255.0 * v * (0.55 + 0.45 * level.sqrt())).round() as u8
    })
}

/// The other mod that controls the light bar, if any: DualSense PS5 (`ps5`: the result of its exported function;
/// versions without that function do not control the light bar) or DualSense+ (`plus`).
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
        // Released slightly: still full until below `LET_GO`.
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Gas)), Some(Pedal::Gas));
        assert_eq!(pedal(&car([0, 220]), Some(Pedal::Brake)), None);
        assert_eq!(pedal(&car([220, 0]), Some(Pedal::Brake)), Some(Pedal::Brake));
        assert_eq!(pedal(&car([0, 216]), Some(Pedal::Gas)), None);
        // L2 as the throttle: reversing.
        let back = Now { titles: [Some(Trigger::Off), None], ..car([240, 0]) };
        assert_eq!(pedal(&back, None), Some(Pedal::Gas));
        // A motorcycle that is pushed back: L2 has no function, R2 is still the throttle.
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
        // Fewer than 3 flashes per second, and no half period below the minimum time.
        for p in [Pedal::Gas, Pedal::Brake, Pedal::Shift] {
            assert!(half(p) >= APART);
        }
        assert!(Duration::from_millis(2 * QUICK) > Duration::from_secs(1) / 3);
        for a in [Alert::Chase, Alert::Search(None), Alert::Search(Some(0))] {
            assert!(a.half().unwrap() >= APART);
        }
        assert!(FLASHES >= APART);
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
        // An electric car has one gear: the colours, and a steady shift light.
        let one = rev(&now, Some(Engine { rpm: 7900.0, redline: 8000.0, idle: 500.0, gear: 1, top: 1, on: true }), 3).unwrap();
        assert!(one.t.unwrap() > 0.9 && one.near.is_none() && one.flat.unwrap() > 0.9, "{one:?}");
        // At a standstill its engine does not turn: only the title's flag shows that it is on.
        let still = |on| Some(Engine { rpm: 0.0, redline: 8000.0, idle: 500.0, gear: 1, top: 1, on });
        assert!(rev(&now, still(true), 3).unwrap().t == Some(0.0));
        assert!(rev(&now, still(false), 3).is_none());
        // A car in its highest gear has several gears: no steady light.
        assert!(rev(&now, e(6800.0, 5), 1).unwrap().flat.is_none());
        let of = |t| tint(t, Look::default().revs);
        assert_eq!((of(0.0), of(0.45), of(0.72), of(0.82), of(0.92), of(1.0)), ([55, 38, 0], [55, 38, 0], PALETTE[2], [255, 35, 0], RED, RED));
        let other = [PALETTE[13], PALETTE[15], PALETTE[20]];
        assert_eq!((tint(0.0, other), tint(0.44, other), tint(0.72, other), tint(1.0, other)), (PALETTE[13], PALETTE[13], PALETTE[15], PALETTE[20]));
        assert_eq!(tint(0.585, other), mix(PALETTE[13].map(f32::from), PALETTE[15].map(f32::from), 0.5));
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
        // The fastest changes of this mod, at the start of a chase: unchanged.
        let chase = run(QUICK, [RED, PALETTE[13]]);
        assert!(chase.len() == 30 && chase.windows(2).all(|w| w[1].0 - w[0].0 == QUICK), "{chase:?}");
        // Faster changes are limited to that rate. A change between red and another colour of the same brightness is a
        // flash too.
        for colours in [[RED, [0; 3]], [PALETTE[20], [0; 3]], [RED, [0, 76, 0]]] {
            let shown = run(40, colours);
            assert!(shown.len() > 25 && shown.windows(7).all(|w| w[6].0 - w[0].0 >= 1000 || w[0].0 == 0), "{shown:?}");
        }
        // Small steps are not a flash, however many there are.
        assert_eq!(run(10, [[100; 3], [110; 3]]).len(), 500);
    }

    /// One light, from the left to the right within a second and a half, and back; nothing in the first second.
    #[test]
    fn a_light_runs_over_the_five_while_the_title_loads() {
        assert_eq!((runner(0), runner(999)), (None, None));
        let lit: Vec<u8> = (0..17).map(|n| runner(1000 + 300 * n).unwrap()).collect();
        assert!(lit.iter().all(|leds| leds & AT_ONCE != 0 && (leds & 0x1F).count_ones() == 1));
        assert_eq!(lit.iter().map(|leds| (leds & 0x1F).trailing_zeros()).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 3, 2, 1, 0, 1, 2, 3, 4, 3, 2, 1, 0]);
        assert!(runner(u64::MAX).is_some());
    }

    /// The colour of a drowned engine: over to that of the water in two seconds, then dark twice, and out for good.
    #[test]
    fn a_drowned_engine_flickers_twice_and_goes_out() {
        let (from, water) = ([200, 90, 0], [20, 60, 240]);
        let at = |ms: u64| drowns(from, water, Duration::from_millis(ms));
        assert_eq!((at(0), at(2000), at(60_000), at(u64::MAX)), (from, [0; 3], [0; 3], [0; 3]));
        assert!((0..1990).step_by(10).all(|ms| at(ms)[0] >= at(ms + 10)[0] && at(ms)[2] <= at(ms + 10)[2]) && at(1999)[2] >= 239);
        // The number of times it goes dark, and for how long it is lit in between.
        let dark: Vec<bool> = (2000..5000).map(|ms| at(ms) == [0; 3]).collect();
        let edges: Vec<usize> = (1..dark.len()).filter(|&i| dark[i] != dark[i - 1]).collect();
        assert_eq!((edges[..3].to_vec(), edges.len()), (vec![180, 500, 680], 4), "{edges:?}");
        assert!((680..1300).all(|ms| at(2000 + ms)[2] >= at(2001 + ms)[2]) && edges[3] < 1400);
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

    /// A quiet heartbeat every two seconds, in the two colours in turn, with the beats of the heart in R2: the light stays
    /// between a third and 60 % of the colours, without a step that the eye could take for a flash.
    #[test]
    fn the_pulse_of_low_health_becomes_dimmer() {
        assert_eq!([0, 3999, 4200].map(calms), [1.0; 3]);
        let all: Vec<f32> = (4000..8000).step_by(50).map(calms).collect();
        assert!(all.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.06) && (all[79] - 0.35).abs() < 1e-4 && (calms(u64::MAX) - 0.35).abs() < 1e-4, "{all:?}");
    }

    #[test]
    fn two_hearts_beat_in_turn() {
        let at = |ms| hearts([[200, 0, 0], [0, 0, 200]], Duration::from_millis(ms));
        let level = |ms| f32::from(at(ms)[0]) / 200.0 + f32::from(at(ms)[2]) / 200.0;
        let near = |a: f32, b: f32| (a - b).abs() < 0.02;
        for beat in 0..4 {
            let (from, of) = (CALM * beat, if beat % 2 == 0 { 0 } else { 2 });
            // In one colour alone until the pause.
            assert!((0..1100).step_by(20).all(|ms| at(from + ms)[2 - of] == 0 && at(from + ms)[of] > 0), "beat {beat}");
            assert!(near(level(from + 200), 0.58) && near(level(from + 480), 0.48) && near(level(from + 1500), RESTS), "beat {beat}");
            // Two beats: between them the light falls a little.
            let least = (200..480).step_by(20).map(|ms| level(from + ms)).fold(1.0, f32::min);
            assert!((0.38..0.43).contains(&least), "{least}");
            assert!([0, 280].iter().all(|ms| crate::hands::beats(from + ms) && !crate::hands::beats(from + ms + 120)));
        }
        assert!((0..8000).step_by(20).all(|ms| (0.31..0.59).contains(&level(ms)) && (level(ms + 20) - level(ms)).abs() < 0.05));
        assert!((0..8000).step_by(20).all(|ms| at(ms).iter().zip(at(ms + 20)).all(|(a, b)| a.abs_diff(b) < 11)));
        // It appears from the colour before it, and disappears into the one after it.
        let look = Look::default();
        let hold = |over, ms| Alert::Hands(over).colour(&look, false, Duration::from_millis(ms), [[0, 0, 200]; 2]);
        assert_eq!((hold(0, 0), hold(10, 5000), hold(0, 5000)), ([0, 0, 200], [0, 0, 200], hearts(look.hearts, Duration::from_millis(5000))));
    }

    /// The flame of a rag keeps at least 70% of its brightness, moves irregularly, without steps and with at most three
    /// reversals per second, and is a deeper orange where it is dimmer.
    #[test]
    fn a_flame_glows_and_dims_a_little() {
        let orange = PALETTE[2];
        let at = |rgb, n, ms| flame(rgb, n, Duration::from_millis(ms));
        let own = FLAME * luminance(orange.map(f32::from));
        for n in [0, 1, 7, 255] {
            let all: Vec<f32> = (0..60_000).step_by(20).map(|ms| luminance(at(orange, n, ms)) / own).collect();
            let (least, most) = all.iter().fold((9.0f32, 0.0f32), |(a, b), x| (a.min(*x), b.max(*x)));
            assert!((0.699..0.73).contains(&least) && (0.98..1.001).contains(&most), "{least} to {most}");
            assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.03));
            let (mut turns, mut up) = (vec![], None);
            for (i, w) in all.windows(2).enumerate().filter(|(_, w)| w[0] != w[1]) {
                let rises = w[1] > w[0];
                if up.replace(rises).is_some_and(|was| was != rises) {
                    turns.push(20 * i);
                }
            }
            assert!(turns.windows(4).all(|t| t[3] - t[0] > 1000) && (110..130).contains(&turns.len()), "{} reversals", turns.len());
            let apart: Vec<usize> = turns.windows(2).map(|t| t[1] - t[0]).collect();
            assert!(apart.iter().any(|ms| *ms < 400) && apart.iter().any(|ms| *ms > 560), "uneven");
            // In what the controller receives: the hue, and no more than three levels at a time.
            let hue = |ms| { let [r, g, b] = at(orange, n, ms); assert_eq!(b, 0.0); g / r };
            assert!((0..60_000).step_by(20).zip(&all).all(|(ms, x)| (hue(ms) - (0.2045 + 0.07 * (x - 0.7) / 0.3)).abs() < 0.002));
            assert!((0..60_000).step_by(20).all(|ms| at(orange, n, ms).iter().zip(at(orange, n, ms + 20)).all(|(a, b)| (a.round() - b.round()).abs() <= 3.0)));
            // It moves visibly within the first second, for which a bottle often burns in the hand.
            let first = &all[10..60];
            assert!(first.iter().fold(0.0, |t: f32, x| t.max(*x)) - first.iter().fold(9.0, |t: f32, x| t.min(*x)) > 0.07);
        }
        assert_ne!(at(orange, 1, 2000), at(orange, 2, 2000), "each flame moves differently");
        // White remains white, and black black.
        assert!([PALETTE[20], [0; 3]].iter().all(|&rgb| (0..5000).step_by(20).all(|ms| { let [r, g, b] = at(rgb, 1, ms); (r - g).abs() < 0.001 && r == b })));
        // It appears within 0.3 s, and fades into the colour that follows.
        let look = Look::default();
        let shown = |over, ms| Alert::Flame(3, over).colour(&look, false, Duration::from_millis(ms), [[0, 0, 200]; 2]);
        let whole = |ms| at(orange, 3, ms).map(|v| v.round() as u8);
        assert_eq!((shown(0, 0), shown(10, 5000), shown(0, 300), shown(0, 5000)), ([0, 0, 200], [0, 0, 200], whole(300), whole(5000)));
        let red: Vec<u8> = (0..=300).step_by(20).map(|ms| shown(0, ms)[0]).collect();
        assert!(red.is_sorted() && shown(0, 150)[2] == 100 && shown(5, 5000)[2] == 100, "{red:?}");
    }

    #[test]
    fn four_pairs_of_heartbeats_each_fainter_and_slower() {
        let at = |ms| heartbeat([200, 0, 0], Duration::from_millis(ms))[0];
        // Each rise from dark: its time and its brightness.
        let beats: Vec<_> = (0..20_000).step_by(20).filter(|&ms| at(ms) > 0 && (ms == 0 || at(ms - 20) == 0)).map(|ms| (ms, at(ms))).collect();
        assert_eq!(beats, [(0, 200), (320, 150), (1200, 124), (1600, 93), (2720, 72), (3200, 54), (4520, 36), (5080, 27)]);
        assert_eq!((at(280), at(700), at(5400), at(100_000)), (0, 0, 0, 0));
        // Over before the title goes on, which takes 7.5 s.
        assert!(LAST_BEATS.windows(2).all(|w| w[1].0 - w[0].0 > w[0].1 + 280 && w[1].1 > w[0].1 && w[1].2 < w[0].2) && LAST_BEATS[3].0 + LAST_BEATS[3].1 < 6000);
    }

    #[test]
    fn a_lightning_goes_dark_then_what_was_there_comes_back() {
        let at = |strong, ms| fade([200, 200, 200], [240, 0, 0], strong, Duration::from_millis(ms));
        assert_eq!((at(true, 0), at(false, 0)), ([200; 3], [100; 3]));
        let all: Vec<_> = (0..9).map(|i| at(true, i * 60)).collect();
        assert!(all.windows(2).all(|w| w[1][0] < w[0][0]) && all[8] == [0; 3], "{all:?}");
        assert_eq!([540, 600, 719, 720, 5000].map(|ms| at(true, ms)), [[60, 0, 0], [120, 0, 0], [180, 0, 0], [240, 0, 0], [240, 0, 0]]);
        // Never a mixture of the two colours.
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
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, None, 0)), [0b10000, 0b11000, 0b11100, 0b11110, 31, 31], "from the right");
        assert_eq!([1, 2, 3, 4, 5, 6].map(|n| at(n, None, 500)), [0b10000, 0b11000, 0b11100, 0b11110, 31, 0b11011]);
        assert_eq!((at(3, Some(false), 600), at(3, Some(true), 0), at(6, Some(true), 1300), at(6, Some(false), 500)), (0b11100, 0, 0, 31));
    }

    #[test]
    fn the_fuel_goes_out_from_right_to_left() {
        let lights = |share, fills, ms| Fuel { share, fills }.lights(Duration::from_millis(ms));
        assert_eq!([1000, 801, 800, 600, 400, 200, 100].map(|share| lights(share, false, 500) & 0x1F), [0b11111, 0b11111, 0b01111, 0b00111, 0b00011, 0b00001, 0b00001]);
        // Under a tenth the leftmost one is dark for every other second, but not while the fuel flows.
        assert_eq!([0, 999, 1000, 1999, 2000].map(|ms| lights(99, false, ms) & 0x1F), [1, 1, 0, 0, 1]);
        assert_eq!((lights(50, true, 1500) & 0x1F, lights(0, false, 0) & 0x1F, lights(0, true, 0) & 0x1F), (1, 1, 0));
        assert!(lights(500, false, 0) & AT_ONCE != 0);
    }

    #[test]
    fn the_gauges_run_once_through_their_range() {
        assert_eq!([0, 300, 600, 900, 1199, 1200].map(|ms| swept(ms).map(|t| (t * 100.0).round())), [Some(0.0), Some(50.0), Some(100.0), Some(50.0), Some(0.0), None]);
        // All lights at once; as the revs fall, one after the other goes out, at even intervals.
        assert_eq!([0, 600, 700, 800, 900, 1000, 1100, 1199].map(|ms| drops(ms, 2)), [5, 5, 5, 4, 4, 3, 3, 3]);
        assert_eq!([601, 720, 721, 1199].map(|ms| drops(ms, 0)), [5, 4, 4, 1]);
        assert_eq!((drops(1200, 2), drops(5000, 0), drops(900, 5)), (2, 0, 5));
    }

    #[test]
    fn the_search_is_slower_and_darker_towards_the_edge() {
        assert_eq!([None, Some(0), Some(50), Some(100), Some(180)].map(|apart| Hunt::half(apart).as_millis()), [1200, 1200, 1800, 2400, 2400]);
        assert_eq!([None, Some(0), Some(50), Some(100), Some(180)].map(|apart| Hunt::bright(apart, Some(20))), [100, 80, 50, 20, 20]);
        assert_eq!((Hunt::bright(Some(50), None), Hunt::bright(Some(100), Some(0))), (100, 0), "off, and dark at the edge");
        // A new distance applies from the next half period on.
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut hunt = Hunt::new(Some(0), t0);
        let mut turns = Vec::new();
        for ms in 0..8000 {
            let next = hunt.at(at(ms), Some(if ms < 500 { 0 } else { 100 }));
            if next != hunt {
                turns.push((ms, next.second, next.apart));
            }
            hunt = next;
        }
        assert_eq!(turns, [(1200, true, Some(100)), (3600, false, Some(100)), (6000, true, Some(100))]);
    }

    /// A change of the profile is neither short nor at full brightness, and rises and falls without a step.
    #[test]
    fn a_change_of_the_profile_rises_and_falls_without_a_step() {
        let (look, before, under) = (Look::default(), [90, 0, 0], [10, 20, 30]);
        for flash in [Flash::ProfileDown, Flash::ProfileUp] {
            let lasts = flash.pace(false).lasts();
            let at = |ms: u64| Alert::Flash(1, flash, false).colour(&look, false, Duration::from_millis(ms), [before, under]);
            let whole = dim(look.flash[flash as usize], DEED);
            assert_eq!((at(0), at(lasts)), (before, under));
            assert!((1400..=1600).contains(&lasts) && (240..=840).step_by(20).all(|ms| at(ms) == whole) && Turns::light(whole)[0] < 0.7, "{whole:?} {:?}", Turns::light(whole));
            assert!((0..lasts).step_by(20).all(|ms| (0..3).all(|i| at(ms)[i].abs_diff(at(ms + 20)[i]) <= 60)));
            assert!(flashes(lasts + 500, before, |ms| if ms < lasts { at(ms) } else { under }) <= 4);
        }
    }

    /// When the two drift apart, the colour comes at once and goes out slowly, without a step, until the bar is dark; then the colour
    /// from before returns. Down a whole level: three times, each dimmer.
    #[test]
    fn a_decrease_of_the_relationship_fades_until_dark() {
        let (before, under) = ([90, 0, 0], [10, 20, 30]);
        let look = Look { flash: [PALETTE[24]; 11], ..Look::default() };
        let light = |rgb: [u8; 3]| Turns::light(rgb)[0];
        for (long, peaks) in [(false, 1), (true, 3)] {
            let lasts = Flash::LoveDown.pace(long).lasts();
            let at = |ms: u64| Alert::Flash(1, Flash::LoveDown, long).colour(&look, false, Duration::from_millis(ms), [before, under]);
            assert_eq!((at(0), at(200), at(lasts)), (before, PALETTE[24], under));
            let all: Vec<f32> = (0..lasts).step_by(40).map(|ms| light(at(ms))).collect();
            let each = all.len() / peaks;
            let tops: Vec<f32> = all.chunks(each).take(peaks).map(|part| part.iter().copied().fold(0.0, f32::max)).collect();
            assert!(tops.windows(2).all(|w| w[1] < 0.8 * w[0] && w[1] > 0.3 * w[0]), "{tops:?}");
            // From the peak on it only becomes dimmer until it is dark, by a small step at a time.
            let dark = all.iter().position(|v| *v == 0.0).unwrap();
            assert!(all[5..=dark].windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < if long { 0.12 } else { 0.05 }), "{all:?}");
            assert!((if long { 900..1100 } else { 1900..2250 }).contains(&(40 * dark)), "{dark}");
            assert!(flashes(lasts + 500, before, |ms| if ms < lasts { at(ms) } else { under }) <= 4 * peaks);
        }
    }

    /// Irredeemable differs from the other profiles: its colour comes once and goes out slowly, for longer as the profile becomes this one.
    #[test]
    fn irredeemable_appears_once_and_fades_slowly() {
        let (before, under) = ([0, 0, 90], [10, 20, 30]);
        let look = Look::default();
        let rgb = look.flash[Flash::Irredeemable as usize];
        assert_eq!(rgb, mixed(210.0, 0.40, 0.15));
        for (long, meant) in [(false, 2600), (true, 5400)] {
            let lasts = Flash::Irredeemable.pace(long).lasts();
            let at = |ms: u64| Alert::Flash(1, Flash::Irredeemable, long).colour(&look, false, Duration::from_millis(ms), [before, under]);
            assert_eq!((lasts, at(0), at(200), at(lasts)), (meant, before, rgb, under));
            let all: Vec<f32> = (200..lasts - 440).step_by(40).map(|ms| Turns::light(at(ms))[0]).collect();
            assert!(all.windows(2).all(|w| w[1] <= w[0]) && *all.last().unwrap() < 0.05 * all[0], "{all:?}");
            assert!(at(lasts / 2) != rgb && at(lasts / 2) != [0; 3]);
        }
        assert!([Flash::Psycho, Flash::Violent].iter().all(|other| other.pace(true) != Flash::Irredeemable.pace(true)));
    }

    /// When the two grow closer, the bar goes dark and lights up slowly, without a step, to the full colour; then the colour from
    /// before returns. Up a whole level: three times, each brighter.
    #[test]
    fn an_increase_of_the_relationship_brightens_from_dark() {
        let (before, under) = ([90, 0, 0], [10, 20, 30]);
        let look = Look { flash: [PALETTE[17]; 11], ..Look::default() };
        let light = |rgb: [u8; 3]| Turns::light(rgb)[0];
        for (long, peaks) in [(false, 1), (true, 3)] {
            let lasts = Flash::LoveUp.pace(long).lasts();
            let at = |ms: u64| Alert::Flash(1, Flash::LoveUp, long).colour(&look, false, Duration::from_millis(ms), [before, under]);
            assert_eq!((at(0), at(160), at(lasts - 440), at(lasts)), (before, [0; 3], PALETTE[17], under));
            let all: Vec<f32> = (0..lasts).step_by(40).map(|ms| light(at(ms))).collect();
            let each = all.len() / peaks;
            let tops: Vec<f32> = all.chunks(each).take(peaks).map(|part| part[4..].iter().copied().fold(0.0, f32::max)).collect();
            assert!(tops.windows(2).all(|w| w[0] < 0.8 * w[1] && w[0] > 0.3 * w[1]), "{tops:?}");
            // From the dark on it only becomes brighter, by a small step at a time.
            let full = all[..each].iter().position(|v| *v == tops[0]).unwrap();
            assert!(all[4..=full].windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < if long { 0.12 } else { 0.05 }), "{all:?}");
            assert!((if long { 700..800 } else { 2100..2200 }).contains(&(40 * full)), "{full}");
            assert!(flashes(lasts + 500, before, |ms| if ms < lasts { at(ms) } else { under }) <= 4 * peaks + 2);
        }
    }

    #[test]
    fn adrenaline_pulses_once() {
        let at = |ms: u64| adrenaline_pulse([200, 100, 0], Duration::from_millis(ms))[0];
        assert!(at(0) == 200 && at(119) == 200 && at(360) == 70 && at(ADRENALINE_END) == 200 && at(60_000) == 200);
        // Its brightness and its red component turn three times each, some of them together.
        assert!(flashes(3000, [0; 3], |ms| adrenaline_pulse(PALETTE[4], Duration::from_millis(ms))) <= 5);
    }

    #[test]
    fn the_light_beats_like_a_heart() {
        let at = |ms, every| throb([200, 100, 0], Duration::from_millis(ms), every);
        for every in [700, 1200] {
            let level: Vec<u8> = (0..every).step_by(40).map(|ms| at(ms, every)[0]).collect();
            let top = level.iter().position(|&v| v == 200).unwrap();
            assert!(top == 2 && level[..2].is_sorted() && level[2..].is_sorted_by(|a, b| a >= b), "{every}: {level:?}");
            assert!(level[0] == 24 && *level.last().unwrap() == 24, "{every}: {level:?}");
        }
        assert_eq!(at(9000, 700), [24, 12, 0], "a late beat");
        // Even the fastest heart stays within the limit of flashes: at most three reversals per beat.
        assert!(flashes(7000, [31, 0, 0], |ms| throb(RED, Duration::from_millis(ms % 700), 700)) <= 30);
    }

    /// Number of reversals of the brightness or of the red component within `ms`, beginning with the colour `from`. None of them is
    /// held back by the limit.
    fn flashes(ms: u64, from: [u8; 3], colour: impl Fn(u64) -> [u8; 3]) -> usize {
        let t0 = Instant::now();
        let (mut turns, mut last, mut all) = (Turns::none(Some(from)), [None; 6], 0);
        for ms in (0..ms).step_by(5) {
            turns = turns.then(colour(ms), t0 + Duration::from_millis(ms)).unwrap_or_else(|| panic!("held back at {ms} ms"));
            all += usize::from(turns.at != last);
            last = turns.at;
        }
        all
    }

    #[test]
    fn a_shock_crackles_within_the_limit_of_flashes() {
        let rgb = PALETTE[22];
        for n in 0..=255 {
            let at = |ms: u64| crackle(rgb, n, Duration::from_millis(ms)).map(|v| v.round() as u8);
            let light = |ms: u64| Turns::light(at(ms))[0];
            assert!(light(0) > 0.8 && light(300) < 0.25, "{n}: at its brightest at once, then a glow");
            // At most three flashes in any second; at least four arcs within two seconds.
            assert!((8..=14).contains(&flashes(2000, [0; 3], at)), "{n}: {}", flashes(2000, [0; 3], at));
            assert!((0..2000).all(|ms| at(ms)[2] > 20), "{n}: never dark");
        }
        assert_ne!(crackle(rgb, 1, Duration::from_millis(600)), crackle(rgb, 2, Duration::from_millis(600)));
        // It fades out to what was there before.
        let shown = |over| Alert::Shock(0, over).colour(&Look { stun: rgb, ..Look::default() }, false, Duration::from_millis(300), [[10, 20, 30]; 2]);
        assert_eq!(shown(10), [10, 20, 30]);
    }

    #[test]
    fn the_water_is_darker_the_deeper_it_is() {
        let cyan = PALETTE[10];
        let at = |m| deep(cyan, m, 40.0);
        assert_eq!((at(0.0), at(15.0), at(7.5)), (cyan, [0, 0, 255], [0, 100, 228]));
        assert_eq!((at(40.0), at(90.0)), (dim([0, 0, 255], 15), dim([0, 0, 255], 15)));
        let light: Vec<u8> = (15..=40).map(|m| at(m as f32)[2]).collect();
        assert!(light.is_sorted_by(|a, b| a > b), "{light:?}");
        assert!(deep(cyan, 20.0, 20.0) == dim([0, 0, 255], 15) && deep(cyan, 20.0, 60.0)[2] > at(20.0)[2]);
    }

    #[test]
    fn the_brake_is_found_from_half_of_its_travel_on() {
        let of = |now: Now| brakes(&now).map(|way| (100.0 * way).round());
        assert_eq!([0, 127, 128, 191, 255].map(|l2| of(car([l2, 0]))), [None, None, Some(0.0), Some(50.0), Some(100.0)]);
        // The throttle in reverse, a burnout, a motorcycle that is pushed back, and where nothing is driven.
        let full = car([255, 0]);
        for now in [
            Now { titles: [Some(Trigger::Off), None], ..full }, Now { burnout: true, ..full }, Now { kind: Kind::Motorcycle, rolls: Rolls::Back, ..full }, Now { in_vehicle: false, ..full },
            Now { kind: Kind::Boat, ..full }, Now { kind: Kind::Bicycle, ..full }, Now { paused: true, ..full }, Now { jetski: true, kind: Kind::Motorcycle, ..full },
        ] {
            assert_eq!(of(now), None, "{now:?}");
        }
        assert_eq!(of(Now { kind: Kind::Motorcycle, titles: [None; 2], ..full }), Some(100.0));
        // Down within 0.15 s, back within 0.8 s.
        assert!((braked(0.0, 1.0, 0.075) - 0.5).abs() < 0.001 && braked(0.0, 0.6, 1.0) == 0.6 && (braked(1.0, 0.0, 0.4) - 0.5).abs() < 0.001 && braked(1.0, 0.7, 5.0) == 0.7);
    }

    #[test]
    fn focus_is_as_bright_as_there_is_of_it_left() {
        let look = Look::default();
        let of = |left| Alert::Focus(left).colour(&look, false, Duration::ZERO, [[0; 3]; 2]);
        assert_eq!((of(Some(100)), of(None), of(Some(0)), of(Some(50))), (look.focus, look.focus, dim(look.focus, 15), dim(look.focus, 57)));
        // Its level changes all the time without holding back other effects.
        assert!(!Alert::Focus(Some(50)).steps(Alert::Focus(Some(51))) && Alert::Focus(None).steps(Alert::Weak) && Alert::Who(true, 1).steps(Alert::Who(true, 0)));
    }

    /// Hue, saturation and brightness as levels of the LEDs and back: hues 5 degrees apart are told from each other at every
    /// brightness that the menu has.
    #[test]
    fn a_colour_is_converted_to_its_components_and_back() {
        for ((hue, saturation, brightness), rgb) in
            [((0.0, 1.0, 1.0), RED), ((60.0, 1.0, 1.0), [255, 255, 0]), ((240.0, 0.5, 1.0), [128, 128, 255]), ((300.0, 1.0, 0.2), [51, 0, 51]), ((200.0, 0.0, 0.4), [102; 3])]
        {
            assert_eq!(mixed(hue, saturation, brightness), rgb);
        }
        for (hue, twentieths) in (0..360).step_by(5).flat_map(|hue| (2..=20).map(move |v| (hue as f32, v as f32))) {
            let [is, saturation, brightness] = made_of(mixed(hue, 1.0, twentieths / 20.0));
            let apart = (is - hue + 180.0).rem_euclid(360.0) - 180.0;
            assert!(apart.abs() < 2.5 && saturation == 1.0 && (brightness * 20.0 - twentieths).abs() < 0.05, "{hue} {twentieths}: {is} {brightness}");
        }
        assert_eq!((made_of([0; 3]), made_of([51; 3])), ([0.0; 3], [0.0, 0.0, 0.2]));
    }

    /// The samples in the menu: both whites of the palette are nearly white on a screen, a cold one and a warm one; orange is
    /// orange, although its green has only a quarter of the level of the red; and a dark colour is a little darker, never black.
    #[test]
    fn a_sample_looks_like_the_bar() {
        let [white, warm, orange] = [PALETTE[20], PALETTE[21], PALETTE[2]].map(on_screen);
        assert!(white.is_sorted() && white[0] > 200 && white[0] < white[2] && warm.iter().rev().is_sorted() && warm[2] > 180 && warm[2] < warm[0], "{white:?} {warm:?}");
        assert!(orange[0] == 255 && (140..=170).contains(&orange[1]) && orange[2] == 0, "{orange:?}");
        assert_eq!([RED, PALETTE[7], PALETTE[13], [0; 3]].map(on_screen), [RED, [0, 255, 0], [0, 0, 255], [0; 3]]);
        // A violet: the blue is the strongest, and the red has more than its level.
        let own = [1.0, 0.4, 0.1].map(|brightness| on_screen(mixed(280.0, 1.0, brightness)));
        assert_eq!(own, [[178, 0, 255], [148, 0, 213], [122, 0, 177]]);
        assert!(on_screen([1, 0, 0])[0] > 140);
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
