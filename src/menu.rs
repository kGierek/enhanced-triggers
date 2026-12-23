//! The menu: drawn on ViceHook's overlay, worked with the keyboard or a pad.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow, GetWindowThreadProcessId};

use crate::lang::{self, tr};
use crate::settings::{self, CHOICES, Mark};
use crate::vh::Api;
use crate::Problem;
use crate::{inputs, pad, settings as s};

/// Said when turning one refuelling effect on turned the other off.
const ONE_AT_THE_PUMP: &str = "R2 plays one refuelling effect at a time: the other one is off now.";
/// The same of the light bar's two.
const ONE_ON_THE_BAR: &str = "The light bar shows one effect at a time: the other one is off now.";
/// An effect of the light bar was changed while the bar is not on.
const PUT_HERE: &str = "Enter or X: puts it here. The two change places.";
const NOT_LIT: &str = "The light bar is not on: turn it on at the top of its page.";
/// Under the help of a choice marked as changed, while it is looked at.
const NEW_DEFAULT: &str = "New default: {}";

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
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Choice(usize),
    Key,
    Pad,
    Open(Page),
    Reset,
}

impl Page {
    /// The page it is opened from.
    fn up(self) -> Page {
        match self {
            Page::Part(8..) => Page::Part(7),
            _ => Page::Main,
        }
    }
}

/// The main page: one choice that applies to everything, then the other pages. The light bar page comes
/// directly after the weapons page, where it is visible without scrolling.
const MAIN_ROWS: [Row; 10] =
    [Row::Choice(s::STYLE), Row::Open(Page::Part(0)), Row::Open(Page::Part(7)), Row::Open(Page::Part(1)), Row::Open(Page::Part(2)), Row::Open(Page::Part(3)), Row::Open(Page::Part(4)), Row::Open(Page::Part(5)), Row::Open(Page::Part(6)), Row::Open(Page::Menu)];
/// A page each, by its name.
const PARTS: [(&str, &[Row]); 17] = [
    ("Weapons", &[
        Row::Choice(s::WEAPON_STRENGTH),
        Row::Choice(s::PULL),
        Row::Choice(s::FIRE),
        Row::Choice(s::EMPTY),
        Row::Choice(s::AIM),
        Row::Choice(s::GRENADE),
        Row::Choice(s::STICKY),
        Row::Choice(s::WHEEL),
    ]),
    // The speed limiter first: it matters most to whoever drives with it.
    ("Cars", &[
        Row::Choice(s::CAR_STRENGTH),
        Row::Choice(s::LIMITER),
        Row::Choice(s::LIMITER_AT),
        Row::Choice(s::KICKDOWN),
        Row::Choice(s::REVERSE_NOTCH),
        Row::Choice(s::REVERSE_NOTCH_AT),
        Row::Choice(s::START_CAR),
        Row::Choice(s::GAS),
        Row::Choice(s::SLOW_GAS),
        Row::Choice(s::BRAKE),
        Row::Choice(s::BRAKE_FROM),
        Row::Choice(s::BUZZ),
        Row::Choice(s::ABS),
        Row::Choice(s::REVERSE),
        Row::Choice(s::HEAVY_BRAKE),
        Row::Choice(s::GEAR_SHIFT),
        Row::Choice(s::GEAR_BRAKE),
        Row::Choice(s::REFUEL),
        Row::Choice(s::REFUEL_LEVER),
        Row::Choice(s::BURNOUT),
        Row::Choice(s::AIR_FREE),
        Row::Choice(s::LANDING),
        Row::Choice(s::COUGH),
        Row::Choice(s::LIMIT),
        Row::Choice(s::REV_LIMIT),
    ]),
    ("Motorcycles and bicycles", &[
        Row::Choice(s::BIKE_STRENGTH),
        Row::Choice(s::BIKE_LIMITER),
        Row::Choice(s::BIKE_LIMITER_AT),
        Row::Choice(s::BIKE_KICKDOWN),
        Row::Choice(s::START_BIKE),
        Row::Choice(s::GRIP),
        Row::Choice(s::BIKE_BRAKE),
        Row::Choice(s::BIKE_BUZZ),
        Row::Choice(s::PEDALS),
        Row::Choice(s::BIKE_REV_LIMIT),
        Row::Choice(s::BIKE_GEAR_SHIFT),
        Row::Choice(s::BIKE_GEAR_BRAKE),
    ]),
    ("Boats", &[Row::Choice(s::BOAT_GAS), Row::Choice(s::BOAT_ENGINE), Row::Choice(s::PADDLE)]),
    ("Planes and helicopters", &[Row::Choice(s::AIR_START), Row::Choice(s::LEVERS), Row::Choice(s::PLANE_ENGINE), Row::Choice(s::HELI_UP), Row::Choice(s::HELI_DOWN)]),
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
        Row::Open(Page::Part(12)),
        Row::Open(Page::Part(16)),
        Row::Open(Page::Part(14)),
    ]),
    // The light bar's pages (see [`Page::up`]).
    ("Full gas or brake", &[Row::Choice(s::PEDAL_LIGHT), Row::Choice(s::LIGHT_GAS), Row::Choice(s::LIGHT_BRAKE)]),
    ("Engine speed", &[Row::Choice(s::RPM_LIGHT), Row::Choice(s::SHIFT_BLINK), Row::Choice(s::LIGHT_SHIFT), Row::Choice(s::LIGHT_LOW), Row::Choice(s::LIGHT_MIDDLE), Row::Choice(s::LIGHT_HIGH)]),
    ("Police chase", &[Row::Choice(s::POLICE_LIGHT), Row::Choice(s::POLICE_FIRST), Row::Choice(s::POLICE_SECOND), Row::Choice(s::STARS)]),
    ("Health", &[Row::Choice(s::WEAK_LIGHT), Row::Choice(s::WEAK_COLOUR), Row::Choice(s::HEALED), Row::Choice(s::ADRENALINE), Row::Choice(s::DEATH)]),
    ("Flashlight", &[Row::Choice(s::TORCH_LIGHT), Row::Choice(s::TORCH_COLOUR)]),
    ("Priority", &[Row::Choice(s::PLACE_1), Row::Choice(s::PLACE_2), Row::Choice(s::PLACE_3), Row::Choice(s::PLACE_4), Row::Choice(s::PLACE_5), Row::Choice(s::PLACE_6)]),
    ("Weather", &[Row::Choice(s::BOLT), Row::Choice(s::STORM_DARK)]),
    ("Boats, planes, helicopters", &[Row::Choice(s::BOAT_LIGHT), Row::Choice(s::PLANE_LIGHT), Row::Choice(s::HELI_LIGHT), Row::Choice(s::THROTTLE_R2), Row::Choice(s::THROTTLE_L2), Row::Choice(s::BEACON)]),
    ("Underwater", &[Row::Choice(s::WATER_LIGHT), Row::Choice(s::WATER_COLOUR), Row::Choice(s::WATER_SWIM), Row::Choice(s::WATER_BOAT)]),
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

const ROW: f32 = 0.030;
/// A row's mark (new, changed): its size beside the row's, and the room before it,
/// in the row's text size.
const MARK: f32 = 0.7;
const MARK_GAP: f32 = 0.45;
/// The smallest a mark is written, in the menu's units.
const MARK_LEAST: f32 = 0.0115;
/// A marked choice selected this long was looked at; less is only passed by.
const READ: Duration = Duration::from_millis(1000);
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

struct Menu {
    open: bool,
    page: Page,
    sel: usize,
    /// Where the main page was left.
    main_sel: usize,
    top: usize,
    dirty: bool,
    problem: Option<Problem>,
    /// Said under the list until the next press.
    said: &'static str,
    /// Reset was pressed once: the next press does it.
    sure: bool,
    /// The light bar's order: the effect looked at for a place, not put there yet.
    pick: Option<(usize, u8)>,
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
}

static MENU: Mutex<Menu> = Mutex::new(Menu {
    open: false,
    page: Page::Main,
    sel: 0,
    main_sel: 0,
    top: 0,
    dirty: false,
    problem: None,
    said: "",
    sure: false,
    pick: None,
    repeat: None,
    key_repeat: None,
    on: None,
    noted: [false; CHOICES.len()],
    opened: [false; PARTS.len() + 1],
});

impl Menu {
    fn rows(&self) -> Vec<Row> {
        match self.page {
            Page::Main => MAIN_ROWS.to_vec(),
            Page::Part(i) => PARTS[i].1.to_vec(),
            Page::Menu => MENU_ROWS.to_vec(),
        }
    }

    fn go(&mut self, page: Page) {
        let from = std::mem::replace(&mut self.page, page);
        if from == Page::Main {
            self.main_sel = self.sel;
        }
        match page {
            Page::Part(i) => self.opened[i] = true,
            Page::Menu => self.opened[PARTS.len()] = true,
            Page::Main => {}
        }
        self.top = 0;
        // Still held from opening it: not a press on the new page's first row.
        (self.repeat, self.key_repeat) = (None, None);
        self.sel = match page {
            Page::Main => self.main_sel,
            // Back on a page of pages: where it was left.
            _ => self.rows().iter().position(|&r| r == Row::Open(from)).unwrap_or(0),
        };
    }

    fn close(&mut self) {
        self.open = false;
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
        self.said = "";
        let sure = std::mem::take(&mut self.sure);
        let pick = self.pick.take();
        let rows = self.rows();
        self.sel = self.sel.min(rows.len() - 1);
        let by = if what == Do::Left { -1 } else { 1 };
        match what {
            Do::Up => self.sel = (self.sel + rows.len() - 1) % rows.len(),
            Do::Down => self.sel = (self.sel + 1) % rows.len(),
            Do::Back if self.page == Page::Main => self.close(),
            Do::Back => self.go(self.page.up()),
            Do::Default => {
                let (changed, off) = match rows[self.sel] {
                    Row::Choice(i) => settings::to_default(i),
                    Row::Key => (inputs::set_key(inputs::defaults().0), false),
                    Row::Pad => (inputs::set_pad(inputs::defaults().1), false),
                    _ => return,
                };
                self.dirty |= changed;
                self.touched();
                self.said = if off { one_of_two(rows[self.sel]) } else { "Back to the default." };
            }
            Do::Left | Do::Right | Do::Ok => match rows[self.sel] {
                // Only looked at until it is confirmed: each step would move another effect.
                Row::Choice(i) if settings::is_place(i) => {
                    let here = settings::value(i);
                    let seen = pick.filter(|p| p.0 == i).map_or(here, |p| p.1);
                    if what != Do::Ok {
                        let v = (i32::from(seen) + by).rem_euclid(CHOICES[i].choices.len() as i32) as u8;
                        self.pick = Some((i, v)).filter(|_| v != here);
                        self.said = if v != here { PUT_HERE } else { "" };
                    } else if seen != here {
                        settings::put(i, seen);
                        self.said = if settings::value(s::LIGHT_BAR) != 0 { NOT_LIT } else { "" };
                        self.dirty = true;
                        self.touched();
                    }
                }
                Row::Choice(i) => {
                    if settings::step(i, by) {
                        self.said = one_of_two(rows[self.sel]);
                    }
                    let light = i == s::LIGHT_BASE || i == s::LIGHT_LEVEL || matches!(self.page, Page::Part(8..));
                    if light && settings::value(s::LIGHT_BAR) != 0 {
                        self.said = NOT_LIT;
                    }
                    self.dirty = true;
                    self.touched();
                }
                Row::Key | Row::Pad => {
                    if rows[self.sel] == Row::Key { inputs::step_key(by) } else { inputs::step_pad(by) }
                    self.dirty = true;
                }
                Row::Open(page) if what != Do::Left => self.go(page),
                Row::Reset if what == Do::Ok => {
                    if sure {
                        settings::reset();
                        self.dirty = true;
                        self.said = "Everything is as on the first start.";
                    } else {
                        self.sure = true;
                        self.said = "Press again to reset all settings of this mod.";
                    }
                }
                _ => {}
            },
            Do::Toggle => {}
        }
        self.land(Instant::now());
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
            Row::Open(Page::Part(i)) if !self.opened[i] => PARTS[i].1,
            Row::Open(Page::Menu) if !self.opened[PARTS.len()] => &MENU_ROWS,
            _ => return None,
        };
        let marks = rows.iter().filter_map(|&r| if let Row::Choice(_) | Row::Open(_) = r { self.mark(r) } else { None });
        marks.min_by_key(|&m| m != Mark::New)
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
        let last = self.rows().len() - 1;
        if !((what == Do::Up && self.sel == 0) || (what == Do::Down && self.sel >= last)) {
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
                if let Some((_, v)) = self.pick.filter(|p| p.0 == i) {
                    return all(c.label, shown(i, v), c.help, true);
                }
                let v = settings::value(i);
                all(c.label, marked(shown(i, v), v != c.default), c.help, v != c.default)
            }
            Row::Key => {
                let now = inputs::key().0;
                let changed = now != inputs::defaults().0;
                all("Menu key", marked(now, changed), "Any other key: in EnhancedTriggers.ini.", changed)
            }
            Row::Pad => {
                let now = inputs::pad().0;
                let changed = now != inputs::defaults().1;
                all("Menu on the pad", marked(now, changed), "Hold, then press. Others: in EnhancedTriggers.ini.", changed)
            }
            Row::Open(Page::Menu) => all("Menu settings", ">".into(), "Colours, language, size, place, keys, reset.", false),
            Row::Reset => all("Reset everything", "Enter".into(), "All settings of this mod back to their defaults.", false),
            Row::Open(Page::Part(i)) => all(PARTS[i].0, ">".into(), "Opens this page. Every effect can be switched off.", false),
            Row::Open(Page::Main) => Default::default(),
        }
    }
}

/// Said when the choice of `row` turned the other of its two off.
fn one_of_two(row: Row) -> &'static str {
    match row {
        Row::Choice(s::PEDAL_LIGHT | s::RPM_LIGHT) => ONE_ON_THE_BAR,
        _ => ONE_AT_THE_PUMP,
    }
}

/// Choice `v` of choice `i`, in the menu's language.
fn shown(i: usize, v: u8) -> String {
    let c = &CHOICES[i];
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
        (menu.repeat, menu.key_repeat) = (None, None);
        // Now: the pause is no time a mark was read in.
        menu.land(Instant::now());
        pad::set(false, inputs::pad().1);
        tracing::info!("menu: closed, the game is paused");
    }
}

/// Whether the menu is open now; as open while another thread has it. From any thread.
pub(crate) fn is_open() -> bool {
    match MENU.try_lock() {
        Ok(menu) => menu.open,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().open,
        Err(std::sync::TryLockError::WouldBlock) => true,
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
    if !menu.open && std::mem::take(&mut menu.dirty) {
        settings::save();
    }
    pad::set(menu.open, inputs::pad().1);
    let (pressed, held) = pad::poll(api);
    menu.pad(pressed, held, Instant::now());
    // SAFETY: a plain query.
    menu.held_key(Instant::now(), |key| unsafe { GetAsyncKeyState(key as i32) } < 0);
    pad::set(menu.open, inputs::pad().1);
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
    // New and changed: the headings' colour.
    let accent = solid(theme.from);
    let rows = menu.rows();
    menu.sel = menu.sel.min(rows.len() - 1);
    menu.land(Instant::now());
    let visible = rows.len().min(VISIBLE);
    menu.top = menu.top.clamp(menu.sel.saturating_sub(visible - 1), menu.sel).min(rows.len().saturating_sub(visible));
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
        Page::Part(i) => lang::heading(PARTS[i].0),
        Page::Menu => lang::heading("Menu settings"),
    };
    pen.text(&title, P, 0.014, 0.024, WHITE, 0);
    let (lines, ink): ([String; 2], u32) = match menu.problem {
        None => (now_lines(), solid(theme.now)),
        Some(p) => {
            let text = match p {
                Problem::OtherBuild => "Not running: this is not game build 1.0.2.1,|the only one this mod knows.",
                Problem::Failed => "Not running: see EnhancedTriggers.log|in the mods folder.",
            };
            (lang::wrap(tr(text), 0.0), WARN)
        }
    };
    // A line too long in some language is written a little smaller.
    let fit = |text: &str, size: f32, room: f32| size.min(room / lang::width(text).max(1.0));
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
        let ink = if sel { WHITE } else { base_ink };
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
        let label_w = lang::width(&label);
        let (room, gap) = if value.is_empty() { (LINE, 0.0) } else { (LINE - 0.012, lang::width(&format!("< {value} >"))) };
        let (mark_w, gap) = room_for.map_or((0.0, gap), |m| (lang::width(mark_word(m)), gap + MARK_GAP));
        let rest = label_w + gap;
        let mut size = TEXT.min(room / (rest + MARK * mark_w).max(1.0));
        let mut small = size * MARK;
        if small < MARK_LEAST {
            small = MARK_LEAST;
            size = TEXT.min((room - small * mark_w) / rest.max(1.0));
        }
        let ty = ty + (TEXT - size) * 0.6;
        pen.text(&label, P, ty, size, ink, 0);
        if let Some(m) = mark {
            pen.text(mark_word(m), P + label_w * size + MARK_GAP * size, ty + (size - small) * 0.7, small, accent, 0);
        }
        if !value.is_empty() {
            let value = if sel && matches!(row, Row::Choice(_) | Row::Key | Row::Pad) { format!("< {value} >") } else { value };
            pen.text(&value, W - P, ty, size, if changed { solid(theme.changed) } else { ink }, 2);
        }
        at += ROW;
    }
    if rows.len() > visible {
        let whole = ROW * visible as f32;
        let (shown, all) = (visible as f32, rows.len() as f32);
        pen.rect(W - 0.006, HEAD, 0.005, whole, theme.to << 8 | 0x50);
        pen.rect(W - 0.006, HEAD + whole * menu.top as f32 / all, 0.005, whole * shown / all, solid(theme.to));
        // Said in words too: a scroll bar alone is easily missed.
        let below = rows.len() - menu.top - visible;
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
    let (help, ink) = if menu.said.is_empty() { (menu.label(rows[menu.sel]).2, base_ink) } else { (tr(menu.said).to_owned(), WARN) };
    // A changed default, while it is looked at: a line more under the help, the
    // help a little smaller where it has two already.
    let new_default = match rows[menu.sel] {
        Row::Choice(i) if menu.said.is_empty() && (menu.noted[i] || settings::mark(i).is_some()) && settings::marked(i) == Some(Mark::Changed) => {
            Some(lang::fill(NEW_DEFAULT, &[&shown(i, CHOICES[i].default)]))
        }
        _ => None,
    };
    let [first, second] = lang::wrap(&help, LINE / 0.016);
    let mut lines = vec![(first, ink), (second, ink)];
    let (size, ys): (f32, &[f32]) = match new_default {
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
            lines = vec![(first, ink), (second, ink), (line, accent)];
            (0.0145, &[0.006, 0.0225, 0.039])
        }
    };
    for ((line, ink), y) in lines.iter().zip(ys) {
        if !line.is_empty() {
            pen.text(line, P, foot + y, fit(line, size, LINE), *ink, 0);
        }
    }
    let main = menu.page == Page::Main;
    let act = if matches!(rows[menu.sel], Row::Choice(_)) { "change" } else { "choose" };
    let leave = if main { "close" } else { "back" };
    let key = if main { close_with() } else { "Backspace".to_owned() };
    let keys = format!("Enter / X: {}    Del / {}: {}    {key} / O: {}", tr(act), tr("Square"), tr("default"), tr(leave));
    pen.text(&keys, P, foot + 0.057, fit(&keys, 0.015, LINE), dim, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for (page, rows) in [(Page::Main, 10), (Page::Part(0), 8), (Page::Part(1), 25), (Page::Part(2), 12), (Page::Part(3), 3), (Page::Part(4), 5), (Page::Part(5), 6), (Page::Part(6), 3), (Page::Part(7), 12), (Page::Part(8), 3), (Page::Part(9), 6), (Page::Part(10), 4), (Page::Part(11), 5), (Page::Part(12), 2), (Page::Part(13), 6), (Page::Part(14), 2), (Page::Part(15), 6), (Page::Part(16), 4), (Page::Menu, 9)] {
                for sel in 0..rows {
                    { let mut m = MENU.lock().unwrap(); m.page = page; m.sel = sel; assert_eq!(m.rows().len(), rows); }
                    let all = shot();
                    let _ = std::fs::write(format!("shot_{lang}_{page:?}_{sel}.txt"), &all);
                }
            }
            settings::CHOICES.iter().flat_map(|c| c.choices).for_each(|c| { tr(c); });
            for said in [ONE_AT_THE_PUMP, ONE_ON_THE_BAR, NOT_LIT, PUT_HERE, "Back to the default.", "Everything is as on the first start.", "Press again to reset all settings of this mod."] {
                tr(said);
            }
            lang::fill(crate::update::NOTICE, &["v1.0.0", "v0.1.0"]);
            mark_word(Mark::New);
            mark_word(Mark::Changed);
            lang::fill(NEW_DEFAULT, &["on"]);
            for g in ["none", "pistol", "revolver", "SMG", "rifle", "repeater", "machine gun", "shotgun", "sniper rifle", "launcher", "thrown", "melee", "other", "in a vehicle"] {
                tr(g);
            }
            settings::step(s::LANGUAGE, 1);
        }
        let missing = lang::MISSING.lock().unwrap().clone();
        let known = |t: &str| t == "vice city" || lang::CODES.contains(&t) || t.ends_with('%') || t.ends_with(" ms") || lang::LATER.contains(&t);
        assert!(missing.iter().all(|t| known(t)), "{:?}", missing.iter().filter(|t| !known(t)).collect::<Vec<_>>());
        // The chosen option reaches the triggers; Delete brings the default back.
        let brake = PARTS[1].1.iter().position(|r| *r == Row::Choice(s::BRAKE)).unwrap();
        { let mut m = MENU.lock().unwrap(); m.page = Page::Part(1); m.sel = brake; }
        press(&[VK_RIGHT]);
        assert_eq!(settings::options().brake, 3);
        press(&[VK_DELETE]);
        assert_eq!(settings::options(), crate::trigger::Options::default());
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
            assert_eq!(MENU.lock().unwrap().said, if part == 8 { "" } else { ONE_ON_THE_BAR });
            press(&[VK_BACK]);
            let m = MENU.lock().unwrap();
            assert_eq!((m.page, m.sel), (Page::Part(7), sel));
        }
        settings::step(s::LIGHT_BAR, 1);
        press(&[VK_RETURN, VK_RIGHT]);
        assert_eq!(MENU.lock().unwrap().said, NOT_LIT);
        settings::to_default(s::LIGHT_BAR);
        press(&[VK_BACK, VK_BACK]);
        settings::to_default(s::RPM_LIGHT);
        { let m = MENU.lock().unwrap(); assert_eq!((m.page, m.sel), (Page::Main, 2)); }
        // Every choice is on some page, once.
        let mut all: Vec<usize> = MAIN_ROWS.iter().chain(&MENU_ROWS).chain(PARTS.iter().flat_map(|p| p.1))
            .filter_map(|r| if let Row::Choice(i) = r { Some(*i) } else { None }).collect();
        all.sort();
        assert_eq!(all, (0..CHOICES.len()).collect::<Vec<_>>());
        press(&[VK_BACK]);
        assert_eq!(shot(), "");
    }

    #[test]
    fn a_held_arrow_key_repeats_once() {
        let mut m = Menu {
            open: true, page: Page::Part(1), sel: 0, main_sel: 0, top: 0, dirty: false, problem: None, said: "", sure: false, pick: None,
            repeat: None, key_repeat: None, on: None, noted: [false; CHOICES.len()], opened: [false; PARTS.len() + 1],
        };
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

    #[test]
    fn an_effect_is_put_in_a_place_only_when_confirmed() {
        settings::reset();
        let mut m = Menu {
            open: true, page: Page::Part(13), sel: 0, main_sel: 0, top: 0, dirty: false, problem: None, said: "", sure: false, pick: None,
            repeat: None, key_repeat: None, on: None, noted: [false; CHOICES.len()], opened: [false; PARTS.len() + 1],
        };
        let order = || [s::PLACE_1, s::PLACE_2, s::PLACE_3, s::PLACE_4, s::PLACE_5, s::PLACE_6].map(settings::value);
        let first = order();
        (0..4).for_each(|_| m.act(Do::Right));
        assert_eq!((m.pick, m.said, order(), m.dirty), (Some((s::PLACE_1, 4)), PUT_HERE, first, false), "only looked at");
        m.act(Do::Down);
        m.act(Do::Ok);
        assert_eq!((m.pick, order(), m.dirty), (None, first, false), "left, or nothing chosen");
        (0..3).for_each(|_| m.act(Do::Right));
        m.act(Do::Ok);
        // The flashlight, third until now, and the police.
        assert_eq!((m.sel, m.pick, order(), m.dirty), (1, None, [first[0], first[2], first[1], first[3], first[4], first[5]], true), "two change places");
        (0..6).for_each(|_| m.act(Do::Left));
        assert_eq!((m.pick, m.said), (None, ""), "round to what is there");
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
        assert_eq!(marks(&MAIN_ROWS), [None; 10]);
        let all = shot();
        assert!(!all.contains(" NEW") && !all.contains(" CHANGED"), "{all}");
        // From 0.2.4: the pages with something new, and the new and changed options.
        afresh(Some("throttle = off\r\n"));
        assert_eq!(marks(&MAIN_ROWS), [None, new, new, new, new, new, None, None, None, new]);
        assert_eq!(marks(PARTS[3].1), [changed, changed, new]);
        assert_eq!(marks(&MENU_ROWS).iter().filter(|m| m.is_some()).count(), 1);
        assert_eq!(shot().matches(" 0 NEW\n").count(), 5, "Weapons, Light bar, Cars, Motorcycles, Boats");
        assert!(shot().contains("More options below: 2") && shot().contains("New options below: 1"), "the menu settings");
        at(Page::Main, 9, 2);
        assert!(shot().contains("More options above") && shot().contains("New options above: 1"), "the weapons");
        at(Page::Main, 0, 0);
        at(Page::Part(1), 0, 0);
        let all = shot();
        assert!(all.lines().any(|l| l.ends_with(" CHANGED")) && !all.contains("New default"), "{all}");
        // Opened from the main page: the page's mark goes; its first option is
        // selected and keeps its own meanwhile, and its help tells the new default.
        at(Page::Main, 5, 0);
        press(&[VK_RETURN]);
        assert_eq!(MENU.lock().unwrap().page, Page::Part(3));
        let all = shot();
        assert!(all.contains("New default: light, from half") && all.lines().filter(|l| l.ends_with(" NEW")).count() == 1, "{all}");
        assert!(all.lines().any(|l| l.ends_with(" CHANGED")), "{all}");
        assert_eq!(marks(PARTS[3].1), [changed, changed, new]);
        press(&[VK_DOWN, VK_DOWN]);
        assert_eq!(marks(PARTS[3].1), [changed, changed, new], "only passed by");
        press(&[VK_UP, VK_UP]);
        read();
        press(&[VK_DOWN]);
        assert_eq!(marks(PARTS[3].1), [None, changed, new], "looked at and left");
        read();
        press(&[VK_DOWN]);
        assert!(shot().lines().any(|l| l.ends_with(" NEW")), "selected: still there to be read");
        read();
        assert!(!shot().contains("New default"), "not on a new option");
        press(&[VK_UP, VK_UP]);
        assert_eq!(marks(PARTS[3].1), [None, None, None]);
        assert!(shot().contains("New default: light, from half"), "still, as long as the game runs");
        press(&[VK_BACK]);
        assert_eq!(marks(&MAIN_ROWS), [None, new, new, new, new, None, None, None, None, new]);
        // Saved and loaded again: what was seen stays seen.
        assert!(MENU.lock().unwrap().dirty);
        settings::as_if_saved_and_loaded();
        for i in [s::BOAT_GAS, s::PADDLE] {
            assert_eq!(settings::mark(i), None);
        }
        for i in [s::GAS, s::REV_LIMIT, s::BIKE_REV_LIMIT, s::PEDAL_LIGHT, s::CHECK_UPDATES] {
            assert!(settings::mark(i).is_some());
        }
        // Changed at once: seen without the wait, also as the menu closes.
        afresh(Some("throttle = off\r\n"));
        assert_eq!((marks(PARTS[7].1), marks(&MAIN_ROWS)[2]), (vec![new; 12], new), "the light bar's pages, and their page");
        at(Page::Main, 2, 0);
        press(&[VK_RETURN]);
        assert_eq!((marks(PARTS[7].1), marks(&MAIN_ROWS)[2]), (vec![new; 12], None));
        at(Page::Part(8), 0, 0);
        press(&[VK_RIGHT]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), new);
        press(&[0x72]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), None);
        settings::to_default(s::PEDAL_LIGHT);
        press(&[0x72]);
        // Another start: the page with something left is marked again.
        afresh(Some(&format!("version = {}\r\nunseen = throttle\r\n", env!("CARGO_PKG_VERSION"))));
        assert_eq!(marks(&MAIN_ROWS), [None, None, None, changed, None, None, None, None, None, None]);
        // Every language, for the shots: the marks, and the new default's line.
        for lang in 0..lang::CODES.len() {
            for (page, sel, top) in [(Page::Main, 0, 0), (Page::Main, 9, 2), (Page::Part(1), 0, 0), (Page::Part(1), 17, 17), (Page::Part(2), 4, 4), (Page::Menu, 0, 0), (Page::Part(1), row_of(1, s::GAS), 0), (Page::Part(3), 0, 0)] {
                afresh(Some("throttle = off\r\n"));
                at(page, sel, top);
                let all = shot();
                let gas = (page, sel) == (Page::Part(1), row_of(1, s::GAS));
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
}
