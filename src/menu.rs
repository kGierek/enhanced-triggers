//! The menu: drawn on ViceHook's overlay, worked with the keyboard or a pad.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow, GetWindowThreadProcessId};

use crate::berserk::{self, Line};
use crate::lang::{self, tr};
use crate::settings::{self, CHOICES, Mark};
use crate::swipe::Act;
use crate::vh::Api;
use crate::Problem;
use crate::{inputs, pad, settings as s};

/// Said when a choice turned on turned off what does not go with it, and when it gave that
/// back; with their names.
const NOT_TOGETHER: &str = "These do not work together. Off now: {}";
const ON_AGAIN: &str = "On again: {}";
/// Of a choice that does nothing without another one: under its help, and when it is pressed.
const NEEDS: &str = "Does nothing until this is on: {}";
/// The same where one has to be set to something, by what that is.
const NEEDS_AS: &str = "Does nothing until a row above is set to: {}";
/// Of an order, as it is to be saved: the places that have the same.
const TWICE: &str = "Not saved, the same effect: {}. Missing: {}. Enter or X again: put in what is missing.";
const PUT_IN: &str = "Saved. What was missing is in: {}";
const SAVED: &str = "Saved.";
/// Under the help there, while the order shown is not the one in use.
const NOT_YET: &str = "Not saved yet.";
const MISSING: &str = "Not saved yet. Missing: {}";
/// Under the help of a choice marked as changed, while it is looked at.
const NEW_DEFAULT: &str = "New default: {}";
/// While a swipe waits for what it is to press.
const PRESS_IT: &str = "Now press a button, several together, or a key. In {} s it stays as it was.";
/// Under the help of a swipe whose buttons cannot be pressed with this launcher.
const NOT_PRESSED: &str = "Your launcher reads the controller where this mod cannot press buttons.";

const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_DELETE: u32 = 0x2E;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Main,
    /// One of [`PARTS`].
    Part(usize),
    Menu,
    /// The options of the mod Berserk, as it lists them; there while it does.
    Berserk,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Choice(usize),
    Key,
    Pad,
    Open(Page),
    Reset,
    /// A line of Berserk's list.
    Its(usize),
}

impl Page {
    /// The page it is opened from.
    fn up(self) -> Page {
        match self {
            Page::Part(8..=16) => Page::Part(7),
            Page::Part(17..=19) => Page::Part(1),
            Page::Part(23 | 24) => Page::Part(7),
            Page::Part(25) => Page::Part(24),
            Page::Part(26..=28) => Page::Main,
            Page::Part(29) => Page::Part(28),
            Page::Part(20..) => Page::Part(2),
            _ => Page::Main,
        }
    }
}

/// The main page: one choice that applies to everything, then the other pages. The light bar page comes
/// directly after the weapons page, where it is visible without scrolling.
const MAIN_ROWS: [Row; 13] =
    [Row::Choice(s::STYLE), Row::Open(Page::Part(0)), Row::Open(Page::Part(7)), Row::Open(Page::Part(1)), Row::Open(Page::Part(2)), Row::Open(Page::Part(3)), Row::Open(Page::Part(4)), Row::Open(Page::Part(5)), Row::Open(Page::Part(6)), Row::Open(Page::Part(26)), Row::Open(Page::Part(27)), Row::Open(Page::Part(28)), Row::Open(Page::Menu)];
/// A page each, by its name.
const PARTS: [(&str, &[Row]); 30] = [
    ("Weapons", &[
        Row::Choice(s::GUNS),
        Row::Choice(s::WEAPON_STRENGTH),
        Row::Choice(s::PULL),
        Row::Choice(s::FIRE),
        Row::Choice(s::EMPTY),
        Row::Choice(s::AIM),
        Row::Choice(s::GRENADE),
        Row::Choice(s::STICKY),
        Row::Choice(s::WHEEL),
    ]),
    // Three separate pages each: the gas, the brake, and the remaining options.
    ("Cars", &[Row::Choice(s::CARS), Row::Choice(s::CAR_STRENGTH), Row::Open(Page::Part(17)), Row::Open(Page::Part(18)), Row::Open(Page::Part(19))]),
    ("Motorcycles and bicycles", &[
        Row::Choice(s::BIKES),
        Row::Choice(s::BIKE_STRENGTH),
        Row::Open(Page::Part(20)),
        Row::Open(Page::Part(21)),
        Row::Open(Page::Part(22)),
        Row::Choice(s::PEDALS),
    ]),
    ("Boats", &[Row::Choice(s::BOATS), Row::Choice(s::BOAT_GAS), Row::Choice(s::BOAT_ENGINE), Row::Choice(s::KAYAK), Row::Choice(s::INFLATABLE)]),
    ("Planes, helicopters, parachute", &[Row::Choice(s::AIRCRAFT), Row::Choice(s::AIR_START), Row::Choice(s::LEVERS), Row::Choice(s::PLANE_ENGINE), Row::Choice(s::HELI_UP), Row::Choice(s::HELI_DOWN), Row::Choice(s::CHUTE), Row::Choice(s::CHUTE_JOLT)]),
    ("Gym", &[Row::Choice(s::GYM_STRENGTH), Row::Choice(s::GYM), Row::Choice(s::GYM_BUZZ), Row::Choice(s::GYM_HIT), Row::Choice(s::GYM_LEGS), Row::Choice(s::KETTLEBELL)]),
    ("Fishing", &[Row::Choice(s::ROD), Row::Choice(s::BITE), Row::Choice(s::LINE_CUT)]),
    ("Light bar", &[
        Row::Choice(s::LIGHT_BAR),
        Row::Open(Page::Part(13)),
        Row::Choice(s::LIGHT_BASE),
        Row::Choice(s::LIGHT_LEVEL),
        Row::Open(Page::Part(8)),
        Row::Open(Page::Part(9)),
        Row::Open(Page::Part(15)),
        Row::Open(Page::Part(10)),
        Row::Open(Page::Part(11)),
        Row::Open(Page::Part(24)),
        Row::Open(Page::Part(12)),
        Row::Open(Page::Part(16)),
        Row::Open(Page::Part(14)),
        Row::Open(Page::Part(23)),
    ]),
    // The light bar's pages (see [`Page::up`]).
    ("Full gas or brake", &[Row::Choice(s::PEDAL_LIGHT), Row::Choice(s::LIGHT_GAS), Row::Choice(s::LIGHT_BRAKE)]),
    ("Engine speed", &[Row::Choice(s::RPM_LIGHT), Row::Choice(s::RPM_LEVEL), Row::Choice(s::SHIFT_BLINK), Row::Choice(s::LIGHT_SHIFT), Row::Choice(s::LIGHT_LOW), Row::Choice(s::LOW_LEVEL), Row::Choice(s::LIGHT_MIDDLE), Row::Choice(s::LIGHT_HIGH)]),
    ("Police chase", &[Row::Choice(s::POLICE_LIGHT), Row::Choice(s::SIREN), Row::Choice(s::POLICE_FIRST), Row::Choice(s::POLICE_SECOND), Row::Choice(s::POLICE_LEVEL), Row::Choice(s::STARS)]),
    ("Health", &[Row::Choice(s::WEAK_LIGHT), Row::Choice(s::WEAK_COLOUR), Row::Choice(s::HEALED), Row::Choice(s::ADRENALINE), Row::Choice(s::JOINT), Row::Choice(s::COCAINE), Row::Choice(s::DEATH)]),
    ("Flashlight", &[Row::Choice(s::TORCH_LIGHT), Row::Choice(s::TORCH_COLOUR)]),
    ("Priority", &[Row::Choice(s::PLACE_1), Row::Choice(s::PLACE_2), Row::Choice(s::PLACE_3), Row::Choice(s::PLACE_4), Row::Choice(s::PLACE_5), Row::Choice(s::PLACE_6), Row::Choice(s::PLACE_7), Row::Choice(s::PLACE_8), Row::Choice(s::PLACE_9), Row::Choice(s::PLACE_10), Row::Choice(s::PLACE_11), Row::Choice(s::PLACE_12), Row::Choice(s::PLACE_13)]),
    ("Weather", &[Row::Choice(s::BOLT), Row::Choice(s::STORM_DARK)]),
    ("Boats, planes, helicopters", &[Row::Choice(s::BOAT_LIGHT), Row::Choice(s::PLANE_LIGHT), Row::Choice(s::HELI_LIGHT), Row::Choice(s::THROTTLE_R2), Row::Choice(s::THROTTLE_L2), Row::Choice(s::BEACON)]),
    ("Underwater", &[Row::Choice(s::WATER_LIGHT), Row::Choice(s::WATER_COLOUR), Row::Choice(s::WATER_SWIM), Row::Choice(s::WATER_BOAT)]),
    // The cars' pages. L2 is the gas backwards.
    ("Gas", &[
        Row::Choice(s::GAS),
        Row::Choice(s::LIMITER),
        Row::Choice(s::LIMITER_AT),
        Row::Choice(s::KICKDOWN),
        Row::Choice(s::REVERSE),
        Row::Choice(s::REVERSE_NOTCH),
        Row::Choice(s::REVERSE_NOTCH_AT),
    ]),
    ("Brake", &[Row::Choice(s::BRAKE), Row::Choice(s::BRAKE_FROM), Row::Choice(s::ABS), Row::Choice(s::HEAVY_BRAKE)]),
    // The fuel pump options are listed first.
    ("Engine, gears and more", &[
        Row::Choice(s::REFUEL),
        Row::Choice(s::REFUEL_LEVER),
        Row::Choice(s::START_CAR),
        Row::Choice(s::GEAR_SHIFT),
        Row::Choice(s::GEAR_BRAKE),
        Row::Choice(s::REV_LIMIT),
        Row::Choice(s::LIMIT),
        Row::Choice(s::COUGH),
        Row::Choice(s::BURNOUT),
        Row::Choice(s::AIR_FREE),
        Row::Choice(s::LANDING),
    ]),
    // The motorcycles'.
    ("Gas", &[Row::Choice(s::GRIP), Row::Choice(s::BIKE_LIMITER), Row::Choice(s::BIKE_LIMITER_AT), Row::Choice(s::BIKE_KICKDOWN)]),
    ("Brake", &[Row::Choice(s::BIKE_BRAKE), Row::Choice(s::BIKE_BRAKE_FROM), Row::Choice(s::BIKE_ABS)]),
    ("Engine and gears", &[Row::Choice(s::START_BIKE), Row::Choice(s::BIKE_GEAR_SHIFT), Row::Choice(s::BIKE_GEAR_BRAKE), Row::Choice(s::BIKE_REV_LIMIT)]),
    ("Character switch", &[Row::Choice(s::JASON), Row::Choice(s::LUCIA), Row::Choice(s::STAYS)]),
    ("Flashes", &[Row::Choice(s::DOWNED), Row::Choice(s::KILLED), Row::Choice(s::LOVE_DOWN), Row::Choice(s::LOVE_UP), Row::Choice(s::LOVE_LEVEL), Row::Open(Page::Part(25)), Row::Choice(s::FLASH_LEVEL)]),
    ("Criminal profile", &[
        Row::Choice(s::UP_DOWN),
        Row::Choice(s::EACH_PROFILE),
        Row::Choice(s::PROFILE_UP),
        Row::Choice(s::PROFILE_DOWN),
        Row::Choice(s::PROFESSIONAL),
        Row::Choice(s::HARDENED),
        Row::Choice(s::VIOLENT),
        Row::Choice(s::PSYCHO),
        Row::Choice(s::IRREDEEMABLE),
    ]),
    ("Hold hands", &[Row::Choice(s::HANDS), Row::Choice(s::HANDS_BEAT), Row::Choice(s::HANDS_LIGHT), Row::Choice(s::HANDS_LEVEL)]),
    ("Touchpad", &[Row::Choice(s::SWIPE_UP), Row::Choice(s::SWIPE_DOWN), Row::Choice(s::SWIPE_LEFT), Row::Choice(s::SWIPE_RIGHT), Row::Choice(s::SWIPE_FAR)]),
    ("Haptic feedback", &[
        Row::Choice(s::HAPTICS),
        Row::Choice(s::HAPTICS_STRENGTH),
        Row::Choice(s::HAPTICS_FEEL),
        Row::Choice(s::HAPTICS_PRIORITY),
        Row::Open(Page::Part(29)),
        Row::Choice(s::HAPTICS_FOOTSTEPS),
        Row::Choice(s::HAPTICS_JOG),
        Row::Choice(s::HAPTICS_SPRINT),
        Row::Choice(s::HAPTICS_CRUNCH),
        Row::Choice(s::HAPTICS_JUMPS),
        Row::Choice(s::HAPTICS_STEPS),
        Row::Choice(s::HAPTICS_FALLS),
        Row::Choice(s::HAPTICS_FIGHTS),
        Row::Choice(s::HAPTICS_SHOTS),
        Row::Choice(s::HAPTICS_HANDLING),
        Row::Choice(s::HAPTICS_EXPLOSIONS),
        Row::Choice(s::HAPTICS_ENGINES),
        Row::Choice(s::HAPTICS_ROAD),
        Row::Choice(s::HAPTICS_CRASHES),
        Row::Choice(s::HAPTICS_DOORS),
        Row::Choice(s::HAPTICS_WATER),
        Row::Choice(s::HAPTICS_RAIN),
        Row::Choice(s::HAPTICS_CLOSED),
        Row::Choice(s::HAPTICS_OPEN),
        Row::Choice(s::HAPTICS_SNOW),
        Row::Choice(s::HAPTICS_WEATHER),
        Row::Choice(s::HAPTICS_PARACHUTE),
        Row::Choice(s::HAPTICS_HANDS),
        Row::Choice(s::HAPTICS_PHONE),
        Row::Choice(s::HAPTICS_MENUS),
        Row::Choice(s::HAPTICS_OTHER),
        Row::Choice(s::HAPTICS_RUMBLE),
    ]),
    ("Haptic priority", &[Row::Choice(s::FELT_1), Row::Choice(s::FELT_2), Row::Choice(s::FELT_3), Row::Choice(s::FELT_4), Row::Choice(s::FELT_5), Row::Choice(s::FELT_6), Row::Choice(s::FELT_7), Row::Choice(s::FELT_8), Row::Choice(s::FELT_9)]),
];
const MENU_ROWS: [Row; 9] = [
    Row::Choice(s::LANGUAGE),
    Row::Choice(s::COLOURS),
    Row::Choice(s::SIZE),
    Row::Choice(s::PLACE),
    Row::Choice(s::OPACITY),
    Row::Key,
    Row::Pad,
    Row::Choice(s::CHECK_UPDATES),
    Row::Reset,
];

/// The last one of the main page, while that mod is there.
const ITS_ROW: Row = Row::Open(Page::Berserk);
/// Its list is asked for again so often while it is looked at: its keys and its ini change it too.
const AGAIN: Duration = Duration::from_millis(500);

const ROW: f32 = 0.030;
/// A row's mark (new, changed): its size beside the row's, and the room before it,
/// in the row's text size.
const MARK: f32 = 0.7;
const MARK_GAP: f32 = 0.45;
/// The smallest a mark is written, in the menu's units.
const MARK_LEAST: f32 = 0.0115;
/// A marked choice selected this long was looked at; less is only passed by.
const READ: Duration = Duration::from_millis(1000);
/// Delay between a change and saving it, since the menu may stay open while the player is driving.
const KEPT: Duration = Duration::from_millis(2000);
/// So long without a press, and a swipe stays as it was.
const WAITS: Duration = Duration::from_millis(5000);
/// Rows on screen at once; a longer list scrolls.
const VISIBLE: usize = 8;
/// Under the rows: a line that says there are more of them.
const MORE: f32 = 0.022;
/// The list's height on every page, so nothing jumps: the longest page's.
const BODY: f32 = ROW * VISIBLE as f32 + 0.004 + MORE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Do {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    Default,
    Toggle,
}

/// A swipe waiting for the input to assign: one or several pad buttons pressed together, or a key.
#[derive(Clone, Copy)]
struct Listen {
    /// The choice it is for.
    i: usize,
    since: Instant,
    /// The press that began it is over.
    ready: bool,
    /// The buttons that were down together, and those that came last.
    held: u32,
    last: u32,
}

struct Menu {
    open: bool,
    page: Page,
    sel: usize,
    /// Where the main page was left.
    main_sel: usize,
    top: usize,
    dirty: bool,
    /// Since when, while the menu is open.
    dirty_at: Option<Instant>,
    problem: Option<Problem>,
    /// Said under the list until the next press, and the choices it names.
    said: &'static str,
    said_of: Vec<usize>,
    /// What the choice looked at turned off, as it was: back once that one is off again, so
    /// that looking through its choices leaves the others alone.
    lent: Option<(usize, settings::Off)>,
    /// Reset was pressed once: the next press does it.
    sure: bool,
    /// The light bar's or the haptics' order as it is shown on its page and not saved yet; None: as it is.
    draft: Option<settings::Order>,
    listen: Option<Listen>,
    /// A pad direction held: since when it repeats.
    repeat: Option<(u32, Instant)>,
    /// An arrow key held, as `repeat`; None once ViceHook tells its repeats itself.
    key_repeat: Option<(u32, Instant)>,
    /// The choice selected, since when, and whether it was changed there.
    on: Option<(usize, Instant, bool)>,
    /// Marked choices looked at since the game started: their help tells the new
    /// default, and their row keeps the mark's room, so that it does not jump.
    noted: [bool; CHOICES.len()],
    /// Pages opened since the game started (the menu settings last): no mark on
    /// the main page any more.
    opened: [bool; PARTS.len() + 1],
    /// Berserk's list and when it was asked for; whether its page is to be opened; what is to be chosen there. That mod is
    /// asked in [`frame`] only.
    its: Vec<Line>,
    its_at: Option<Instant>,
    its_wanted: bool,
    its_asks: Vec<(String, String)>,
}

static MENU: Mutex<Menu> = Mutex::new(CLOSED);
const CLOSED: Menu = Menu {
    open: false,
    page: Page::Main,
    sel: 0,
    main_sel: 0,
    top: 0,
    dirty: false,
    dirty_at: None,
    problem: None,
    said: "",
    said_of: Vec::new(),
    lent: None,
    sure: false,
    draft: None,
    listen: None,
    repeat: None,
    key_repeat: None,
    on: None,
    noted: [false; CHOICES.len()],
    opened: [false; PARTS.len() + 1],
    its: Vec::new(),
    its_at: None,
    its_wanted: false,
    its_asks: Vec::new(),
};

/// Those of a page that are not folded away under their switch.
fn shown_rows(of: &'static [Row]) -> impl Iterator<Item = Row> {
    of.iter().copied().filter(|r| !matches!(r, Row::Choice(i) if settings::folded(*i)))
}

impl Menu {
    fn rows(&self) -> Vec<Row> {
        match self.page {
            Page::Main => MAIN_ROWS.into_iter().chain(crate::fire::lends().map(|_| ITS_ROW)).collect(),
            Page::Part(i) => shown_rows(PARTS[i].1).collect(),
            Page::Menu => MENU_ROWS.to_vec(),
            Page::Berserk => (0..self.its.len()).map(Row::Its).collect(),
        }
    }

    fn go(&mut self, page: Page) {
        self.draft = None;
        let from = std::mem::replace(&mut self.page, page);
        if from == Page::Main {
            self.main_sel = self.sel;
        }
        match page {
            Page::Part(i) => self.opened[i] = true,
            Page::Menu => self.opened[PARTS.len()] = true,
            Page::Main | Page::Berserk => {}
        }
        self.top = 0;
        // Still held from opening it: not a press on the new page's first row.
        (self.repeat, self.key_repeat) = (None, None);
        self.sel = match page {
            Page::Main => self.main_sel,
            Page::Berserk => self.its.iter().position(|l| l.name().is_some()).unwrap_or(0),
            // Back on a page of pages: where it was left.
            _ => self.rows().iter().position(|&r| r == Row::Open(from)).unwrap_or(0),
        };
    }

    /// Berserk page: applies the selections and refreshes the list. If absent or empty, returns to the main page.
    fn its(&mut self, now: Instant) {
        let asks = std::mem::take(&mut self.its_asks);
        let chose = !asks.is_empty();
        for (name, value) in asks {
            let took = berserk::choose(&name, &value);
            tracing::info!("berserk: {name} = {value}{}", if took { "" } else { ", which it does not take" });
        }
        let wanted = std::mem::take(&mut self.its_wanted) && self.open;
        let here = self.open && self.page == Page::Berserk;
        if !wanted && !(here && (chose || self.its_at.is_none_or(|at| now.saturating_duration_since(at) >= AGAIN))) {
            return;
        }
        // One option may appear or disappear with another one: the selection stays on the current option.
        let on = if here { self.its.get(self.sel).and_then(Line::name).map(str::to_owned) } else { None };
        (self.its, self.its_at) = (berserk::list().unwrap_or_default(), Some(now));
        if wanted {
            tracing::info!("berserk: its page, {} lines", self.its.len());
        }
        match (self.its.is_empty(), here) {
            (true, true) => self.go(Page::Main),
            (true, false) => {}
            (false, false) => self.go(Page::Berserk),
            (false, true) => {
                let of = |is: &dyn Fn(&Line) -> bool| self.its.iter().position(is);
                self.sel = of(&|l| on.is_some() && l.name() == on.as_deref()).or_else(|| of(&|l| l.name().is_some())).unwrap_or(0);
            }
        }
    }

    fn close(&mut self) {
        self.open = false;
        self.draft = None;
        self.listen = None;
        (self.repeat, self.key_repeat) = (None, None);
        self.land(Instant::now());
        if std::mem::take(&mut self.dirty) {
            settings::save();
        }
    }

    fn act(&mut self, what: Do) {
        if what == Do::Toggle {
            if self.open { self.close() } else { self.open = true }
            return;
        }
        if !self.open {
            return;
        }
        let told = self.said == TWICE;
        self.say("", &[]);
        let sure = std::mem::take(&mut self.sure);
        let lent = self.lent.take();
        let rows = self.rows();
        self.sel = self.sel.min(rows.len() - 1);
        let by = if what == Do::Left { -1 } else { 1 };
        // Nothing to change where it would do nothing.
        if let (Do::Left | Do::Right | Do::Ok | Do::Default, Row::Choice(i)) = (what, rows[self.sel])
            && let Some(other) = settings::needs(i)
        {
            self.say(NEEDS, &[other]);
            self.land(Instant::now());
            return;
        }
        if let (Do::Left | Do::Right | Do::Ok | Do::Default, Row::Choice(i)) = (what, rows[self.sel])
            && let Some(place) = settings::place(i)
        {
            self.order(place, i, what, told);
            self.touched();
            return;
        }
        match what {
            Do::Up | Do::Down => {
                let by = if what == Do::Up { rows.len() - 1 } else { 1 };
                // Past the headings.
                let next = (1..=rows.len()).map(|n| (self.sel + n * by) % rows.len()).find(|&i| !self.heads(rows[i]));
                self.sel = next.unwrap_or(self.sel);
            }
            Do::Back if self.page == Page::Main => self.close(),
            Do::Back => self.go(self.page.up()),
            Do::Default => {
                self.say("Back to the default.", &[]);
                let changed = match rows[self.sel] {
                    Row::Choice(i) => {
                        let (changed, off) = settings::to_default(i);
                        self.others(i, off, lent) || changed
                    }
                    Row::Key => inputs::set_key(inputs::defaults().0),
                    Row::Pad => inputs::set_pad(inputs::defaults().1),
                    _ => {
                        self.say("", &[]);
                        return;
                    }
                };
                self.dirty |= changed;
                self.touched();
            }
            Do::Left | Do::Right | Do::Ok => match rows[self.sel] {
                Row::Choice(i) if what == Do::Ok && settings::swipe_of(i).is_some() => {
                    self.listen = Some(Listen { i, since: Instant::now(), ready: false, held: 0, last: 0 });
                    (self.repeat, self.key_repeat) = (None, None);
                    self.say(PRESS_IT, &[]);
                }
                Row::Choice(i) => {
                    let off = settings::step(i, by);
                    self.others(i, off, lent);
                    self.dirty = true;
                    self.touched();
                }
                Row::Key | Row::Pad => {
                    if rows[self.sel] == Row::Key { inputs::step_key(by) } else { inputs::step_pad(by) }
                    self.dirty = true;
                }
                ITS_ROW if what != Do::Left => self.its_wanted = true,
                Row::Open(page) if what != Do::Left => self.go(page),
                Row::Its(i) => {
                    let line = &mut self.its[i];
                    let to = line.beside(what != Do::Left).map(str::to_owned);
                    if let (Some(to), Line::Option { name, now, .. }) = (to, line) {
                        now.clone_from(&to);
                        self.its_asks.retain(|a| a.0 != *name);
                        self.its_asks.push((name.clone(), to));
                    }
                }
                Row::Reset if what == Do::Ok => {
                    if sure {
                        settings::reset();
                        self.dirty = true;
                        self.say("Everything is as on the first start.", &[]);
                    } else {
                        self.sure = true;
                        self.say("Press again to reset all settings of this mod.", &[]);
                    }
                }
                _ => {}
            },
            Do::Toggle => {}
        }
        self.land(Instant::now());
    }

    /// An order is edited as a whole: until confirmed, any item can be in any place, any number of
    /// times. Confirming saves it if each item occurs once, otherwise the places with the same item are
    /// reported; leaving without confirming keeps the previous order. Confirming again directly after that report
    /// (`told`) fills in the missing items. `n`: the selected place of the order `list`, which is choice `i`.
    fn order(&mut self, (list, n): (usize, usize), i: usize, what: Do, told: bool) {
        let used = settings::order(list);
        let mut order = self.draft.unwrap_or(used);
        let of = CHOICES[i].choices.len() as u8;
        match what {
            Do::Left => order[n] = (order[n] + of - 1) % of,
            Do::Right => order[n] = (order[n] + 1) % of,
            Do::Default => order[n] = CHOICES[i].default,
            _ => {
                let twice = settings::twice(list, &order);
                if !twice.is_empty() && told {
                    let his = order;
                    order = settings::complete(&his, &used);
                    settings::set_order(list, order);
                    settings::save();
                    let put: Vec<usize> = self.rows().iter().filter_map(|r| if let Row::Choice(i) = r { Some(*i) } else { None }).filter(|&i| settings::place(i).is_some_and(|(_, n)| his[n] != order[n])).collect();
                    self.say(PUT_IN, &put[..put.len().min(4)]);
                    self.draft = None;
                    return;
                }
                if !twice.is_empty() {
                    // As many as there is room for.
                    self.say(TWICE, &twice[..twice.len().min(4)]);
                    return;
                }
                if order != used {
                    settings::set_order(list, order);
                    settings::save();
                }
                self.say(SAVED, &[]);
            }
        }
        self.draft = (order != settings::order(list)).then_some(order);
    }

    fn say(&mut self, what: &'static str, of: &[usize]) {
        self.said = what;
        self.said_of = of.to_vec();
    }

    /// `i` was changed and turned `off` what does not go with it: that is said. Off itself
    /// again, it gives back what it had turned off since it was selected (`lent`); whether
    /// it did.
    fn others(&mut self, i: usize, off: settings::Off, lent: Option<(usize, settings::Off)>) -> bool {
        let names = |off: &settings::Off| off.iter().map(|o| o.0).collect::<Vec<_>>();
        let lent = lent.filter(|l| l.0 == i).map(|l| l.1).unwrap_or_default();
        if !off.is_empty() {
            self.say(NOT_TOGETHER, &names(&off));
            self.lent = Some((i, off));
        } else if lent.is_empty() {
        } else if settings::is_on(i) {
            self.lent = Some((i, lent));
        } else {
            settings::give_back(&lent);
            self.say(ON_AGAIN, &names(&lent));
            return true;
        }
        false
    }

    /// The pad while a swipe waits: `held` are the buttons down now or pressed since the last frame.
    /// All of them up again: those are it.
    fn hear(&mut self, held: u32, now: Instant) {
        let Some(l) = &mut self.listen else { return };
        if !l.ready {
            l.ready = held == 0;
            return;
        }
        let new = held & !l.held;
        if new != 0 {
            (l.held, l.last) = (l.held | new, new);
        }
        if held != 0 {
            return;
        }
        if l.held != 0 {
            let name = crate::swipe::name_of(l.held, l.last);
            self.heard(&name);
        } else if now.saturating_duration_since(l.since) >= WAITS {
            self.heard("");
        }
    }

    /// What the waiting swipe is to do, by its name; nothing known: as it was.
    fn heard(&mut self, name: &str) {
        let Some(l) = self.listen.take() else { return };
        self.say("", &[]);
        if settings::set_swipe(l.i, name) {
            self.dirty = true;
            self.touched();
        }
    }

    /// Where the selection is now. A marked choice keeps its mark while it is selected;
    /// left after being looked at, or changed, it is seen, and kept so in the ini.
    fn land(&mut self, now: Instant) {
        let on = match self.rows().get(self.sel) {
            Some(&Row::Choice(i)) if self.open => Some(i),
            _ => None,
        };
        if self.on.map(|on| on.0) == on {
            return;
        }
        if let Some((i, since, changed)) = self.on
            && (changed || now.saturating_duration_since(since) >= READ)
            && settings::see(i)
        {
            self.noted[i] = true;
            self.dirty = true;
        }
        self.on = on.map(|i| (i, now, false));
    }

    /// The selected choice was changed.
    fn touched(&mut self) {
        self.land(Instant::now());
        if let Some(on) = &mut self.on {
            on.2 = true;
        }
    }

    /// A row's mark: a choice's until it is seen; a page's while one of its choices
    /// or pages has one, until the page is opened.
    fn mark(&self, row: Row) -> Option<Mark> {
        let rows: &[Row] = match row {
            Row::Choice(i) => return settings::mark(i),
            Row::Open(Page::Part(i)) if !self.opened[i] => &shown_rows(PARTS[i].1).collect::<Vec<_>>(),
            Row::Open(Page::Menu) if !self.opened[PARTS.len()] => &MENU_ROWS,
            _ => return None,
        };
        let marks = rows.iter().filter_map(|&r| if let Row::Choice(_) | Row::Open(_) = r { self.mark(r) } else { None });
        marks.min_by_key(|&m| m != Mark::New)
    }

    /// A heading in Berserk's list.
    fn heads(&self, row: Row) -> bool {
        matches!(row, Row::Its(i) if self.its.get(i).is_some_and(|l| l.name().is_none()))
    }

    /// The pad: presses, and a held direction repeating.
    fn pad(&mut self, pressed: u32, held: u32, now: Instant) {
        if pressed & pad::TOGGLE != 0 {
            self.act(Do::Toggle);
            return;
        }
        const WHAT: [(u32, Do); 7] = [
            (pad::UP, Do::Up),
            (pad::DOWN, Do::Down),
            (pad::LEFT, Do::Left),
            (pad::RIGHT, Do::Right),
            (pad::A, Do::Ok),
            (pad::B, Do::Back),
            (pad::X, Do::Default),
        ];
        for (bit, what) in WHAT {
            if pressed & bit != 0 {
                if !matches!(what, Do::Ok | Do::Back | Do::Default) {
                    self.repeat = Some((bit, now + Duration::from_millis(400)));
                }
                self.act(what);
            }
        }
        if let Some((bit, at)) = self.repeat {
            if held & bit == 0 || !self.open {
                self.repeat = None;
            } else if now >= at {
                self.repeat = Some((bit, now + Duration::from_millis(90)));
                self.again(WHAT.iter().find(|w| w.0 == bit).map_or(Do::Up, |w| w.1));
            }
        }
    }

    /// A held direction once more: round the list's end only on a new press.
    fn again(&mut self, what: Do) {
        let rows = self.rows();
        let last = rows.len() - 1;
        let first = rows.iter().position(|&r| !self.heads(r)).unwrap_or(0);
        if !((what == Do::Up && self.sel <= first) || (what == Do::Down && self.sel >= last)) {
            self.act(what);
        }
    }

    /// An arrow key held, as a pad's direction: ViceHook since 0.30.0 (VISE since 0.9.8)
    /// tells only that a key went down or up. `held`: whether it is down now; its going up
    /// is not always told (the window left meanwhile).
    fn held_key(&mut self, now: Instant, held: impl FnOnce(u32) -> bool) {
        let Some((key, at)) = self.key_repeat else { return };
        if !self.open || !held(key) {
            self.key_repeat = None;
        } else if now >= at {
            self.key_repeat = Some((key, now + Duration::from_millis(90)));
            if let Some(what) = arrow(key) {
                self.again(what);
            }
        }
    }

    /// Label, value and help in the menu's language, and whether the value is
    /// not the default.
    fn label(&self, row: Row) -> (String, String, String, bool) {
        let all = |label: &str, value: String, help: &str, changed| (tr(label).to_owned(), value, tr(help).to_owned(), changed);
        // Said beside every value that is the default.
        let marked = |v: String, changed: bool| if changed { v } else { format!("{v} ({})", tr("default")) };
        match row {
            Row::Choice(i) => {
                let c = &CHOICES[i];
                let used = settings::value(i);
                if let (Some((_, n)), Some(order)) = (settings::place(i), self.draft) {
                    let v = order[n];
                    return all(c.label, marked(shown(i, v), v != c.default), c.help, v != c.default || v != used);
                }
                let v = used;
                if self.listen.is_some_and(|l| l.i == i) {
                    return all(c.label, "\u{2026}".to_owned(), c.help, true);
                }
                if settings::needs(i).is_some() {
                    // What it comes to, whatever is kept for later. A colour stays what it is:
                    // off is one of them.
                    let off = c.choices.iter().position(|&c| c == "off").filter(|_| !c.key.ends_with("_colour"));
                    return all(c.label, shown(i, off.map_or(v, |off| off as u8)), c.help, false);
                }
                all(c.label, marked(shown(i, v), v != c.default), c.help, v != c.default)
            }
            Row::Key => {
                let now = inputs::key().0;
                let changed = now != inputs::defaults().0;
                all("Menu key", marked(or_off(now), changed), "Any other key: in EnhancedTriggers.ini.", changed)
            }
            Row::Pad => {
                let now = inputs::pad().0;
                let changed = now != inputs::defaults().1;
                all("Menu on the pad", marked(or_off(now), changed), "Hold, then press. Others: in EnhancedTriggers.ini.", changed)
            }
            Row::Open(Page::Menu) => all("Menu settings", ">".into(), "Colours, language, size, position, keys, updates, reset.", false),
            Row::Reset => all("Reset everything", "Enter".into(), "All settings of this mod back to their defaults.", false),
            Row::Open(Page::Part(13)) => all(PARTS[13].0, ">".into(), "Which effect the bar shows when several are active.", false),
            Row::Open(Page::Part(29)) => all(PARTS[29].0, ">".into(), "What gives way to what when several are felt at once.", false),
            Row::Open(Page::Part(i)) => all(PARTS[i].0, ">".into(), "Opens this page. Every effect can be switched off.", false),
            ITS_ROW => all("Berserk", ">".into(), "The options of the mod Berserk.", false),
            Row::Open(Page::Main) => Default::default(),
            // In its own words.
            Row::Its(i) => match self.its.get(i) {
                Some(Line::Heading(title)) => (title.clone(), String::new(), String::new(), false),
                Some(line @ Line::Option { title, help, .. }) => (title.clone(), line.shown().to_owned(), help.clone(), false),
                None => Default::default(),
            },
        }
    }
}

/// A key's or a combination's name; "off" in the menu's language.
fn or_off(name: String) -> String {
    if name.eq_ignore_ascii_case("off") { tr("off").to_owned() } else { name }
}

/// What opens the menu, for the notice at the start: by the key, by the pad, or by either.
pub(crate) fn opened_by() -> String {
    let (key, pad) = (inputs::key(), inputs::pad());
    match (key.1 != 0, pad.1 != (0, 0)) {
        (true, true) => lang::fill("Menu: {} or {}", &[&key.0, &pad.0]),
        (false, false) => String::new(),
        (by_key, _) => format!("{}: {}", tr("Menu"), if by_key { key.0 } else { pad.0 }),
    }
}

/// Why choice `i` does nothing now, where it does nothing.
fn waits(i: usize) -> Option<String> {
    let other = settings::needs(i)?;
    Some(match settings::needs_as(i) {
        Some(value) => lang::fill(NEEDS_AS, &[tr(value)]),
        None => lang::fill(NEEDS, &[tr(CHOICES[other].label)]),
    })
}

/// Why the swipe that choice `i` is about would do nothing here, as it is set.
fn in_vain(i: usize) -> Option<&'static str> {
    match settings::swipe(settings::swipe_of(i)?) {
        act if act.is_berserks() && !crate::fire::runs() => Some(crate::swipe::NO_BERSERK),
        Act::Pad { .. } if crate::out::pad().0 != 0 && !pad::layer_reads(2000) => Some(NOT_PRESSED),
        _ => None,
    }
}

/// How the haptics are doing: under the help of their switch, while it is on.
fn doing(i: usize) -> Option<&'static str> {
    if i != s::HAPTICS || !settings::haptics() {
        return None;
    }
    #[cfg(test)]
    return *tests::NOTE.lock().unwrap();
    #[cfg(not(test))]
    crate::haptics::note()
}

/// Choice `v` of choice `i`, in the menu's language.
fn shown(i: usize, v: u8) -> String {
    let c = &CHOICES[i];
    // The ini's own, as it is written there.
    if let Some(dir) = settings::swipe_of(i).filter(|_| usize::from(v) == c.choices.len() - 1) {
        return crate::swipe::own_name(dir);
    }
    // "Strong" is another word of a buzz than of a strength in some languages.
    match c.choices[usize::from(v)] {
        _ if i == s::LANGUAGE => lang::name(v),
        "weak" if c.key.ends_with("_strength") => lang::strength("strength: weak"),
        "medium" if c.key.ends_with("_strength") => lang::strength("strength: medium"),
        "strong" if c.key.ends_with("_strength") => lang::strength("strength: strong"),
        other => tr(other).to_owned(),
    }
}

/// A mark's word, in capitals as it is written.
fn mark_word(mark: Mark) -> &'static str {
    tr(match mark {
        Mark::New => "NEW",
        Mark::Changed => "CHANGED",
    })
}

fn arrow(key: u32) -> Option<Do> {
    Some(match key {
        VK_UP => Do::Up,
        VK_DOWN => Do::Down,
        VK_LEFT => Do::Left,
        VK_RIGHT => Do::Right,
        _ => return None,
    })
}

/// Keys, on the script thread. `down`: it was down already (held).
pub(crate) fn key(key: u32, down: bool, up: bool) {
    if up {
        return;
    }
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    if menu.listen.is_some() {
        // Some ViceHooks tell the pad's buttons as keys too; those are heard as the pad's.
        if !down && !matches!(key, 0..=6 | 0xC3..=0xDA) {
            menu.heard(&format!("key {}", inputs::key_name(key)));
        }
        return;
    }
    if key == inputs::key().1 {
        if !down {
            menu.act(Do::Toggle);
        }
        return;
    }
    let what = match key {
        VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
            menu.key_repeat = if down { None } else { Some((key, Instant::now() + Duration::from_millis(400))) };
            let Some(what) = arrow(key) else { return };
            what
        }
        VK_RETURN if !down => Do::Ok,
        VK_BACK if !down => Do::Back,
        VK_DELETE if !down => Do::Default,
        _ => return,
    };
    menu.act(what);
}

pub(crate) fn set_problem(problem: Option<Problem>) {
    MENU.lock().unwrap_or_else(|e| e.into_inner()).problem = problem;
}

/// The game's pause menu holds the script, so this menu could neither be drawn nor
/// worked with a pad, and it would keep the pad from the pause menu: it closes.
/// From any thread.
pub(crate) fn close_for_pause() {
    let mut menu = match MENU.try_lock() {
        Ok(menu) => menu,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    if menu.open {
        // Saved by the script's next frame: not on this thread, which sends the reports.
        menu.open = false;
        menu.draft = None;
        menu.listen = None;
        (menu.repeat, menu.key_repeat) = (None, None);
        // Now: the pause is no time a mark was read in.
        menu.land(Instant::now());
        pad::set(false, inputs::pad().1);
        pad::keep_all(false);
        tracing::info!("menu: closed, the game is paused");
    }
}

/// The mod leaves the game (a reload): what was changed is saved, as on closing.
pub(crate) fn leave() {
    if let Ok(mut menu) = MENU.try_lock()
    {
        menu.open = false;
        menu.land(Instant::now());
        if std::mem::take(&mut menu.dirty) {
            settings::save();
        }
    }
}

/// Once per frame, from the script.
pub(crate) fn frame(api: &Api) {
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    // Closed for the pause menu: what was changed is saved here.
    if !menu.open {
        menu.land(Instant::now());
    }
    // Menu open while the player is driving: save shortly after a change, as the game may be closed with it open.
    let now = Instant::now();
    menu.dirty_at = if menu.dirty { menu.dirty_at.or(Some(now)) } else { None };
    let kept = menu.dirty_at.is_some_and(|at| now.saturating_duration_since(at) >= KEPT);
    if (!menu.open || kept) && std::mem::take(&mut menu.dirty) {
        settings::save();
        menu.dirty_at = None;
    }
    pad::set(menu.open, inputs::pad().1);
    let (pressed, held) = pad::poll(api);
    if menu.listen.is_some() {
        // The menu's own combination is one like any other here.
        let combo = if pressed & pad::TOGGLE != 0 { inputs::pad().1.1 } else { 0 };
        menu.hear(held | pressed & !pad::TOGGLE | combo, Instant::now());
    } else {
        menu.pad(pressed, held, Instant::now());
    }
    menu.its(Instant::now());
    // SAFETY: a plain query.
    menu.held_key(Instant::now(), |key| unsafe { GetAsyncKeyState(key as i32) } < 0);
    pad::set(menu.open, inputs::pad().1);
    pad::keep_all(menu.listen.is_some());
    if menu.open {
        api.block(&[VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_BACK, VK_DELETE].map(|k| k as i32));
        draw(&mut menu, api);
    }
}

/// The key that closes the menu (Backspace when there is none).
fn close_with() -> String {
    let (name, code) = inputs::key();
    if code == 0 { "Backspace".to_owned() } else { name }
}

/// The pad and what the player is holding, for the top of the menu.
fn now_lines() -> [String; 2] {
    let pad = match crate::out::pad() {
        (0, _) => tr("Pad: no DualSense found yet").to_owned(),
        (pid, bluetooth) => format!("{} ({})", crate::out::name(pid), if bluetooth { "Bluetooth" } else { "USB" }),
    };
    let now = crate::now();
    let what = if now.in_vehicle { tr("in a vehicle").to_owned() } else { tr(crate::title::group_name(now.group)).to_owned() };
    [pad, format!("{}: {what}", tr("Now"))]
}

/// Width over height of the game's window (16:9 until it is in front).
fn aspect() -> f32 {
    static LAST: Mutex<f32> = Mutex::new(16.0 / 9.0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain queries.
    unsafe {
        let window = GetForegroundWindow();
        let (mut pid, mut r) = (0, RECT::default());
        if !window.is_null()
            && GetWindowThreadProcessId(window, &mut pid) != 0
            && pid == GetCurrentProcessId()
            && GetClientRect(window, &mut r) != 0
            && r.right > 0
            && r.bottom > 0
        {
            *last = r.right as f32 / r.bottom as f32;
        }
    }
    *last
}

/// Colours as 0xRRGGBB.
struct Theme {
    back: u32,
    /// The bar at the top runs from the first to the second; headings have the
    /// first, the selected row the second.
    from: u32,
    to: u32,
    ink: u32,
    dim: u32,
    /// The weather lines, and values that are not the default.
    now: u32,
    changed: u32,
}

/// By `menu_colours`' choices.
const THEMES: [Theme; 5] = [
    // vice city: hot pink and turquoise on deep violet.
    Theme { back: 0x1A0B2E, from: 0xFF4FA3, to: 0x22D3EE, ink: 0xE9DDF7, dim: 0xB39BCB, now: 0x5EEAF5, changed: 0xFF8AC4 },
    // sunset: orange into pink on plum.
    Theme { back: 0x24101F, from: 0xFF9A3D, to: 0xFF4D7E, ink: 0xF7E3DC, dim: 0xC7A2A6, now: 0xFFC27A, changed: 0xFFA25E },
    // ocean: the first version's.
    Theme { back: 0x0E1218, from: 0x35B6C9, to: 0x35B6C9, ink: 0xC9D1D9, dim: 0x9AA7B4, now: 0x35B6C9, changed: 0x6FE3B4 },
    // palm: greens.
    Theme { back: 0x0B1A16, from: 0x3DDC97, to: 0xD7F25C, ink: 0xD9EBE2, dim: 0x93B3A5, now: 0x7CF0BE, changed: 0xD7F25C },
    // plain: greys.
    Theme { back: 0x141414, from: 0xE0E0E0, to: 0x8A8A8A, ink: 0xD6D6D6, dim: 0xA0A0A0, now: 0xFFFFFF, changed: 0xFFD866 },
];

/// `t` of the way from one colour to another.
fn mix(from: u32, to: u32, t: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, &s| {
        let (a, b) = ((from >> s & 255) as f32, (to >> s & 255) as f32);
        all | ((a + (b - a) * t).round() as u32) << s
    })
}

/// Draws in the menu's own units (parts of the window's height, from its top
/// left corner), at its size and place.
struct Pen<'a> {
    api: &'a Api,
    /// The corner, in parts of the window; `k` scales, `a` is the window's shape.
    x: f32,
    y: f32,
    k: f32,
    a: f32,
    /// The menu's width where it is mirrored (a language from right to left).
    mirror: Option<f32>,
}

impl Pen<'_> {
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, rgba: u32) {
        let (kx, k) = (self.k / self.a, self.k);
        let x = self.mirror.map_or(x, |m| m - x - w);
        self.api.rect(self.x + x * kx, self.y + y * k, w * kx, h * k, rgba);
    }
    fn text(&self, text: &str, x: f32, y: f32, size: f32, rgba: u32, align: i32) {
        let put = |text: &str, x: f32, align| {
            self.api.text(text, self.x + x * self.k / self.a, self.y + y * self.k, size * self.k, rgba, align)
        };
        match self.mirror {
            None => put(text, x, align),
            // Marked, so that numbers and names in it keep their order.
            Some(m) => put(&format!("\u{202B}{text}\u{202C}"), m - x, 2 - align),
        }
    }
}

/// The items that are not in any place of the order being edited, as many as there is room for.
fn missing(menu: &Menu) -> String {
    let list = menu.rows().iter().find_map(|r| if let Row::Choice(i) = r { settings::place(*i) } else { None });
    let all = menu.draft.zip(list).map(|(d, (list, _))| settings::missing(list, &d)).unwrap_or_default();
    let more = if all.len() > 3 { ", \u{2026}" } else { "" };
    all.iter().take(3).map(|e| tr(e)).collect::<Vec<_>>().join(", ") + more
}

fn draw(menu: &mut Menu, api: &Api) {
    const WHITE: u32 = 0xFFFF_FFFF;
    const WARN: u32 = 0xFFC6_5CFF;
    const TEXT: f32 = 0.0195;
    const HEAD: f32 = 0.100;
    const FOOT: f32 = 0.086;
    /// The widest a line of text may be.
    const LINE: f32 = W - 2.0 * P;
    const W: f32 = 0.50;
    const H: f32 = HEAD + BODY + FOOT;
    const P: f32 = 0.016;
    /// Left free at the window's edges.
    const EDGE: f32 = 0.03;

    let theme = &THEMES[usize::from(settings::value(s::COLOURS)).min(THEMES.len() - 1)];
    let solid = |rgb: u32| rgb << 8 | 0xFF;
    let (base_ink, dim) = (solid(theme.ink), solid(theme.dim));
    // A choice that does nothing now.
    let faint = solid(mix(theme.ink, theme.back, 0.5));
    // New and changed: the headings' colour.
    let accent = solid(theme.from);
    let rows = menu.rows();
    menu.sel = menu.sel.min(rows.len() - 1);
    menu.land(Instant::now());
    let visible = rows.len().min(VISIBLE);
    // With its heading, where it is the first under it.
    let from = if menu.sel > 0 && menu.heads(rows[menu.sel - 1]) { menu.sel - 1 } else { menu.sel };
    menu.top = menu.top.clamp(menu.sel.saturating_sub(visible - 1), from).min(rows.len().saturating_sub(visible));
    let a = aspect();
    // Never bigger than the window.
    let k = settings::menu_size().min((1.0 - 2.0 * EDGE) / H).min((a - 2.0 * EDGE) / W);
    let (left, right) = (EDGE / a, 1.0 - (EDGE + W * k) / a);
    let (top, bottom) = (EDGE, 1.0 - EDGE - H * k);
    let (x, y) = match settings::value(s::PLACE) {
        1 => (left, bottom),
        2 => ((left + right) / 2.0, (top + bottom) / 2.0),
        3 => (right, top),
        4 => (right, bottom),
        _ => (left, top),
    };
    let pen = Pen { api, x, y, k, a, mirror: lang::rtl().then_some(W) };
    pen.rect(0.0, 0.0, W, H, theme.back << 8 | settings::menu_alpha());
    const STEPS: u32 = 24;
    for i in 0..STEPS {
        let w = W / STEPS as f32;
        pen.rect(w * i as f32, 0.0, w, 0.005, solid(mix(theme.from, theme.to, i as f32 / (STEPS - 1) as f32)));
    }
    let title = match menu.page {
        Page::Main => "ENHANCED TRIGGERS".to_owned(),
        // Cars and motorcycles have pages of the same names: the page it is opened from too.
        Page::Part(i) => match menu.page.up() {
            Page::Part(up) => format!("{}: {}", lang::heading(PARTS[up].0), lang::heading(PARTS[i].0)),
            _ => lang::heading(PARTS[i].0),
        },
        Page::Menu => lang::heading("Menu settings"),
        Page::Berserk => "BERSERK".to_owned(),
    };
    // A line too long in some language is written a little smaller.
    let fit = |text: &str, size: f32, room: f32| size.min(room / lang::width(text).max(1.0));
    // Capitals are less wide than they are counted.
    pen.text(&title, P, 0.014, fit(&title, 0.024, LINE * 1.1), WHITE, 0);
    let (lines, ink): ([String; 2], u32) = match menu.problem {
        None => (now_lines(), solid(theme.now)),
        Some(p) => {
            let text = match p {
                Problem::OtherBuild => "Not running: this is not game build 1.0.2.1,|the only one this mod knows.",
                Problem::Failed => "Not running: see EnhancedTriggers.log|next to EnhancedTriggers.asi.",
            };
            (lang::wrap(tr(text), 0.0), WARN)
        }
    };
    pen.text(&lines[0], P, 0.045, fit(&lines[0], 0.017, LINE), ink, 0);
    pen.text(&lines[1], P, 0.067, fit(&lines[1], 0.017, LINE), ink, 0);

    let mut at = HEAD;
    for (i, &row) in rows.iter().enumerate().skip(menu.top).take(visible) {
        let sel = i == menu.sel;
        if sel {
            pen.rect(P * 0.5, at, W - P, ROW, theme.to << 8 | 0x48);
            pen.rect(P * 0.5, at, 0.003, ROW, solid(theme.to));
        }
        let (label, value, _, changed) = menu.label(row);
        let idle = matches!(row, Row::Choice(i) if settings::needs(i).is_some());
        let ink = match (idle, sel) {
            _ if menu.heads(row) => accent,
            (true, false) => faint,
            (true, true) => dim,
            (false, true) => WHITE,
            (false, false) => base_ink,
        };
        let ty = at + (ROW - TEXT) * 0.4;
        // New or changed: a small word after the label. Its room stays once it
        // is seen, so that the row's size does not jump.
        let mark = menu.mark(row);
        let room_for = mark.or(match row {
            Row::Choice(i) if menu.noted[i] => settings::marked(i),
            _ => None,
        });
        // Where the label and its value (as it is when chosen, so that the
        // size does not jump) are too wide together, both are written smaller;
        // the mark not below a size still read.
        // Under its switch: a little to the right.
        let inset = if matches!(row, Row::Choice(i) if settings::under(i).is_some()) { P } else { 0.0 };
        let label_w = lang::width(&label);
        let (room, gap) = if value.is_empty() { (LINE - inset, 0.0) } else { (LINE - inset - 0.012, lang::width(&format!("< {value} >"))) };
        let (mark_w, gap) = room_for.map_or((0.0, gap), |m| (lang::width(mark_word(m)), gap + MARK_GAP));
        let rest = label_w + gap;
        let mut size = TEXT.min(room / (rest + MARK * mark_w).max(1.0));
        let mut small = size * MARK;
        if small < MARK_LEAST {
            small = MARK_LEAST;
            size = TEXT.min((room - small * mark_w) / rest.max(1.0));
        }
        let ty = ty + (TEXT - size) * 0.6;
        pen.text(&label, P + inset, ty, size, ink, 0);
        if let Some(m) = mark {
            pen.text(mark_word(m), P + inset + label_w * size + MARK_GAP * size, ty + (size - small) * 0.7, small, accent, 0);
        }
        if !value.is_empty() {
            let value = if sel && !idle && matches!(row, Row::Choice(_) | Row::Key | Row::Pad | Row::Its(_)) { format!("< {value} >") } else { value };
            // In another place of the order too: to be put right.
            let again = matches!(row, Row::Choice(i) if menu.draft.is_some_and(|d| settings::place(i).is_some_and(|(_, n)| settings::again(&d, n))));
            pen.text(&value, W - P, ty, size, if again { WARN } else if changed { solid(theme.changed) } else { ink }, 2);
        }
        at += ROW;
    }
    if rows.len() > visible {
        let whole = ROW * visible as f32;
        let (shown, all) = (visible as f32, rows.len() as f32);
        pen.rect(W - 0.006, HEAD, 0.005, whole, theme.to << 8 | 0x50);
        pen.rect(W - 0.006, HEAD + whole * menu.top as f32 / all, 0.005, whole * shown / all, solid(theme.to));
        // Said in words too: a scroll bar alone is easily missed.
        let options = |rows: &[Row]| rows.iter().filter(|&&r| !menu.heads(r)).count();
        let below = options(&rows[menu.top + visible..]);
        let more = if below > 0 { format!("\u{25BC} {}: {below}", tr("More options below")) } else { format!("\u{25B2} {}", tr("More options above")) };
        // Beside it, in the marks' colour: how many of those are new.
        let hidden = if below > 0 { &rows[menu.top + visible..] } else { &rows[..menu.top] };
        let new = hidden.iter().filter(|&&r| menu.mark(r) == Some(Mark::New)).count();
        let new = if new > 0 { format!("{}: {new}", tr(if below > 0 { "New options below" } else { "New options above" })) } else { String::new() };
        let apart = lang::width(&more) + 1.5;
        let size = 0.015_f32.min(LINE / (apart + lang::width(&new)));
        pen.text(&more, P, HEAD + whole + 0.004, size, solid(theme.to), 0);
        if !new.is_empty() {
            pen.text(&new, P + apart * size, HEAD + whole + 0.004, size, accent, 0);
        }
    }
    let foot = HEAD + BODY;
    let named = |text: &str, of: &[usize]| lang::fill(text, &[&of.iter().map(|&i| tr(CHOICES[i].label)).collect::<Vec<_>>().join(", ")]);
    let left = menu.listen.map_or(0, |l| WAITS.saturating_sub(l.since.elapsed()).as_millis().div_ceil(1000));
    let why = match rows[menu.sel] {
        Row::Choice(i) => waits(i),
        _ => None,
    };
    let (help, ink) = match &why {
        _ if menu.said.is_empty() => (menu.label(rows[menu.sel]).2, base_ink),
        // Pressed all the same.
        Some(why) if menu.said == NEEDS => (why.clone(), WARN),
        _ if menu.said == PRESS_IT => (lang::fill(PRESS_IT, &[&left.to_string()]), WARN),
        _ if menu.said == TWICE => {
            let places: Vec<_> = menu.said_of.iter().map(|&i| tr(CHOICES[i].label)).collect();
            (lang::fill(TWICE, &[&places.join(", "), &missing(menu)]), WARN)
        }
        _ => (named(menu.said, &menu.said_of), WARN),
    };
    // Why it does nothing now, or a changed default, while it is looked at: a line more
    // under the help, the help a little smaller where it has two already.
    let more = match rows[menu.sel] {
        Row::Choice(i) if menu.said.is_empty() && menu.draft.is_some() && settings::place(i).is_some() => Some(match missing(menu) {
            none if none.is_empty() => tr(NOT_YET).to_owned(),
            some => lang::fill(MISSING, &[&some]),
        }),
        Row::Choice(i) if menu.said.is_empty() => match why {
            None if (menu.noted[i] || settings::mark(i).is_some()) && settings::marked(i) == Some(Mark::Changed) => {
                Some(lang::fill(NEW_DEFAULT, &[&shown(i, CHOICES[i].default)]))
            }
            None => in_vain(i).or_else(|| doing(i)).map(|why| tr(why).to_owned()),
            why => why,
        },
        _ => None,
    };
    let [first, second] = lang::wrap(&help, LINE / 0.016);
    let mut lines = vec![(first, ink), (second, ink)];
    let (size, ys): (f32, &[f32]) = match more {
        // Too long for two lines: three, a little smaller.
        None if lang::width(&lines[1].0) * 0.0145 > LINE => {
            let [first, rest] = lang::wrap(&help, LINE / 0.0145);
            let [second, third] = lang::wrap(&rest, LINE / 0.0145);
            lines = vec![(first, ink), (second, ink), (third, ink)];
            (0.0145, &[0.006, 0.0225, 0.039])
        }
        None => (0.016, &[0.010, 0.031]),
        Some(line) if lines[1].0.is_empty() => {
            lines[1] = (line, accent);
            (0.016, &[0.010, 0.031])
        }
        Some(line) => {
            let [first, second] = lang::wrap(&help, LINE / 0.0145);
            if second.is_empty() {
                lines = vec![(first, ink), (line, accent)];
                (0.0145, &[0.010, 0.031])
            } else {
                lines = vec![(first, ink), (second, ink), (line, accent)];
                (0.0145, &[0.006, 0.0225, 0.039])
            }
        }
    };
    for ((line, ink), y) in lines.iter().zip(ys) {
        if !line.is_empty() {
            pen.text(line, P, foot + y, fit(line, size, LINE), *ink, 0);
        }
    }
    let main = menu.page == Page::Main;
    let act = match rows[menu.sel] {
        Row::Choice(i) if settings::place(i).is_some() => "save",
        Row::Choice(i) if settings::swipe_of(i).is_some() => "any button",
        Row::Choice(_) | Row::Key | Row::Pad | Row::Its(_) => "change",
        _ => "choose",
    };
    let leave = if main { "close" } else { "back" };
    let key = if main { close_with() } else { "Backspace".to_owned() };
    // That mod does not say what its defaults are.
    let del = if menu.page == Page::Berserk { String::new() } else { format!("Del / {}: {}    ", tr("Square"), tr("default")) };
    let keys = format!("Enter / X: {}    {del}{key} / O: {}", tr(act), tr(leave));
    pen.text(&keys, P, foot + 0.057, fit(&keys, 0.015, LINE), dim, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Berserk's options are the last page, while that mod is there and says what it has.
    #[test]
    fn berserk_has_a_page_while_it_is_there() {
        use crate::berserk::tests::{ASKED, HAS, choose_it, options};
        use crate::fire::tests::lent;
        settings::reset();
        let api = crate::vh::fake::api();
        let here = |ago| lent(Some((options as *const () as usize, choose_it as *const () as usize, ago)));
        let shot = |m: &mut Menu, name: &str| {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            draw(m, &api);
            let all = crate::vh::fake::DRAWN.lock().unwrap().join("\n");
            let _ = std::fs::write(format!("shot_berserk_{name}.txt"), &all);
            all
        };
        lent(None);
        let t0 = Instant::now();
        let mut m = Menu { open: true, ..CLOSED };
        assert_eq!(m.rows(), MAIN_ROWS);
        *HAS.lock().unwrap() = ["on", "1", "7%"];
        ASKED.lock().unwrap().clear();
        here(0);
        assert_eq!((m.rows().len(), m.rows().last()), (14, Some(&ITS_ROW)));
        // Up from the first row is the last one. It opens with the script's next look, on the first option.
        m.act(Do::Up);
        assert!(shot(&mut m, "main").contains(" Berserk\n"));
        m.act(Do::Ok);
        assert_eq!(m.page, Page::Main);
        m.its(t0);
        assert_eq!((m.page, m.sel, m.rows().len()), (Page::Berserk, 1, 5));
        let all = shot(&mut m, "page");
        assert!(["BERSERK", "Modes", "< On (default) >", "Kills make your guns faster.", " 7%"].iter().all(|t| all.contains(t)) && !all.contains("Del /"), "{all}");
        // Headings are passed by, both ways and round the end.
        m.act(Do::Up);
        assert_eq!(m.sel, 4);
        m.act(Do::Up);
        assert_eq!(m.sel, 2);
        // The fire rate is chosen: that mod is asked once for two quick presses, and berserk is off then.
        m.act(Do::Right);
        m.act(Do::Right);
        m.act(Do::Left);
        assert!(ASKED.lock().unwrap().is_empty() && m.its[2].shown() == "x3 = chaos");
        m.its(t0);
        assert_eq!(*ASKED.lock().unwrap(), [("Rate".to_owned(), "3".to_owned())]);
        assert_eq!((m.its[1].shown(), m.its[2].shown(), m.sel), ("Off", "x3 = chaos", 2));
        // What it does not take is as it was.
        m.act(Do::Down);
        m.act(Do::Left);
        m.its(t0);
        assert_eq!((ASKED.lock().unwrap().last().unwrap().1.as_str(), m.its[4].shown()), ("bad", "7%"));
        // Its key changed something: seen a moment later. Delete does nothing here.
        HAS.lock().unwrap()[0] = "on";
        m.its(t0 + Duration::from_millis(100));
        assert_eq!(m.its[1].shown(), "Off");
        m.act(Do::Default);
        m.its(t0 + Duration::from_millis(700));
        assert_eq!((m.its[1].shown(), m.sel, m.said, m.dirty), ("On (default)", 4, "", false));
        shot(&mut m, "end");
        // Back, and in again; it leaves the game: the page and its row are gone.
        m.act(Do::Back);
        assert_eq!((m.page, m.sel), (Page::Main, 13));
        m.act(Do::Ok);
        m.its(t0 + Duration::from_millis(800));
        assert_eq!(m.page, Page::Berserk);
        here(2100);
        m.act(Do::Right);
        m.its(t0 + Duration::from_millis(900));
        assert_eq!((m.page, ASKED.lock().unwrap().len()), (Page::Main, 2));
        shot(&mut m, "gone");
        assert_eq!((m.rows().len(), m.sel), (13, 12));
        // Closed before it opened: it does not open by itself.
        here(0);
        m.sel = 13;
        m.act(Do::Ok);
        m.act(Do::Toggle);
        m.its(t0 + Duration::from_millis(1000));
        assert_eq!((m.page, m.open), (Page::Main, false));
        lent(None);
        ASKED.lock().unwrap().clear();
    }

    /// Options under a switch are shown only while it is on, and their selected values are kept;
    /// only one of these two switches can be on.
    #[test]
    fn a_switch_folds_away_what_is_under_it() {
        use crate::light::Flash::*;
        settings::reset();
        let api = crate::vh::fake::api();
        let mut m = Menu { open: true, page: Page::Part(25), ..CLOSED };
        let is = |m: &Menu| m.rows().iter().map(|r| if let Row::Choice(i) = r { *i } else { 0 }).collect::<Vec<_>>();
        let up_down = [s::UP_DOWN, s::EACH_PROFILE, s::PROFILE_UP, s::PROFILE_DOWN];
        let each = [s::UP_DOWN, s::EACH_PROFILE, s::PROFILE_UP, s::PROFILE_DOWN, s::PROFESSIONAL, s::HARDENED, s::VIOLENT, s::PSYCHO, s::IRREDEEMABLE];
        assert_eq!(is(&m), up_down);
        m.sel = 1;
        m.act(Do::Down);
        m.act(Do::Right);
        let chosen = settings::value(s::PROFILE_UP);
        assert_ne!(chosen, CHOICES[s::PROFILE_UP].default);
        assert!(settings::flash_light(ProfileUp) && !settings::flash_light(Hardened));
        // The other one on: this one off, and what is under it folded away; that is said.
        (m.sel, m.said) = (1, "");
        m.act(Do::Ok);
        assert_eq!((is(&m), m.said, &m.said_of[..]), (each.to_vec(), NOT_TOGETHER, &[s::UP_DOWN][..]));
        assert!(settings::flash_light(ProfileUp) && settings::flash_light(ProfileDown) && settings::flash_light(Hardened), "what he does, and a new profile");
        crate::vh::fake::DRAWN.lock().unwrap().clear();
        for sel in 0..9 {
            m.sel = sel;
            draw(&mut m, &api);
        }
        let _ = std::fs::write("shot_each_profile.txt", crate::vh::fake::DRAWN.lock().unwrap().join("\n"));
        m.sel = 0;
        m.act(Do::Ok);
        assert_eq!((is(&m), settings::value(s::PROFILE_UP)), (up_down.to_vec(), chosen));
        m.act(Do::Ok);
        assert_eq!(is(&m), each, "at once off again: as it was");
        m.act(Do::Ok);
        m.act(Do::Down);
        m.act(Do::Up);
        m.act(Do::Ok);
        assert_eq!(is(&m), [s::UP_DOWN, s::EACH_PROFILE], "neither, if he likes");
        settings::reset();
    }

    #[test]
    fn every_page_works_and_is_in_every_language() {
        let api = crate::vh::fake::api();
        let shot = || {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            frame(&api);
            crate::vh::fake::DRAWN.lock().unwrap().join("\n")
        };
        let press = |keys: &[u32]| keys.iter().for_each(|&k| { key(k, false, false); key(k, true, true) });
        assert_eq!(shot(), "");
        press(&[0x72]);
        assert!(shot().contains("ENHANCED TRIGGERS") && shot().contains("< enhanced (default) >"));
        for lang in 0..lang::CODES.len() {
            for (page, rows) in [(Page::Main, 13), (Page::Part(26), 4), (Page::Part(27), 5), (Page::Part(28), 32), (Page::Part(29), 9), (Page::Part(0), 9), (Page::Part(1), 5), (Page::Part(2), 6), (Page::Part(3), 5), (Page::Part(4), 8), (Page::Part(5), 6), (Page::Part(6), 3), (Page::Part(7), 14), (Page::Part(23), 3), (Page::Part(24), 7), (Page::Part(25), 4), (Page::Part(8), 3), (Page::Part(9), 8), (Page::Part(10), 6), (Page::Part(11), 7), (Page::Part(12), 2), (Page::Part(13), 13), (Page::Part(14), 2), (Page::Part(15), 6), (Page::Part(16), 4), (Page::Part(17), 7), (Page::Part(18), 4), (Page::Part(19), 11), (Page::Part(20), 4), (Page::Part(21), 3), (Page::Part(22), 4), (Page::Menu, 9)] {
                for sel in 0..rows {
                    { let mut m = MENU.lock().unwrap(); m.page = page; m.sel = sel; assert_eq!(m.rows().len(), rows); }
                    let all = shot();
                    let _ = std::fs::write(format!("shot_{lang}_{page:?}_{sel}.txt"), &all);
                }
            }
            settings::CHOICES.iter().flat_map(|c| c.choices).for_each(|c| { tr(c); });
            NOTES.iter().for_each(|n| { tr(n); });
            for said in [NOT_TOGETHER, ON_AGAIN, NEEDS, NEEDS_AS, TWICE, PUT_IN, SAVED, NOT_YET, MISSING, PRESS_IT, NOT_PRESSED, crate::swipe::NO_BERSERK, "any button", "save", "Back to the default.", "Everything is as on the first start.", "Press again to reset all settings of this mod."] {
                tr(said);
            }
            lang::fill(crate::update::NOTICE, &["1.0.0", "0.1.0"]);
            mark_word(Mark::New);
            mark_word(Mark::Changed);
            lang::fill(NEW_DEFAULT, &["on"]);
            for g in ["unarmed", "pistol", "revolver", "SMG", "rifle", "repeater", "machine gun", "shotgun", "sniper rifle", "launcher", "thrown weapon", "melee weapon", "other weapon", "in a vehicle"] {
                tr(g);
            }
            settings::step(s::LANGUAGE, 1);
        }
        let missing = lang::MISSING.lock().unwrap().clone();
        let known = |t: &str| t == "vice city" || lang::CODES.contains(&t) || t.ends_with('%') || t.ends_with(" ms") || lang::LATER.contains(&t);
        assert!(missing.iter().all(|t| known(t)), "{:?}", missing.iter().filter(|t| !known(t)).collect::<Vec<_>>());
        // The chosen option reaches the triggers; Delete brings the default back.
        { let mut m = MENU.lock().unwrap(); m.page = Page::Part(18); m.sel = 0; }
        press(&[VK_RIGHT]);
        assert_eq!(settings::options().brake, 3);
        press(&[VK_DELETE]);
        assert_eq!(settings::options(), crate::trigger::Options::default());
        // The cars' and the motorcycles' own pages, and back by the way they were opened.
        for (main, page, inner) in [(3, 1, [(2, 17), (3, 18), (4, 19)]), (4, 2, [(2, 20), (3, 21), (4, 22)])] {
            { let mut m = MENU.lock().unwrap(); m.page = Page::Main; m.sel = main; }
            press(&[VK_RETURN]);
            for (sel, part) in inner {
                { let mut m = MENU.lock().unwrap(); assert_eq!(m.page, Page::Part(page)); m.sel = sel; }
                press(&[VK_RETURN]);
                { let m = MENU.lock().unwrap(); assert_eq!((m.page, m.sel), (Page::Part(part), 0)); }
                press(&[VK_BACK]);
                let m = MENU.lock().unwrap();
                assert_eq!((m.page, m.sel), (Page::Part(page), sel));
            }
            press(&[VK_BACK]);
            let m = MENU.lock().unwrap();
            assert_eq!((m.page, m.sel), (Page::Main, main));
        }
        // Back to the main page, where it was left; every page opens from there.
        { let mut m = MENU.lock().unwrap(); m.page = Page::Main; m.sel = 0; }
        for (at, row) in MAIN_ROWS.iter().enumerate().skip(1) {
            press(&[VK_DOWN, VK_RETURN]);
            assert_eq!(Row::Open(MENU.lock().unwrap().page), *row);
            press(&[VK_BACK]);
            let m = MENU.lock().unwrap();
            assert_eq!((m.page, m.sel), (Page::Main, at));
        }
        assert_eq!((MAIN_ROWS[2], PARTS[7].1[0]), (Row::Open(Page::Part(7)), Row::Choice(s::LIGHT_BAR)), "the light bar third, its switch first there");
        // The light bar's pages, and back by the way they were opened; the engine's speed off.
        settings::step(s::RPM_LIGHT, 1);
        { let mut m = MENU.lock().unwrap(); m.sel = 2; }
        press(&[VK_RETURN]);
        for (sel, part) in [(4, 8), (5, 9)] {
            { let mut m = MENU.lock().unwrap(); assert_eq!(m.page, Page::Part(7)); m.sel = sel; }
            press(&[VK_RETURN]);
            assert_eq!(MENU.lock().unwrap().page, Page::Part(part));
            press(&[VK_RIGHT]);
            assert_eq!((settings::pedal_light(), settings::rpm_light()), if part == 8 { (1, 0) } else { (0, 1) });
            assert_eq!(MENU.lock().unwrap().said, if part == 8 { "" } else { NOT_TOGETHER });
            press(&[VK_BACK]);
            let m = MENU.lock().unwrap();
            assert_eq!((m.page, m.sel), (Page::Part(7), sel));
        }
        settings::step(s::LIGHT_BAR, 1);
        let was = settings::value(s::RPM_LIGHT);
        press(&[VK_RETURN, VK_RIGHT]);
        { let m = MENU.lock().unwrap(); assert_eq!((m.said, m.said_of.as_slice(), settings::value(s::RPM_LIGHT)), (NEEDS, [s::LIGHT_BAR].as_slice(), was)); }
        settings::to_default(s::LIGHT_BAR);
        press(&[VK_BACK, VK_BACK]);
        settings::to_default(s::RPM_LIGHT);
        { let m = MENU.lock().unwrap(); assert_eq!((m.page, m.sel), (Page::Main, 2)); }
        // Every choice is on some page, once.
        let mut all: Vec<usize> = MAIN_ROWS.iter().chain(&MENU_ROWS).chain(PARTS.iter().flat_map(|p| p.1))
            .filter_map(|r| if let Row::Choice(i) = r { Some(*i) } else { None }).collect();
        all.sort();
        assert_eq!(all, (0..CHOICES.len()).collect::<Vec<_>>());
        // Those of the light bar's pages wait for the bar itself, and nothing else does.
        let bar: Vec<usize> = PARTS[7..=16].iter().chain(&PARTS[23..26]).flat_map(|p| p.1).filter_map(|r| if let Row::Choice(i) = r { Some(*i) } else { None }).collect();
        assert!((0..CHOICES.len()).all(|i| settings::on_the_bar(i) == (bar.contains(&i) && i != s::LIGHT_BAR)));
        press(&[VK_BACK]);
        assert_eq!(shot(), "");
    }

    /// A swipe is assigned whatever is pressed, on the pad or the keyboard.
    #[test]
    fn a_swipe_takes_what_is_pressed() {
        use crate::pad::{A, DOWN, L3, LEFT, R1, R3, RIGHT, UP, X};
        use crate::swipe::Dir;
        let api = crate::vh::fake::api();
        settings::reset();
        crate::swipe::forget_own();
        settings::to_default(s::LANGUAGE);
        let shot = |m: &mut Menu, name: &str| {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            draw(m, &api);
            let all = crate::vh::fake::DRAWN.lock().unwrap().join("\n");
            let _ = std::fs::write(format!("shot_swipe_{name}.txt"), &all);
            all
        };
        let mut m = Menu { open: true, page: Page::Part(27), ..CLOSED };
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        let of = |i: usize| settings::swipe_name(settings::swipe_of(i).unwrap());
        // Cross begins it, and is not it; then right is held and R1 pressed.
        m.pad(A, A, ms(0));
        assert_eq!((m.said, m.listen.is_some()), (PRESS_IT, true));
        let all = shot(&mut m, "waits");
        assert!(all.contains("Now press a button") && all.contains("\u{2026}") && all.contains("X: any button"), "{all}");
        for (at, held) in [(20, A), (40, 0), (60, 0), (80, RIGHT), (100, RIGHT), (120, RIGHT | R1), (140, RIGHT), (160, 0)] {
            assert!(m.listen.is_some(), "{at}");
            m.hear(held, ms(at));
        }
        assert_eq!((of(s::SWIPE_UP).as_str(), m.said, m.listen.is_none(), m.dirty), ("switch character", "", true, true));
        // What the menu does not offer is there by its name, and stays in the round.
        m.act(Do::Down);
        m.act(Do::Ok);
        for held in [0, R1, R1 | X, X, 0] {
            m.hear(held, ms(200));
        }
        assert_eq!(of(s::SWIPE_DOWN), "R1 + Square");
        assert!(shot(&mut m, "own").contains("< R1 + Square >"));
        m.act(Do::Right);
        assert_eq!(of(s::SWIPE_DOWN), "off");
        m.act(Do::Left);
        assert_eq!(settings::swipe(Dir::Down), Act::Pad { hold: R1, press: X });
        // At once; and one alone that the menu itself uses.
        m.act(Do::Ok);
        [0, L3 | R3, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!(of(s::SWIPE_DOWN), "Focus");
        m.act(Do::Ok);
        [0, UP, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!(of(s::SWIPE_DOWN), "D-pad up");
        // Too many of them, or nothing for five seconds: as it was.
        m.act(Do::Ok);
        [0, LEFT, LEFT | DOWN, 0x3FFF, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!((of(s::SWIPE_DOWN).as_str(), m.listen.is_none()), ("D-pad up", true));
        m.act(Do::Ok);
        m.hear(0, ms(100));
        m.hear(0, ms(4900));
        assert!(m.listen.is_some());
        m.hear(0, ms(6000));
        assert_eq!((of(s::SWIPE_DOWN).as_str(), m.listen.is_none(), m.said), ("D-pad up", true, ""));
        // Closed meanwhile: over.
        m.act(Do::Ok);
        m.close();
        assert!(m.listen.is_none());
        // Through the menu itself: a key, the menu's own too, told once; not a pad's button as a key.
        { let mut m = MENU.lock().unwrap(); (m.open, m.page, m.sel, m.said) = (true, Page::Part(27), 2, ""); }
        let press = |k: u32| { key(k, false, false); key(k, true, false); key(k, true, true) };
        press(VK_RETURN);
        press(0xC3);
        assert!(MENU.lock().unwrap().listen.is_some());
        press(0x42);
        assert_eq!((of(s::SWIPE_LEFT).as_str(), settings::swipe(Dir::Left)), ("key B", Act::Key(0x42)));
        press(VK_RETURN);
        press(0x72);
        assert_eq!(of(s::SWIPE_LEFT), "key F3");
        { let m = MENU.lock().unwrap(); assert!(m.open && m.listen.is_none()); }
        press(VK_DELETE);
        assert_eq!(of(s::SWIPE_LEFT), "off");
        // Berserk, which is not there: it is not offered, and where it was chosen before, that is said.
        crate::fire::tests::lent(None);
        key(VK_RIGHT, false, false);
        key(VK_RIGHT, true, true);
        assert_eq!(of(s::SWIPE_LEFT), "switch character");
        assert!(settings::set_swipe(s::SWIPE_LEFT, "Berserk: on/off"));
        assert_eq!(settings::swipe(Dir::Left), Act::Berserk);
        { let mut m = MENU.lock().unwrap(); assert!(shot(&mut m, "nobody").contains(crate::swipe::NO_BERSERK)); }
        settings::reset();
        crate::swipe::forget_own();
        let mut m = MENU.lock().unwrap();
        (m.open, m.page, m.sel, m.on, m.said, m.dirty) = (false, Page::Main, 0, None, "", false);
    }

    #[test]
    fn a_held_arrow_key_repeats_once() {
        let mut m = Menu { open: true, page: Page::Part(19), ..CLOSED };
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        m.key_repeat = Some((VK_DOWN, ms(400)));
        (0..40).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, 0, "not in the first 400 ms");
        (40..=60).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, 3, "at 400, 490 and 580 ms");
        (100..1000).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, m.rows().len() - 1, "it stops at the end");
        m.key_repeat = Some((VK_UP, ms(0)));
        m.held_key(ms(500), |_| false);
        assert_eq!((m.sel, m.key_repeat), (m.rows().len() - 1, None), "let go, told or not");
        // Right held on a page's row opens it, and does nothing to its first option.
        (m.page, m.sel) = (Page::Main, 5);
        m.pad(pad::RIGHT, pad::RIGHT, ms(0));
        let was = settings::value(s::BOAT_GAS);
        (1..100).for_each(|i| m.pad(0, pad::RIGHT, ms(i * 10)));
        assert_eq!((m.page, settings::value(s::BOAT_GAS)), (Page::Part(3), was));
    }

    /// R2 provides either the fuel pump vibration or its resistance, not both (0.1.111), and the
    /// kickdown tap cannot be enabled without the notch.
    #[test]
    fn what_does_not_go_together_and_what_does_nothing() {
        settings::reset();
        let row = |page: usize, i: usize| PARTS[page].1.iter().position(|r| *r == Row::Choice(i)).unwrap();
        let mut m = Menu { open: true, page: Page::Part(17), ..CLOSED };
        let of = |m: &Menu, i: usize| { let (_, value, _, changed) = m.label(Row::Choice(i)); (value, changed) };
        // No notch: its place and the tap are looked at only.
        for i in [s::LIMITER_AT, s::KICKDOWN] {
            m.sel = row(17, i);
            for what in [Do::Left, Do::Right, Do::Ok, Do::Default] {
                m.act(what);
                assert_eq!((settings::value(i), m.said, m.said_of.as_slice(), m.dirty), (CHOICES[i].default, NEEDS, [s::LIMITER].as_slice(), false));
            }
        }
        assert_eq!((of(&m, s::KICKDOWN), of(&m, s::LIMITER_AT)), (("off".into(), false), ("70%".into(), false)));
        m.act(Do::Down);
        assert_eq!((m.said, m.said_of.len()), ("", 0));
        // With the notch enabled, the resistance stays enabled and the kickdown tap can be selected.
        m.sel = row(17, s::LIMITER);
        m.act(Do::Right);
        assert_eq!((settings::value(s::GAS), settings::value(s::LIMITER), m.said, m.dirty), (2, 1, "", true));
        m.act(Do::Down);
        m.act(Do::Down);
        assert_eq!((m.sel, settings::needs(s::KICKDOWN)), (row(17, s::KICKDOWN), None));
        m.act(Do::Right);
        assert_eq!((settings::options().kickdown, of(&m, s::KICKDOWN)), (1, ("light".into(), true)));
        m.sel = row(17, s::LIMITER);
        m.act(Do::Left);
        assert_eq!(of(&m, s::KICKDOWN), ("off".into(), false), "it comes to that");
        m.act(Do::Right);
        assert_eq!(of(&m, s::KICKDOWN), ("light".into(), true), "kept for when there is a notch");
        // The pump's resistance on: the buzz goes, and is said to. Off again: it is back.
        let both = || [s::REFUEL, s::REFUEL_LEVER].map(settings::value);
        (m.page, m.sel) = (Page::Part(19), row(19, s::REFUEL_LEVER));
        m.act(Do::Right);
        assert_eq!((both(), m.said, m.said_of.clone()), ([0, 1], NOT_TOGETHER, vec![s::REFUEL]));
        m.act(Do::Right);
        assert_eq!((both(), m.said), ([0, 2], ""));
        m.act(Do::Left);
        m.act(Do::Left);
        assert_eq!((both(), m.said, m.said_of.clone()), ([1, 0], ON_AGAIN, vec![s::REFUEL]));
        // Left while on: it stays so.
        m.act(Do::Right);
        m.act(Do::Up);
        m.act(Do::Down);
        m.act(Do::Left);
        assert_eq!((both(), m.said), ([0, 0], ""), "what was turned off before is not brought back");
        // A default that is on turns the other off, one that is off gives it back.
        m.act(Do::Right);
        m.sel = row(19, s::REFUEL);
        m.act(Do::Default);
        assert_eq!((both(), m.said, m.said_of.clone()), ([1, 0], NOT_TOGETHER, vec![s::REFUEL_LEVER]));
        m.act(Do::Default);
        assert_eq!((both(), m.said), ([1, 0], "Back to the default."));
        m.sel = row(19, s::REFUEL_LEVER);
        m.act(Do::Right);
        m.act(Do::Default);
        assert_eq!((both(), m.said), ([1, 0], ON_AGAIN));
        // Another choice changed meanwhile: nothing comes back.
        m.act(Do::Right);
        m.act(Do::Up);
        m.act(Do::Up);
        m.act(Do::Right);
        m.act(Do::Down);
        m.act(Do::Down);
        m.act(Do::Left);
        assert_eq!(both(), [0, 0]);
        settings::reset();
    }

    /// As documented in the README, options that have no effect with the current values of the others are
    /// dimmed and indicate what they require. The light bar colours previously were not.
    #[test]
    fn a_colour_waits_for_its_effect() {
        let api = crate::vh::fake::api();
        settings::reset();
        { let mut m = MENU.lock().unwrap(); (m.open, m.said) = (true, ""); }
        // The row `i` of page `part`, looked at: what is drawn. Pressed: nothing changes, and why.
        let look = |part: usize, i: usize| {
            let sel = PARTS[part].1.iter().position(|r| *r == Row::Choice(i)).unwrap();
            { let mut m = MENU.lock().unwrap(); (m.page, m.sel, m.said) = (Page::Part(part), sel, ""); }
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            frame(&api);
            let drawn = crate::vh::fake::DRAWN.lock().unwrap().join("\n");
            let was = settings::value(i);
            MENU.lock().unwrap().act(Do::Right);
            let changed = settings::value(i) != was;
            settings::step(i, if changed { -1 } else { 0 });
            (drawn, changed)
        };
        let waits_for = |part, i, why: &str| {
            let (drawn, changed) = look(part, i);
            assert!(drawn.contains(why) && !changed, "{}: {drawn}", CHOICES[i].key);
            assert_eq!(MENU.lock().unwrap().said, NEEDS);
        };
        let works = |part, i| {
            let (drawn, changed) = look(part, i);
            assert!(!drawn.contains("Does nothing until") && changed, "{}: {drawn}", CHOICES[i].key);
        };
        // Guns as they are without the mod: the rest of their page waits.
        settings::step(s::GUNS, -1);
        for i in [s::WEAPON_STRENGTH, s::PULL, s::FIRE, s::EMPTY, s::AIM, s::GRENADE, s::STICKY, s::WHEEL] {
            waits_for(0, i, "Does nothing until a row above is set to: enhanced");
        }
        settings::to_default(s::GUNS);
        works(0, s::PULL);
        // By default: the pedals' blink off, no boat's nor aircraft's light, no default colour.
        for i in [s::LIGHT_GAS, s::LIGHT_BRAKE] {
            waits_for(8, i, "Does nothing until this is on: Full gas or brake: light bar blinks");
        }
        for i in [s::THROTTLE_R2, s::THROTTLE_L2] {
            waits_for(15, i, "Does nothing until a row above is set to: throttle");
        }
        waits_for(15, s::BEACON, "Does nothing until a row above is set to: beacon");
        waits_for(14, s::STORM_DARK, "Does nothing until this is on: Default colour");
        // The character's colour in place of the default one: a storm darkens that too. It needs
        // one of the two.
        settings::step(s::STAYS, 1);
        works(14, s::STORM_DARK);
        works(23, s::STAYS);
        for i in [s::JASON, s::LUCIA] {
            while usize::from(settings::value(i)) != CHOICES[i].choices.len() - 1 {
                settings::step(i, 1);
            }
        }
        waits_for(23, s::STAYS, "Does nothing until this is on: Switch to Jason: colour");
        settings::to_default(s::JASON);
        works(23, s::STAYS);
        [s::JASON, s::LUCIA, s::STAYS, s::STORM_DARK].iter().for_each(|&i| { settings::to_default(i); });
        for i in [s::SHIFT_BLINK, s::LIGHT_SHIFT, s::LIGHT_LOW, s::LIGHT_MIDDLE, s::LIGHT_HIGH] {
            works(9, i);
        }
        for (part, i) in [(10, s::POLICE_FIRST), (11, s::WEAK_COLOUR), (12, s::TORCH_COLOUR), (16, s::WATER_COLOUR), (16, s::WATER_BOAT), (7, s::LIGHT_LEVEL), (13, s::PLACE_1)] {
            if i != s::PLACE_1 { works(part, i) } else { assert_eq!(settings::needs(i), None) }
        }
        // The colour chosen is still to be seen; a switch says off, as it is.
        let of = |i: usize| { let m = MENU.lock().unwrap(); let (_, value, _, changed) = m.label(Row::Choice(i)); (value, changed) };
        assert_eq!((of(s::LIGHT_GAS), of(s::STORM_DARK)), (("red".into(), false), ("off".into(), false)));
        // The one half of the engine's speed: the other's rows wait, by what is to be chosen.
        settings::step(s::RPM_LIGHT, -1);
        for i in [s::SHIFT_BLINK, s::LIGHT_SHIFT] {
            waits_for(9, i, "Does nothing until a row above is set to: shift light");
        }
        works(9, s::LIGHT_LOW);
        settings::step(s::RPM_LIGHT, -1);
        works(9, s::LIGHT_SHIFT);
        for i in [s::LIGHT_LOW, s::LOW_LEVEL, s::LIGHT_MIDDLE, s::LIGHT_HIGH] {
            waits_for(9, i, "Does nothing until a row above is set to: colours");
        }
        // They are a boat's too, where it goes by its engine or its speed.
        settings::step(s::BOAT_LIGHT, 2);
        works(9, s::LIGHT_LOW);
        settings::step(s::BOAT_LIGHT, 1);
        waits_for(9, s::LIGHT_LOW, "colours");
        works(15, s::THROTTLE_L2);
        settings::step(s::HELI_LIGHT, -1);
        works(15, s::BEACON);
        // A default colour, or the water's at the surface: there is something for a storm to take.
        settings::step(s::WATER_SWIM, 1);
        works(14, s::STORM_DARK);
        settings::step(s::WATER_SWIM, 1);
        settings::step(s::LIGHT_BASE, 1);
        works(14, s::STORM_DARK);
        // The bar not on: all of them wait for that, whatever else is chosen.
        settings::step(s::LIGHT_BAR, 1);
        for (part, i) in [(7, s::LIGHT_BASE), (7, s::LIGHT_LEVEL), (8, s::PEDAL_LIGHT), (8, s::LIGHT_GAS), (9, s::RPM_LIGHT), (9, s::LIGHT_LOW), (10, s::STARS), (11, s::DEATH), (13, s::PLACE_1), (14, s::BOLT), (15, s::BEACON), (16, s::WATER_LIGHT)] {
            waits_for(part, i, "Does nothing until this is on: Light bar");
        }
        settings::reset();
        let mut m = MENU.lock().unwrap();
        (m.open, m.page, m.sel, m.on, m.said, m.dirty) = (false, Page::Main, 0, None, "", false);
    }

    /// A key or a combination that is off: said in the menu's language, and left out of the notice.
    #[test]
    fn off_opens_nothing() {
        let was = (inputs::key().0, inputs::pad().0);
        settings::reset();
        let all = || { let m = MENU.lock().unwrap(); (opened_by(), m.label(Row::Key).1, m.label(Row::Pad).1) };
        assert_eq!(all(), ("Menu: F3 or R1 + Down".into(), "F3 (default)".into(), "R1 + Down (default)".into()));
        inputs::set_pad("off");
        assert_eq!((all().0, all().2), ("Menu: F3".into(), "off".into()));
        settings::step(s::LANGUAGE, 7);
        assert_eq!((lang::CODES[7], all().0, all().2), ("pl", "Menu: F3".into(), "wył.".into()));
        inputs::set_key("off");
        assert_eq!((all().0, all().1), (String::new(), "wył.".into()));
        inputs::set_pad("L1 + Left");
        assert_eq!(all().0, "Menu: L1 + Left");
        settings::reset();
        inputs::set_key(&was.0);
        inputs::set_pad(&was.1);
    }

    /// The menu is left open while the player is driving: changes are still written to the ini.
    #[test]
    fn a_change_is_saved_with_the_menu_open() {
        let api = crate::vh::fake::api();
        settings::reset();
        { let mut m = MENU.lock().unwrap(); m.act(Do::Toggle); m.page = Page::Part(18); m.sel = 0; }
        frame(&api);
        { let mut m = MENU.lock().unwrap(); assert!(m.open && !m.dirty && m.dirty_at.is_none()); m.act(Do::Right); }
        frame(&api);
        let at = { let m = MENU.lock().unwrap(); assert!(m.dirty); m.dirty_at.unwrap() };
        frame(&api);
        { let mut m = MENU.lock().unwrap(); assert_eq!((m.dirty, m.dirty_at), (true, Some(at)), "not at once"); m.dirty_at = at.checked_sub(KEPT); }
        frame(&api);
        { let m = MENU.lock().unwrap(); assert_eq!((m.open, m.dirty, m.dirty_at), (true, false, None)); }
        settings::reset();
        let mut m = MENU.lock().unwrap();
        m.act(Do::Toggle);
        (m.page, m.sel, m.on) = (Page::Main, 0, None);
    }

    #[test]
    fn the_order_is_saved_as_a_whole_when_it_is_confirmed() {
        let api = crate::vh::fake::api();
        // What is drawn, also for the pictures.
        let shot = |m: &mut Menu, name: &str| {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            draw(m, &api);
            let all = crate::vh::fake::DRAWN.lock().unwrap().join("\n");
            let _ = std::fs::write(format!("shot_order_{name}.txt"), &all);
            all
        };
        settings::reset();
        settings::step(s::LANGUAGE, 1);
        let mut m = Menu { open: true, page: Page::Part(13), ..CLOSED };
        let first = settings::order(s::BY_LIGHT);
        assert_eq!(first, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let but = |of: &[(usize, u8)]| {
            let mut order = first;
            of.iter().for_each(|&(n, v)| order[n] = v);
            order
        };
        let all = shot(&mut m, "as_it_is");
        assert!(all.contains("Enter / X: save") && !all.contains(NOT_YET), "{all}");
        // Any effect in any place, by any number of steps; cycling back to the existing value leaves nothing to save.
        (0..4).for_each(|_| m.act(Do::Right));
        assert_eq!((m.draft, m.said, settings::order(s::BY_LIGHT)), (Some(but(&[(0, 4)])), "", first));
        (0..9).for_each(|_| m.act(Do::Right));
        assert_eq!(m.draft, None);
        (0..9).for_each(|_| m.act(Do::Left));
        assert_eq!(m.draft, Some(but(&[(0, 4)])));
        // On another row it stays.
        m.act(Do::Down);
        m.act(Do::Left);
        m.act(Do::Left);
        assert_eq!((m.sel, m.draft), (1, Some(but(&[(0, 4), (1, 12)]))));
        let all = shot(&mut m, "not_yet");
        assert!(all.contains(NOT_YET) && all.matches("relationship").count() == 2, "{all}");
        // Two of the same, twice: said where the first are, not saved, and still there to be put right.
        m.act(Do::Ok);
        assert_eq!((m.said, &m.said_of[..]), (TWICE, &[s::PLACE_1, s::PLACE_5][..]));
        assert_eq!((m.draft, settings::order(s::BY_LIGHT)), (Some(but(&[(0, 4), (1, 12)])), first));
        let all = shot(&mut m, "twice");
        assert!(all.contains("1st place, 5th place") && all.contains("dying"), "{all}");
        m.act(Do::Default);
        assert_eq!((m.said, m.draft), ("", Some(but(&[(0, 4)]))), "that row's default");
        // Down to the fifth, which gets what the first had.
        (0..3).for_each(|_| m.act(Do::Down));
        (0..4).for_each(|_| m.act(Do::Left));
        m.act(Do::Ok);
        let saved = but(&[(0, 4), (4, 0)]);
        assert_eq!((m.sel, m.said, m.draft, settings::order(s::BY_LIGHT)), (4, SAVED, None, saved));
        assert!(shot(&mut m, "saved").contains(SAVED));
        // Left, or the menu closed: as it was.
        for (what, page) in [(Do::Back, Page::Part(7)), (Do::Toggle, Page::Part(13))] {
            m.page = Page::Part(13);
            m.act(Do::Right);
            assert!(m.draft.is_some());
            m.act(what);
            assert_eq!((m.page, m.draft, settings::order(s::BY_LIGHT)), (page, None, saved));
        }
        // All of them the same: as many places named as there is room for.
        settings::reset();
        (m.open, m.page, m.sel, m.draft) = (true, Page::Part(13), 12, Some([7; 13]));
        m.act(Do::Ok);
        assert_eq!((m.said, m.said_of.len()), (TWICE, 4));
        shot(&mut m, "all_the_same");
        // The last three places are the same. The missing effects are reported meanwhile, and filled in by
        // confirming again, but not after any other action.
        let three = but(&[(11, 10), (12, 10)]);
        (m.sel, m.draft, m.said) = (12, Some(three), "");
        let all = shot(&mut m, "three_yet");
        assert!(all.contains("Missing: lightning, flashlight"), "{all}");
        m.act(Do::Ok);
        let all = shot(&mut m, "three");
        assert!(all.contains("11th place, 12th place, 13th") && all.contains("lightning, flashlight"), "{all}");
        m.act(Do::Up);
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft), (TWICE, Some(three)), "said anew first");
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft, settings::order(s::BY_LIGHT)), (PUT_IN, None, but(&[(10, 11), (11, 10)])));
        assert!(shot(&mut m, "put_in").contains("11th place, 13th place"));
        // The haptics' order the same way, on a page of its own; it waits for them to be on.
        let felt = settings::order(s::BY_FEEL);
        (m.page, m.sel) = (Page::Part(29), 0);
        m.act(Do::Right);
        assert_eq!((m.said, &m.said_of[..], m.draft), (NEEDS, &[s::HAPTICS][..], None));
        settings::step(s::HAPTICS, 1);
        m.act(Do::Left);
        let all = shot(&mut m, "of_the_haptics");
        assert!(all.contains("HAPTIC FEEDBACK: HAPTIC PRIORITY") && all.contains("Missing: explosions and crashes") && all.matches("rain and snow").count() == 1, "{all}");
        m.act(Do::Ok);
        assert_eq!((m.said, &m.said_of[..]), (TWICE, &[s::FELT_1, s::FELT_9][..]));
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft, &m.said_of[..], settings::haptics_order()), (PUT_IN, None, &[s::FELT_9][..], Some([8, 1, 2, 3, 4, 5, 6, 7, 0])));
        m.act(Do::Back);
        assert_eq!((m.page, settings::order(s::BY_FEEL) != felt, settings::order(s::BY_LIGHT)), (Page::Part(28), true, but(&[(10, 11), (11, 10)])));
        settings::reset();
    }

    #[test]
    fn new_and_changed_are_marked_until_looked_at() {
        let api = crate::vh::fake::api();
        let shot = || {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            frame(&api);
            crate::vh::fake::DRAWN.lock().unwrap().join("\n")
        };
        let press = |keys: &[u32]| keys.iter().for_each(|&k| { key(k, false, false); key(k, true, true) });
        let at = |page: Page, sel: usize, top: usize| {
            let mut m = MENU.lock().unwrap();
            (m.page, m.sel, m.top, m.said) = (page, sel, top, "");
        };
        let afresh = |text: Option<&str>| {
            settings::as_if_loaded(text);
            let mut m = MENU.lock().unwrap();
            (m.on, m.noted, m.opened, m.page, m.sel, m.main_sel, m.top) = (None, [false; CHOICES.len()], [false; PARTS.len() + 1], Page::Main, 0, 0, 0);
        };
        // The selected one has been selected for a second.
        let read = || {
            let mut m = MENU.lock().unwrap();
            let on = m.on.as_mut().unwrap();
            on.1 = on.1.checked_sub(READ).unwrap();
        };
        let marks = |rows: &[Row]| {
            let m = MENU.lock().unwrap();
            rows.iter().map(|&r| m.mark(r)).collect::<Vec<_>>()
        };
        let (new, changed) = (Some(Mark::New), Some(Mark::Changed));
        let row_of = |page: usize, i: usize| PARTS[page].1.iter().position(|r| *r == Row::Choice(i)).unwrap();
        settings::to_default(s::LANGUAGE);
        press(&[0x72]);
        // A first start: nothing is marked.
        afresh(None);
        assert_eq!(marks(&MAIN_ROWS), [None; 13]);
        let all = shot();
        assert!(!all.contains(" NEW") && !all.contains(" CHANGED"), "{all}");
        // From 0.2.4: the pages with something new, and the new and changed options.
        afresh(Some("throttle = off\r\n"));
        assert_eq!(marks(&MAIN_ROWS), [None, new, new, new, new, new, new, changed, None, new, new, new, new]);
        assert_eq!(marks(PARTS[3].1), [new, changed, changed, new, new]);
        assert_eq!(marks(&MENU_ROWS).into_iter().flatten().collect::<Vec<_>>(), [Mark::Changed, Mark::New], "its place, and the update check");
        assert_eq!(shot().matches(" 0 NEW\n").count(), 6, "Weapons, Light bar, Cars, Motorcycles, Boats, Planes and the parachute");
        assert!(shot().contains("More options below: 5") && shot().contains("New options below: 4"), "holding hands, the touchpad, the haptics and the menu settings");
        at(Page::Main, 12, 5);
        assert!(shot().contains("More options above") && shot().contains("New options above: 4"), "the weapons, the light bar, the cars and the motorcycles");
        at(Page::Main, 0, 0);
        at(Page::Part(1), 0, 0);
        let all = shot();
        assert!(all.lines().any(|l| l.ends_with(" CHANGED")) && !all.contains("New default"), "{all}");
        // Opened from the main page: the page's mark goes; its first option is
        // selected and keeps its own meanwhile, and its help tells the new default.
        at(Page::Main, 5, 0);
        press(&[VK_RETURN]);
        assert_eq!(MENU.lock().unwrap().page, Page::Part(3));
        // Past the page's switch, to the first changed one.
        press(&[VK_DOWN]);
        let all = shot();
        assert!(all.contains("New default: light, from half") && all.lines().filter(|l| l.ends_with(" NEW")).count() == 3, "{all}");
        assert!(all.lines().any(|l| l.ends_with(" CHANGED")), "{all}");
        assert_eq!(marks(PARTS[3].1), [new, changed, changed, new, new]);
        press(&[VK_DOWN, VK_DOWN]);
        assert_eq!(marks(PARTS[3].1), [new, changed, changed, new, new], "only passed by");
        press(&[VK_UP, VK_UP]);
        read();
        press(&[VK_DOWN]);
        assert_eq!(marks(PARTS[3].1), [new, None, changed, new, new], "looked at and left");
        read();
        press(&[VK_DOWN]);
        assert!(shot().lines().any(|l| l.ends_with(" NEW")), "selected: still there to be read");
        read();
        assert!(!shot().contains("New default"), "not on a new option");
        press(&[VK_UP, VK_UP]);
        assert_eq!(marks(PARTS[3].1), [new, None, None, None, new]);
        assert!(shot().contains("New default: light, from half"), "still, as long as the game runs");
        press(&[VK_BACK]);
        assert_eq!(marks(&MAIN_ROWS), [None, new, new, new, new, None, new, changed, None, new, new, new, new]);
        // Saved and loaded again: what was seen stays seen.
        assert!(MENU.lock().unwrap().dirty);
        settings::as_if_saved_and_loaded();
        for i in [s::BOAT_GAS, s::KAYAK] {
            assert_eq!(settings::mark(i), None);
        }
        for i in [s::GAS, s::REV_LIMIT, s::BIKE_REV_LIMIT, s::PEDAL_LIGHT, s::CHECK_UPDATES] {
            assert!(settings::mark(i).is_some());
        }
        // Changed at once: seen without the wait, also as the menu closes.
        afresh(Some("throttle = off\r\n"));
        assert_eq!((marks(PARTS[7].1), marks(&MAIN_ROWS)[2]), (vec![new; 14], new), "the light bar's pages, and their page");
        at(Page::Main, 2, 0);
        press(&[VK_RETURN]);
        assert_eq!((marks(PARTS[7].1), marks(&MAIN_ROWS)[2]), (vec![new; 14], None));
        at(Page::Part(8), 0, 0);
        press(&[VK_RIGHT]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), new);
        press(&[0x72]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), None);
        settings::to_default(s::PEDAL_LIGHT);
        press(&[0x72]);
        // Another start: the page with something left is marked again.
        afresh(Some(&format!("version = {}\r\nunseen = throttle\r\n", env!("CARGO_PKG_VERSION"))));
        assert_eq!(marks(&MAIN_ROWS), [None, None, None, changed, None, None, None, None, None, None, None, None, None]);
        // Every language, for the shots: the marks, and the new default's line.
        for lang in 0..lang::CODES.len() {
            for (page, sel, top) in [(Page::Main, 0, 0), (Page::Main, 12, 5), (Page::Part(28), 0, 0), (Page::Part(1), 0, 0), (Page::Part(19), 3, 0), (Page::Part(2), 0, 0), (Page::Menu, 0, 0), (Page::Part(17), row_of(17, s::GAS), 0), (Page::Part(3), 0, 0)] {
                afresh(Some("throttle = off\r\n"));
                at(page, sel, top);
                let all = shot();
                let gas = (page, sel) == (Page::Part(17), row_of(17, s::GAS));
                let help = lang::fill(NEW_DEFAULT, &[&shown(s::GAS, CHOICES[s::GAS].default)]);
                let tagged = all.contains(mark_word(Mark::New)) || all.contains(mark_word(Mark::Changed));
                assert!(if gas { all.contains(&help) } else { tagged }, "{lang} {page:?}: {all}");
                let _ = std::fs::write(format!("shot_marks_{lang}_{page:?}_{sel}.txt"), &all);
            }
            settings::step(s::LANGUAGE, 1);
        }
        settings::to_default(s::LANGUAGE);
        afresh(None);
        press(&[VK_BACK]);
        assert_eq!(shot(), "");
    }

    /// What the haptics may say of themselves (haptics.rs).
    const NOTES: [&str; 5] = [
        "Playing.",
        "No sound output of the controller found. It needs the USB cable.",
        "Your launcher plays the haptics itself: this mod stays silent.",
        "The controller has two channels in Windows: set it to four (quadraphonic).",
        "The controller's volume in Windows is low: turn it up for stronger haptics.",
    ];
    /// What they say in these tests.
    pub(super) static NOTE: Mutex<Option<&str>> = Mutex::new(None);

    #[test]
    fn the_haptics_switch_tells_how_they_are_doing() {
        let api = crate::vh::fake::api();
        // What is drawn, also for the pictures.
        let shot = |m: &mut Menu, name: &str| {
            crate::vh::fake::DRAWN.lock().unwrap().clear();
            draw(m, &api);
            let all = crate::vh::fake::DRAWN.lock().unwrap().join("\n");
            let _ = std::fs::write(format!("shot_haptics_{name}.txt"), &all);
            all
        };
        settings::reset();
        let mut m = Menu { open: true, page: Page::Part(28), ..CLOSED };
        // Off, as at first: nothing is told, and there is no strength to choose.
        *NOTE.lock().unwrap() = Some(NOTES[0]);
        let all = shot(&mut m, "off");
        assert!(all.contains("HAPTIC FEEDBACK") && all.contains("< launcher's (default) >") && !all.contains(NOTES[0]), "{all}");
        m.act(Do::Down);
        m.act(Do::Right);
        assert_eq!((m.said, &m.said_of[..], settings::haptics_strength()), (NEEDS, &[s::HAPTICS][..], 1.0));
        shot(&mut m, "needs");
        // On: all of the line, and not too small to be read.
        m.act(Do::Up);
        m.act(Do::Ok);
        for (n, note) in NOTES.into_iter().enumerate() {
            *NOTE.lock().unwrap() = Some(note);
            let all = shot(&mut m, &n.to_string());
            let size = all.lines().find_map(|l| l.strip_suffix(note)).and_then(|l| l.split(' ').nth(4)).and_then(|s| s.parse::<f32>().ok());
            assert!(size.is_some_and(|size| size > MARK_LEAST), "{note}: {size:?}");
        }
        // On the switch only.
        m.act(Do::Down);
        m.act(Do::Right);
        let all = shot(&mut m, "strength");
        assert!(all.contains("< 105% >") && !all.contains(NOTES[4]), "{all}");
        assert_eq!((settings::haptics(), settings::haptics_strength()), (true, 1.05));
        *NOTE.lock().unwrap() = None;
        settings::reset();
    }
}
