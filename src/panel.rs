//! The menu's panel: where everything stands and how it is drawn. What it shows comes from the menu, as a [`View`].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LWIN, VK_MENU, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClientRect, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos,
};

use crate::art::{self, Image, Picture};
use crate::device::Device;
use crate::lang;
use crate::vh::Api;

// Lengths are in units of the panel.

/// One of them in thousandths of the window's height, at a size of 100%.
const SCALE: f32 = 0.85;

/// The panel's size.
const WIDE: f32 = 1080.0;
const HIGH: f32 = 750.0;
/// What stays free around it, in thousandths of the window's height.
const EDGE: f32 = 40.0;
/// The rounding of its corners.
const ROUND: f32 = 6.0;
/// The width of the wall at the left with the sections.
const COLUMN: f32 = art::WALL.0;
/// The neon tube between it and the rows: its width, where it begins and ends, and the size of its sockets.
const TUBE: f32 = 6.0;
const TUBE_ENDS: (f32, f32) = (26.0, 724.0);
const SOCKET: (f32, f32) = (16.0, 12.0);
/// Where texts begin and end at the right of it.
const LEFT: f32 = 386.0;
const RIGHT: f32 = 1036.0;
/// Where the sections' names begin, and the sizes of the open one and of the others.
const NAME: f32 = 46.0;
const NAMES: (f32, f32) = (38.0, 28.0);
/// The middle of the title from the top, its size, and the tube below it.
const HEAD: f32 = 88.0;
const HEAD_SIZE: f32 = 62.0;
const LINE: f32 = 134.0;
/// The rows: from here, or from there under a line that is said before them, to the line above the help. The help ends there.
const TOP: f32 = 164.0;
const TOP_SAID: f32 = 218.0;
const BOTTOM: f32 = 592.0;
const HELP_END: f32 = 694.0;
/// The distance of the lines said before the rows.
const SAID: f32 = 23.0;
/// The height of a row: at most, and at least where there are many; beside a graph; with a second line, and with a third.
const ROW: f32 = 50.0;
const ROW_LEAST: f32 = 38.8;
const ROW_GRAPH: f32 = 56.0;
const ROW_TALL: f32 = 84.0;
const ROW_TALLER: f32 = 106.0;
/// How far the label of a row under a switch is indented.
const INSET: f32 = 24.0;
/// The right end of the values' column.
const VALUES: f32 = 1018.0;
/// The room of an arrow beside it.
const ARROW: f32 = 44.0;

/// Colours as 0xRRGGBB.
const BACK: u32 = 0x0C0C16;
const BAND: u32 = 0x8E1259;
/// The tubes at the edges of the band.
const EDGES: u32 = 0xFF6DB8;
const INK: u32 = 0x050507;
const CREAM: u32 = 0xE9EBF2;
const WHITE: u32 = 0xFFFFFF;
const METAL: u32 = 0x8B90A3;
const GLASS: u32 = 0x34364A;
const PLAIN: u32 = 0x131126;
const LIT: u32 = 0x35D6DE;
const UNLIT: u32 = 0x123A44;
const UNLIT_ON_BAND: u32 = 0x5C0B3A;
const TITLE: u32 = 0xFF4FA6;
const HELD_BACK: u32 = 0xA9ADBB;
/// The tube below the title: the glass, and its light.
const TURQUOISE: (u32, u32) = (0xD9FFFF, 0x22D3E6);
/// A column of lamps: those of the lower part and of the upper one, each lit, half lit and unlit.
const LOWER: [u32; 3] = [LIT, 0x1F7C86, 0x10282F];
const UPPER: [u32; 3] = [TITLE, 0x96386A, 0x3A1A2E];
/// [`Tone::Warn`] on the band.
const WARN_ON_BAND: u32 = 0xFFE27A;

/// The colours of texts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tone {
    Text,
    Dim,
    Cyan,
    /// Of a value that is as at first.
    Usual,
    Warn,
}

impl Tone {
    fn rgb(self) -> u32 {
        match self {
            Tone::Text => 0xE4E6EE,
            Tone::Dim => HELD_BACK,
            Tone::Cyan => 0x4FE3E0,
            Tone::Usual => 0xC4C8D4,
            Tone::Warn => 0xFFC65C,
        }
    }
}

/// The mark of what is new, or has another default than before.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Star {
    New,
    Changed,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Section {
    pub name: String,
    pub star: Option<Star>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Kind {
    /// One of several values: with arrows beside it while the row is selected.
    Choice,
    /// The same, for a row that belongs to a switch above it: its label is indented.
    Inset,
    /// The same, with a value that cannot stay as it is: in the colour of warnings.
    Clash,
    /// Opens a page; its value says something about that page.
    Opens,
    /// Names the rows below it. It is never selected.
    Heading,
    #[default]
    Plain,
}

/// What a colour looks like, beside its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sample {
    Colour(u32),
    /// An empty frame: no light.
    Frame,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Line {
    pub label: String,
    /// A small word after the label.
    pub note: String,
    pub star: Option<Star>,
    /// Below the label, in one line or two. The row is higher then.
    pub under: String,
    pub value: String,
    pub kind: Kind,
    /// Not as at first: the value has another colour.
    pub changed: bool,
    /// Has no effect now.
    pub asleep: bool,
    /// For values on a scale: how many of how many bars are lit.
    pub scale: Option<(usize, usize)>,
    pub sample: Option<Sample>,
}

/// How hard a trigger pushes back in each tenth of its way (in half steps, 0 to 16), how far it is pulled (0 to 1), and what
/// is written below its two ends.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    pub force: [u8; 10],
    pub pulled: Option<f32>,
    pub ends: [String; 2],
}

/// What a key does, for the line at the bottom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Use {
    Ok,
    Default,
    Back,
    Sections,
    /// The menu's slow motion on or off.
    Slow,
}

/// All that the panel shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct View {
    /// The mod's name, the sections below it, and the one that is open.
    pub name: &'static str,
    pub sections: Vec<Section>,
    pub section: usize,
    /// The selection is among the sections, not in the rows.
    pub choosing: bool,
    /// At the bottom left.
    pub status: String,
    /// The colour of the controller's light bar, which the tube beside the sections has too.
    pub light: Option<u32>,
    /// The picture on the wall at the left: one of [`art::SCENES`].
    pub scene: Option<&'static str>,
    /// Above the title.
    pub crumb: String,
    pub title: String,
    /// Between the title and the rows; a `|` begins a new line. Two lines at most, above rows with a second line up to six.
    pub said: Option<(String, Tone)>,
    /// The rows on the screen, and the selected one of them.
    pub rows: Vec<Line>,
    pub sel: Option<usize>,
    /// Where the selected one is among all, if not all are on the screen.
    pub place: Option<(usize, usize)>,
    /// The width of the values' column.
    pub column: f32,
    pub graph: Option<Graph>,
    /// Below the rows, and what stands in lines of its own after that.
    pub help: (String, Option<Tone>),
    pub more: Option<(String, Tone)>,
    pub hints: Vec<(Use, String)>,
}

/// How the panel stands in the window: its size as a factor, its place (top left, bottom left, middle, top right, bottom
/// right), and how solid its background is (0 to 255).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stand {
    pub size: f32,
    pub place: u8,
    pub alpha: u32,
}

/// How many of `total` rows are on the screen at once.
pub(crate) fn fits(total: usize, said: bool, graph: bool) -> usize {
    let room = BOTTOM - if said { TOP_SAID } else { TOP };
    if graph { total.min(6) } else { total.min((room / ROW_LEAST) as usize) }
}

// ---- Texts ------------------------------------------------------------------

/// The widths of the letters from U+0020 to U+007E and from U+00A0 to U+017F in the font that ViceHook uses otherwise, in 250ths of the
/// font's size.
#[rustfmt::skip]
const WIDTHS: [u8; 319] = [
    69, 78, 115, 148, 141, 213, 208, 68, 87, 87, 111, 175, 63, 101, 63, 106, 141, 141, 141, 141, 141, 141, 141, 141, 141, 141, 63, 63, 175, 175, 175, 110,
    239, 171, 155, 156, 181, 131, 127, 176, 187, 75, 104, 156, 124, 234, 194, 189, 149, 189, 159, 138, 141, 178, 163, 245, 158, 147, 149, 87, 104, 87, 175, 104,
    75, 132, 152, 119, 152, 134, 90, 152, 147, 68, 68, 135, 68, 224, 148, 151, 152, 152, 95, 109, 93, 148, 130, 193, 130, 130, 118, 87, 74, 87, 175, 69,
    78, 142, 141, 139, 141, 74, 118, 111, 220, 96, 139, 175, 101, 220, 104, 95, 175, 98, 98, 74, 150, 123, 63, 53, 95, 104, 139, 234, 238, 243, 110, 171,
    171, 171, 171, 171, 171, 228, 156, 131, 131, 131, 131, 75, 75, 75, 75, 181, 194, 189, 189, 189, 189, 189, 175, 189, 178, 178, 178, 178, 147, 149, 150, 132,
    132, 132, 132, 132, 132, 207, 119, 134, 134, 134, 134, 68, 68, 68, 68, 146, 148, 151, 151, 151, 151, 151, 175, 151, 148, 148, 148, 148, 130, 152, 130, 171,
    132, 171, 132, 171, 132, 156, 119, 156, 119, 156, 119, 156, 119, 181, 176, 181, 152, 131, 134, 131, 134, 131, 134, 131, 134, 131, 134, 176, 152, 176, 152, 176,
    152, 176, 152, 187, 147, 187, 148, 75, 68, 75, 68, 75, 68, 75, 68, 75, 68, 179, 136, 104, 68, 156, 135, 135, 124, 68, 124, 68, 124, 92, 124, 92,
    126, 72, 194, 148, 194, 148, 194, 148, 170, 187, 148, 189, 151, 189, 151, 189, 151, 234, 231, 159, 95, 159, 95, 159, 95, 138, 109, 138, 109, 138, 109, 138,
    109, 141, 93, 141, 108, 141, 93, 178, 148, 178, 148, 178, 148, 178, 148, 178, 148, 178, 148, 245, 193, 147, 130, 147, 149, 118, 149, 118, 149, 118, 90,
];

/// The width of `text` in parts of its size; of letters not in [`WIDTHS`], about that.
pub(crate) fn wide(text: &str) -> f32 {
    if let Some(wide) = own(text) {
        return wide;
    }
    text.chars()
        .map(|c| match c as usize {
            n @ 0x20..=0x7E => f32::from(WIDTHS[n - 0x20]) / 250.0,
            n @ 0xA0..=0x17F => f32::from(WIDTHS[n - 0xA0 + 95]) / 250.0,
            _ => lang::width(c.encode_utf8(&mut [0; 4])),
        })
        .sum()
}

/// The width of `text` if it is drawn in the font of the menu, and not in the one that ViceHook uses otherwise. A language that needs other
/// letters has all its texts in the latter.
fn own(text: &str) -> Option<f32> {
    lang::latin().then(|| art::rows_width(text))?
}

/// `size`, or less where `text` would not fit into `room`.
fn fit(text: &str, size: f32, room: f32) -> f32 {
    size.min(room / wide(text).max(0.1))
}

/// `text` in lines of at most `room` at this size; a `|` begins a new line.
fn flow(text: &str, size: f32, room: f32) -> Vec<String> {
    let most = room / size * 0.985;
    // A line can end at a space and, where words have none, after any letter that is not followed by a closing mark.
    let dense = |c: char| c >= '\u{2E80}';
    let mut lines = Vec::new();
    for part in text.split('|') {
        let (mut from, mut at, mut width, mut last) = (0, None, 0.0, ' ');
        for (i, c) in part.char_indices() {
            if c == ' ' || (dense(last) && dense(c) && !"。、，．：）？！".contains(c)) {
                at = Some(i).filter(|&i| i > from);
            }
            width += wide(c.encode_utf8(&mut [0; 4]));
            if width > most
                && let Some(end) = at.take()
            {
                lines.push(part[from..end].to_owned());
                from = end + usize::from(part[end..].starts_with(' '));
                width = wide(&part[from..i + c.len_utf8()]);
            }
            last = c;
        }
        if from < part.len() {
            lines.push(part[from..].to_owned());
        }
    }
    lines
}

/// `text` in at most two lines, with their size: this one, or as much less as that takes.
fn in_two(text: &str, mut size: f32, room: f32) -> (Vec<String>, f32) {
    loop {
        let lines = flow(text, size, room);
        if lines.len() <= 2 || size < 12.0 {
            return (lines, size);
        }
        size -= 0.5;
    }
}

/// `text` in one line of at most `size`, or in two smaller ones where one would be hard to read, and the size it has.
fn one_or_two(text: &str, size: f32, room: f32) -> (Vec<String>, f32) {
    let one = fit(text, size, room);
    if one >= 15.0 { (vec![text.to_owned()], one) } else { in_two(text, 17.0, room) }
}

// ---- Drawing ----------------------------------------------------------------

/// Whether the menu is in the picture that ViceHook got in the last frame of the script; and whether that picture has been moved out of
/// sight since.
static DRAWN: AtomicBool = AtomicBool::new(false);
static MOVED: AtomicBool = AtomicBool::new(false);
/// A place outside every screen, and how often the window is looked for (ms).
const OUTSIDE: i32 = -32_000;
const AGAIN: u64 = 100;
/// How long after the title's window lost the front the menu is not drawn (ms). A title that runs on nevertheless is not paused: the menu
/// is shown again.
const BEHIND: u64 = 1500;

/// Called in each frame of the script: whether the menu is drawn in it.
pub(crate) fn drawn(is: bool) {
    DRAWN.store(is, Relaxed);
    MOVED.store(false, Relaxed);
}

/// Whether the menu may be drawn now. While the title is paused the script stands still, and ViceHook goes on showing the picture of its
/// last frame. The title pauses itself when its window is no longer in front, so the menu is gone before that: while Alt or a Windows key
/// is held, and once another window is in front.
pub(crate) fn may_draw() -> bool {
    static SINCE: AtomicU64 = AtomicU64::new(0);
    // SAFETY: only queries the state of keys, and the time.
    let held = |key: u16| unsafe { GetAsyncKeyState(key.into()) } < 0;
    let (front, held) = (crate::swipe::in_front(), [VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(held));
    cfg!(test) || shows(&SINCE, front, held, unsafe { GetTickCount64() })
}

/// `since`: when the title's window lost the front (ms), 0 while it has it; `held`: a key with which the window can be left is held.
fn shows(since: &AtomicU64, front: bool, held: bool, now: u64) -> bool {
    let was = since.load(Relaxed);
    since.store(if front { 0 } else if was == 0 { now } else { was }, Relaxed);
    !held && (front || was != 0 && now.wrapping_sub(was) > BEHIND)
}

/// Called by the thread that sends the reports while the title is paused: moves the window in which ViceHook goes on showing the menu out
/// of sight. ViceHook puts it back with its next picture, which has no menu any more.
pub(crate) fn out_of_sight() {
    static AT: AtomicU64 = AtomicU64::new(0);
    // SAFETY: only queries, and the position of a window of this process.
    unsafe {
        let now = GetTickCount64();
        if !DRAWN.load(Relaxed) || now.wrapping_sub(AT.load(Relaxed)) < AGAIN {
            return;
        }
        AT.store(now, Relaxed);
        let mut window = std::ptr::null_mut();
        loop {
            window = FindWindowExW(std::ptr::null_mut(), window, windows_sys::core::w!("ViceHookOverlay"), std::ptr::null());
            if window.is_null() {
                return;
            }
            let (mut pid, mut r) = (0, RECT::default());
            let ours = GetWindowThreadProcessId(window, &mut pid) != 0 && pid == GetCurrentProcessId();
            if ours && GetWindowRect(window, &mut r) != 0 && r.left > OUTSIDE / 2 {
                // Without waiting for the thread that the window belongs to.
                const HOW: u32 = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
                SetWindowPos(window, std::ptr::null_mut(), OUTSIDE, OUTSIDE, 0, 0, HOW);
                if !MOVED.swap(true, Relaxed) {
                    tracing::info!("menu: the game is paused, its last picture is moved out of sight");
                }
            }
        }
    }
}

/// The size of the game's window in pixels. While another window is in front, what it was before; `None` until it was.
fn measured() -> Option<(f32, f32)> {
    static LAST: Mutex<Option<(f32, f32)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(test)]
    if tests::WINDOW.get().is_some() {
        return tests::WINDOW.get();
    }
    // SAFETY: only queries.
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
            *last = Some((r.right as f32, r.bottom as f32));
        }
    }
    *last
}

/// Draws in the panel's units from its top left corner, on whole pixels.
struct Pen<'a> {
    api: &'a Api,
    /// The window's size and the panel's corner in pixels, and the pixels of one unit.
    window: (f32, f32),
    x: f32,
    y: f32,
    k: f32,
    /// Mirrored, for a language written from right to left.
    mirror: bool,
    /// The number of the menu's font in ViceHook.
    font: Option<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Middle,
    Right,
}

impl<'a> Pen<'a> {
    fn new(api: &'a Api, stand: Stand, (w, h): (f32, f32)) -> Self {
        // Never larger than the window.
        let k = (stand.size * SCALE * h / 1000.0).min(h / (HIGH + 2.0 * EDGE)).min(w / (WIDE + 2.0 * EDGE));
        let edge = EDGE * h / 1000.0;
        let (left, right) = (edge.min((w - WIDE * k) / 2.0), (w - WIDE * k - edge).max((w - WIDE * k) / 2.0));
        let (top, bottom) = (edge.min((h - HIGH * k) / 2.0), (h - HIGH * k - edge).max((h - HIGH * k) / 2.0));
        let (x, y) = match stand.place {
            1 => (left, bottom),
            2 => ((left + right) / 2.0, (top + bottom) / 2.0),
            3 => (right, top),
            4 => (right, bottom),
            _ => (left, top),
        };
        Self { api, window: (w, h), x: x.round(), y: y.round(), k, mirror: lang::rtl(), font: art::rows_font(api) }
    }

    /// A rectangle in pixels, as it is.
    fn fill(&self, x: f32, y: f32, w: f32, h: f32, rgba: u32) {
        let (ww, wh) = self.window;
        self.api.rect(x / ww, y / wh, w / ww, h / wh, rgba);
    }

    /// The pixels from `x` to `x + w`.
    fn span(&self, x: f32, w: f32) -> (f32, f32) {
        let x = if self.mirror { WIDE - x - w } else { x };
        ((self.x + x * self.k).round(), (self.x + (x + w) * self.k).round())
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32, rgb: u32, alpha: u32) {
        let (l, r) = self.span(x, w);
        let (t, b) = ((self.y + y * self.k).round(), (self.y + (y + h) * self.k).round());
        self.fill(l, t, (r - l).max(1.0), (b - t).max(1.0), rgb << 8 | alpha);
    }

    /// A rectangle whose corners at the chosen sides are rounded by [`ROUND`].
    fn rounded(&self, x: f32, w: f32, sides: (bool, bool), rgb: u32, alpha: u32) {
        let (l, r) = self.span(x, w);
        let sides = if self.mirror { (sides.1, sides.0) } else { sides };
        let (t, b) = (self.y, self.y + (HIGH * self.k).round());
        let round = (ROUND * self.k).round().max(1.0);
        let rgba = rgb << 8 | alpha;
        // One line of pixels at a time; where a line ends within a pixel, that pixel is covered in part.
        for i in 0..round as u32 {
            let i = i as f32;
            let off = round - (round * round - (round - i - 0.5).powi(2)).max(0.0).sqrt();
            let (from, to) = (l + if sides.0 { off } else { 0.0 }, r - if sides.1 { off } else { 0.0 });
            self.fill(from, t + i, to - from, 1.0, rgba);
            self.fill(from, b - i - 1.0, to - from, 1.0, rgba);
        }
        self.fill(l, t + round, r - l, b - t - 2.0 * round, rgba);
    }

    /// A line of text whose middle is at the height `mid`, without its shadow.
    fn bare(&self, text: &str, x: f32, mid: f32, size: f32, rgb: u32, align: Align, off: f32) {
        // ViceHook takes the top of the line, which is 1.33 of the size high.
        let y = (self.y + mid * self.k - 0.665 * size * self.k).round() + off;
        let (x, align) = if self.mirror { (WIDE - x, 2 - align as i32) } else { (x, align as i32) };
        let x = (self.x + x * self.k).round() + off;
        // Marked, so that numbers and names in it keep their order.
        let marked = self.mirror.then(|| format!("\u{202B}{text}\u{202C}"));
        let (text, x, y, size, rgba) = (marked.as_deref().unwrap_or(text), x / self.window.0, y / self.window.1, size * self.k / self.window.1, rgb << 8 | 0xFF);
        match self.font.filter(|_| own(text).is_some()) {
            Some(font) => self.api.text_in(font, text, x, y, size, rgba, align),
            None => self.api.text(text, x, y, size, rgba, align),
        }
    }

    fn text(&self, text: &str, x: f32, mid: f32, size: f32, rgb: u32, align: Align) {
        if !text.is_empty() {
            self.bare(text, x, mid, size, INK, align, (2.0 * self.k).round().max(1.0));
            self.bare(text, x, mid, size, rgb, align, 0.0);
        }
    }

    /// A picture `high` units high, with its top left corner there. Returns its width; `None` while there is none.
    fn image(&self, picture: &Picture, x: f32, y: f32, high: f32) -> Option<f32> {
        let Image { texture, wide, high } = art::get(self.api, picture, (high * self.k).round() as u32)?;
        let (ww, wh) = self.window;
        let (w, h) = (wide as f32, high as f32);
        let left = if self.mirror { self.x + (WIDE - x) * self.k - w } else { self.x + x * self.k };
        self.api.image(texture, left.round() / ww, (self.y + y * self.k).round() / wh, w / ww, h / wh);
        Some(w / self.k)
    }

    /// `text` as a neon sign whose capital letters have their middle there. While its picture is being made, nothing; in the font of the
    /// other texts where it cannot be written, and where there are no pictures.
    fn sign(&self, text: &str, lit: bool, x: f32, mid: f32, size: f32) {
        let picture = Picture::Sign(text.to_owned(), lit);
        let top = mid + (art::SIGN_MID - art::SIGN_BASE) * size;
        let writes = art::writes(text);
        if writes && self.image(&picture, x - art::SIGN_EDGE * size, top, art::SIGN_HIGH * size).is_some() {
            return;
        }
        if !writes || !art::coming(self.api, &picture, (art::SIGN_HIGH * size * self.k).round() as u32) {
            self.text(text, x, mid, size, if lit { TITLE } else { HELD_BACK }, Align::Left);
        }
    }

    /// A small drawing beside text whose middle is there: a little lower, where small letters have theirs. `turns`: it is
    /// mirrored with the panel.
    fn icon(&self, name: &'static str, x: f32, mid: f32, size: (f32, f32), turns: bool) -> bool {
        self.image(&Picture::File(name, turns && self.mirror), x - size.0 / 2.0, mid + 2.0 - size.1 / 2.0, size.1).is_some()
    }

    fn star(&self, star: Star, x: f32, mid: f32, on_band: bool) {
        let name = match star {
            _ if on_band => "star-white",
            Star::New => "star-pink",
            Star::Changed => "star-cyan",
        };
        if !self.icon(name, x + 10.0, mid, (22.0, 22.0), false) {
            self.text("*", x, mid + 3.0, 25.0, if star == Star::New { TITLE } else { Tone::Cyan.rgb() }, Align::Left);
        }
    }
}

/// A key's mark: a cap with its name, a letter on a disc, or a drawing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Cap(&'static str),
    Letter(&'static str),
    Shape(&'static str),
}

/// The keys of a device that do this. On a Nintendo pad the button at the bottom is B, on the others it is A.
fn keys(device: Device, what: Use) -> &'static [Key] {
    use Key::*;
    match (device, what) {
        (Device::Keyboard, Use::Ok) => &[Cap("Enter")],
        (Device::Keyboard, Use::Default) => &[Cap("Del")],
        (Device::Keyboard, Use::Back) => &[Cap("Backspace")],
        (Device::Keyboard, Use::Sections) => &[Cap("Q"), Cap("E")],
        (Device::Keyboard, Use::Slow) => &[Cap("S")],
        (Device::PlayStation, Use::Ok) => &[Shape("cross")],
        (Device::PlayStation, Use::Default) => &[Shape("square")],
        (Device::PlayStation, Use::Back) => &[Shape("ring")],
        (Device::PlayStation, Use::Slow) => &[Shape("triangle")],
        (Device::PlayStation, Use::Sections) => &[Cap("L1"), Cap("R1")],
        (Device::Xbox, Use::Ok) | (Device::Nintendo, Use::Back) => &[Letter("A")],
        (Device::Xbox, Use::Back) | (Device::Nintendo, Use::Ok) => &[Letter("B")],
        (Device::Xbox, Use::Default) | (Device::Nintendo, Use::Slow) => &[Letter("X")],
        (Device::Nintendo, Use::Default) | (Device::Xbox, Use::Slow) => &[Letter("Y")],
        (Device::Xbox, Use::Sections) => &[Cap("LB"), Cap("RB")],
        (Device::Nintendo, Use::Sections) => &[Cap("L"), Cap("R")],
    }
}

/// Has the pictures of the first view and those of all sections made, so that they are there when the menu opens. Not before
/// the size of the game's window is known.
pub(crate) fn prepare(api: &Api, stand: Stand, view: &View) {
    let Some(size) = measured() else { return };
    let pen = Pen::new(api, stand, size);
    art::scaled(pen.k);
    let px = |units: f32| (units * pen.k).round() as u32;
    if let Some(scene) = view.scene {
        // That of the open section first.
        for scene in [scene].into_iter().chain(art::SCENES) {
            art::get(api, &Picture::Wall(scene, pen.mirror), px(HIGH));
        }
    }
    let sign = |text: &str, lit: bool, size: f32| {
        if art::writes(text) {
            art::get(api, &Picture::Sign(text.to_owned(), lit), px(art::SIGN_HIGH * size));
        }
    };
    // The page of a section has the section's name as its title.
    for title in [&view.title].into_iter().chain(view.sections.iter().map(|section| &section.name)) {
        sign(title, true, head_size(title));
    }
    for section in &view.sections {
        [true, false].into_iter().for_each(|open| sign(&section.name, open, name_size(section, open)));
    }
    for (name, high) in [("left", 22.0), ("right", 22.0), ("open-pink", 24.0), ("open-cyan", 24.0), ("open-white", 24.0)] {
        art::get(api, &Picture::File(name, pen.mirror), px(high));
    }
    for (name, high) in [("cross", 22.0), ("square", 22.0), ("ring", 22.0), ("triangle", 22.0), ("disc", 30.0), ("star-pink", 22.0), ("star-cyan", 22.0), ("star-white", 22.0)] {
        art::get(api, &Picture::File(name, false), px(high));
    }
}

pub(crate) fn draw(api: &Api, stand: Stand, device: Device, view: &View) {
    let pen = Pen::new(api, stand, measured().unwrap_or((1920.0, 1080.0)));
    art::scaled(pen.k);
    pen.rounded(COLUMN, WIDE - COLUMN, (false, true), BACK, stand.alpha);
    // Until the picture of another section is made, the last one stays. Without any the wall is plain.
    static SHOWN: Mutex<Option<&'static str>> = Mutex::new(None);
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let wall = view.scene.and_then(|scene| [Some(scene), *shown].into_iter().flatten().find(|scene| pen.image(&Picture::Wall(scene, pen.mirror), 0.0, 0.0, HIGH).is_some()));
    *shown = wall.or(*shown);
    if wall.is_none() {
        pen.rounded(0.0, COLUMN, (true, false), PLAIN, stand.alpha.max(0xD0));
    }
    rows(&pen, view);
    sections(&pen, view);
    tube(&pen, view.light);
    head(&pen, view);
    if let Some(g) = &view.graph {
        graph(&pen, g);
    }
    help(&pen, view);
    foot(&pen, view, device);
}

/// The size of a title that is a sign, of a name of a section, and of texts that stand in their place: less where there is no room.
fn head_size(title: &str) -> f32 {
    sized(title, HEAD_SIZE, RIGHT - LEFT)
}

fn name_size(section: &Section, open: bool) -> f32 {
    let star = if section.star.is_some() { 32.0 } else { 0.0 };
    sized(&section.name, if open { NAMES.0 } else { NAMES.1 }, COLUMN - NAME - 22.0 - star)
}

fn sized(text: &str, size: f32, room: f32) -> f32 {
    if art::writes(text) { size.min(room / art::sign_width(text).max(0.1)) } else { fit(text, 0.80 * size, room) }
}

/// The mod's name, the sections and the status, over the picture.
fn sections(pen: &Pen, view: &View) {
    pen.text(view.name, NAME, 45.0, fit(view.name, 19.0, COLUMN - NAME - 22.0), 0xC9CCD8, Align::Left);
    let high = if view.sections.len() > 4 { 44.0 } else { 48.0 };
    let mut at = 84.0;
    for (i, section) in view.sections.iter().enumerate() {
        let open = i == view.section;
        let tall = if open { 52.0 } else { high };
        let mid = at + tall / 2.0;
        let chosen = open && view.choosing;
        if chosen {
            band(pen, 0.0, at, COLUMN - TUBE / 2.0, tall);
        }
        let size = name_size(section, open);
        pen.sign(&section.name, open, NAME, mid, size);
        if let Some(star) = section.star {
            let wide = if art::writes(&section.name) { art::sign_width(&section.name) } else { wide(&section.name) };
            pen.star(star, NAME + wide * size + 10.0, mid, chosen);
        }
        at += tall;
    }
    let room = COLUMN - NAME - 16.0;
    let (lines, size) = one_or_two(&view.status, 18.0, room);
    let first = 716.0 - 0.6 * size * (lines.len() as f32 - 1.0);
    for (i, line) in lines.iter().enumerate() {
        pen.text(line, NAME, first + 1.2 * size * i as f32, fit(line, size, room), WHITE, Align::Left);
    }
}

/// `share` of the way from one colour to another.
fn between(from: u32, to: u32, share: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, &at| {
        let [a, b] = [from, to].map(|rgb| (rgb >> at & 255) as f32);
        all | ((a + (b - a) * share.clamp(0.0, 1.0)).round() as u32) << at
    })
}

/// The tube between the sections and the rows, in the colour that the light bar has now: the darker that is, the less it shines.
fn tube(pen: &Pen, light: Option<u32>) {
    /// Its light on each side: strips of this width, and how solid the first one is. Each is fainter than the one before.
    const STRIPS: u32 = 24;
    const STRIP: f32 = 2.2;
    const SOLID: f32 = 104.0;
    let rgb = light.unwrap_or(0);
    let strong = [16, 8, 0].iter().map(|at| rgb >> at & 255).max().unwrap_or(0) as f32 / 255.0;
    let (left, right) = (COLUMN - TUBE / 2.0, COLUMN + TUBE / 2.0);
    let shine = |x: f32, wide: f32, share: f32| {
        let alpha = (SOLID * strong * share.powf(2.4)) as u32;
        if alpha > 0 {
            pen.rect(x, 0.0, wide, HIGH, rgb, alpha);
        }
    };
    // Above and below it, too.
    shine(left, TUBE, 1.0);
    for i in 0..STRIPS {
        let share = 1.0 - i as f32 / STRIPS as f32;
        shine(left - STRIP * (i + 1) as f32, STRIP, share);
        shine(right + STRIP * i as f32, STRIP, share);
    }
    let (from, to) = TUBE_ENDS;
    let shines = between(rgb, WHITE, 0.72);
    pen.rect(left, from, TUBE, to - from, between(GLASS, shines, strong), 0xFF);
    for end in [from, to] {
        pen.rect(COLUMN - SOCKET.0 / 2.0, end - SOCKET.1 / 2.0, SOCKET.0, SOCKET.1, METAL, 0xFF);
    }
}

/// The line above the title, the title, and the tube below it.
fn head(pen: &Pen, view: &View) {
    // Broken in two where it would get smaller than this.
    const SMALL: f32 = 14.0;
    let size = fit(&view.crumb, 20.0, RIGHT - LEFT);
    let (lines, size) = if size < SMALL { in_two(&view.crumb, SMALL, RIGHT - LEFT) } else { (vec![view.crumb.clone()], size) };
    let first = if lines.len() > 1 { 23.0 } else { 34.0 };
    for (i, line) in lines.iter().enumerate() {
        pen.text(line, LEFT, first + 17.0 * i as f32, size, Tone::Cyan.rgb(), Align::Left);
    }
    pen.sign(&view.title, true, LEFT, HEAD, head_size(&view.title));
    // Its light: how far it reaches up and down, and over the ends.
    for (far, over, alpha) in [(11.0, 0.0, 0x0A), (8.0, 1.0, 0x12), (5.5, 2.0, 0x20), (3.0, 2.0, 0x38), (1.5, 1.5, 0x70)] {
        pen.rect(LEFT - over, LINE - far, RIGHT - LEFT + 2.0 * over, 3.0 + 2.0 * far, TURQUOISE.1, alpha);
    }
    pen.rect(LEFT, LINE, RIGHT - LEFT, 3.0, TURQUOISE.0, 0xFF);
    let (lines, size) = said(view);
    let first = if lines.len() > 1 { 178.0 } else { 188.0 };
    for (i, (line, tone)) in lines.iter().enumerate() {
        pen.text(line, LEFT, first + SAID * i as f32, fit(line, size, RIGHT - LEFT), tone.rgb(), Align::Left);
    }
}

/// The band of what is selected, between two thin tubes.
fn band(pen: &Pen, x: f32, y: f32, wide: f32, high: f32) {
    /// The light of the tubes outwards: how far it reaches, and how solid it is.
    const LIGHT: [(f32, u32); 3] = [(7.0, 0x10), (4.0, 0x20), (2.0, 0x38)];
    for (far, alpha) in LIGHT {
        pen.rect(x, y - far, wide, high + 2.0 * far, EDGES, alpha);
    }
    pen.rect(x, y, wide, high, BAND, 0xFF);
    for edge in [y, y + high - 1.6] {
        pen.rect(x, edge, wide, 1.6, EDGES, 0xFF);
    }
}

/// Whether the rows have more than one line.
fn tall(view: &View) -> bool {
    view.rows.iter().any(|r| !r.under.is_empty())
}

/// The lines between the title and the rows, and their size: two at most, above rows with a second line up to six.
fn said(view: &View) -> (Vec<(String, Tone)>, f32) {
    let Some((text, tone)) = &view.said else { return (Vec::new(), 0.0) };
    let (mut lines, size) = if tall(view) { (flow(text, 18.0, RIGHT - LEFT), 18.0) } else { in_two(text, 18.0, RIGHT - LEFT) };
    lines.truncate(if tall(view) { 6 } else { 2 });
    (lines.into_iter().map(|line| (line, *tone)).collect(), size)
}

/// What stands below a label, and the size of these lines.
fn under(text: &str) -> (Vec<String>, f32) {
    one_or_two(text, 19.0, RIGHT - LEFT)
}

/// Where the rows begin, and the height of each.
fn layout(view: &View) -> (f32, f32) {
    let top = if view.said.is_some() { TOP_SAID + SAID * said(view).0.len().saturating_sub(2) as f32 } else { TOP };
    let n = view.rows.len().max(1) as f32;
    let high = match () {
        _ if view.graph.is_some() => ROW_GRAPH,
        _ if view.rows.iter().any(|r| under(&r.under).0.len() > 1) => ((BOTTOM - top) / n).clamp(ROW_TALL, ROW_TALLER),
        _ if tall(view) => ROW_TALL,
        _ => ((BOTTOM - top) / n).min(ROW),
    };
    (top, high)
}

/// Where the last row ends.
fn end(view: &View) -> f32 {
    let (top, high) = layout(view);
    top + high * view.rows.len() as f32
}

/// The rows, whose bands begin at the wall.
fn rows(pen: &Pen, view: &View) {
    let (top, high) = layout(view);
    // What stands below the labels has the same size in all rows.
    let unders: Vec<_> = view.rows.iter().map(|r| under(&r.under)).collect();
    let small = unders.iter().map(|u| u.1).fold(f32::MAX, f32::min);
    for (i, row) in view.rows.iter().enumerate() {
        let sel = view.sel == Some(i) && !view.choosing;
        let at = top + high * i as f32;
        if sel {
            band(pen, COLUMN, at, WIDE - COLUMN, high);
        } else if view.sel != Some(i + 1) || view.choosing {
            pen.rect(LEFT, at + high - 1.0, RIGHT - LEFT, 0.7, WHITE, 0x1C);
        }
        line(pen, view, row, at, high, sel);
        let first = if unders[i].0.len() > 1 { 55.0 } else { 58.0 };
        for (n, text) in unders[i].0.iter().enumerate() {
            pen.text(text, LEFT, at + first + 21.0 * n as f32, fit(text, small, RIGHT - LEFT), if sel { WHITE } else { HELD_BACK }, Align::Left);
        }
    }
}

fn line(pen: &Pen, view: &View, row: &Line, at: f32, high: f32, sel: bool) {
    let size = 25.0f32.min(high * 0.56);
    let mid = at + if row.under.is_empty() { high / 2.0 } else { 28.0 };
    let from = LEFT + if row.kind == Kind::Inset { INSET } else { 0.0 };
    if row.kind == Kind::Heading {
        let size = size * 0.84;
        pen.text(&row.label, from, mid + 3.0, fit(&row.label, size, RIGHT - from), Tone::Cyan.rgb(), Align::Left);
        return;
    }
    let asleep = match (row.asleep, sel) {
        (true, true) => Some(0xF3B9D9),
        (true, false) => Some(0x6B6E7C),
        _ => None,
    };
    let tone = asleep.unwrap_or(match () {
        _ if row.kind == Kind::Clash => if sel { WARN_ON_BAND } else { Tone::Warn.rgb() },
        _ if row.changed => Tone::Cyan.rgb(),
        _ if sel => WHITE,
        _ if row.kind == Kind::Opens => HELD_BACK,
        _ => Tone::Usual.rgb(),
    });
    // A value that is not the default has the same colour on every row. The band has too little contrast to it: there a plate
    // in the panel's colour stands behind the value.
    let plate = |left: f32, right: f32| {
        if sel && row.changed && !row.asleep && row.kind != Kind::Clash && right > left {
            pen.rect(left - 9.0, mid - 15.0, right - left + 18.0, 30.0, BACK, 0xFF);
        }
    };
    // The value, from the right; `end` is where the label has to stop.
    let column = VALUES - view.column;
    let mut end = RIGHT;
    match row.kind {
        _ if row.value.is_empty() && row.kind != Kind::Opens => {}
        Kind::Opens => {
            if row.asleep {
                pen.text(&row.value, VALUES, mid, 20.0, tone, Align::Right);
                end = VALUES - wide(&row.value) * 20.0;
            } else {
                let arrow = if sel { "open-white" } else if row.changed { "open-cyan" } else { "open-pink" };
                if !pen.icon(arrow, 1040.0, mid, (18.0, 24.0), true) {
                    pen.text("\u{203A}", 1040.0, mid - 3.0, 34.0, tone, Align::Middle);
                }
                let small = fit(&row.value, 20.0, view.column + ARROW);
                end = VALUES - wide(&row.value) * small;
                plate(end, VALUES);
                pen.text(&row.value, VALUES, mid + 1.0, small, tone, Align::Right);
            }
        }
        _ => {
            let sample = row.sample.map_or(0.0, |_| 34.0);
            let size = fit(&row.value, size - 1.0, view.column - sample);
            let middle = VALUES - view.column / 2.0;
            let half_wide = (sample + wide(&row.value) * size) / 2.0;
            let x = middle - half_wide;
            plate(x, middle + half_wide);
            pen.text(&row.value, middle + sample / 2.0, mid, size, tone, Align::Middle);
            match row.sample {
                Some(Sample::Colour(rgb)) => {
                    pen.rect(x + 2.0, mid - 5.0, 24.0, 14.0, INK, 0xFF);
                    // As faint as the texts of a row without effect.
                    pen.rect(x, mid - 7.0, 24.0, 14.0, if row.asleep { half(rgb, BACK) } else { rgb }, 0xFF);
                }
                Some(Sample::Frame) => {
                    for (x, y, w, h) in [(x, -7.0, 24.0, 2.0), (x, 5.0, 24.0, 2.0), (x, -5.0, 2.0, 10.0), (x + 22.0, -5.0, 2.0, 10.0)] {
                        pen.rect(x, mid + y, w, h, tone, 0xFF);
                    }
                }
                None => {}
            }
            if matches!(row.kind, Kind::Choice | Kind::Inset | Kind::Clash) {
                end = column - ARROW;
                if sel && !row.asleep {
                    for (name, sign, x) in [("left", "<", column - ARROW / 2.0), ("right", ">", 1040.0)] {
                        if !pen.icon(name, x, mid, (18.0, 22.0), true) {
                            pen.text(sign, x, mid, 25.0, WHITE, Align::Middle);
                        }
                    }
                }
            } else {
                end = middle - wide(&row.value) * size / 2.0;
            }
        }
    }
    // The label, a small word after it, its mark, and the bars of a scale where there is room for them.
    let after = wide(&row.note) * 18.0 + if row.note.is_empty() { 0.0 } else { 10.0 } + if row.star.is_some() { 32.0 } else { 0.0 };
    let size = fit(&row.label, size, end - from - after - 12.0);
    pen.text(&row.label, from, mid, size, asleep.unwrap_or(WHITE), Align::Left);
    let mut x = from + wide(&row.label) * size + 10.0;
    if !row.note.is_empty() {
        pen.text(&row.note, x, mid + 2.5, 18.0, asleep.unwrap_or(if sel { 0xFFDCEE } else { Tone::Cyan.rgb() }), Align::Left);
        x += wide(&row.note) * 18.0 + 10.0;
    }
    if let Some(star) = row.star {
        pen.star(star, x, mid, sel);
        x += 22.0;
    }
    if let Some((lit, many)) = row.scale.filter(|_| !row.asleep) {
        bars(pen, x + 14.0, end - 6.0, mid, lit, many, sel);
    }
}

/// The colour in the middle of two others.
fn half(a: u32, b: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, &at| all | ((a >> at & 255) + (b >> at & 255)).div_ceil(2) << at)
}

/// The lamps of a scale, which end at `right`: narrower ones where there is little room, and none where those would reach over
/// `left` too.
fn bars(pen: &Pen, left: f32, right: f32, mid: f32, lit: usize, many: usize, sel: bool) {
    const HIGH: f32 = 20.0;
    let sizes: [(f32, f32); 3] = match many {
        0..=3 => [(18.0, 4.0), (12.0, 4.0), (9.0, 4.0)],
        4..=10 => [(10.0, 4.0), (7.0, 3.0), (4.0, 3.0)],
        _ => [(6.0, 3.0), (4.0, 3.0), (4.0, 2.0)],
    };
    let start = |(wide, gap): (f32, f32)| right - many as f32 * (wide + gap) + gap;
    let Some((wide, gap)) = sizes.into_iter().find(|&size| many > 0 && start(size) >= left) else { return };
    for i in 0..many {
        let (x, y) = (start((wide, gap)) + i as f32 * (wide + gap), mid + 2.0 - HIGH / 2.0);
        let rgb = match (i < lit, sel) {
            (true, true) => WHITE,
            (true, false) => LIT,
            (false, true) => UNLIT_ON_BAND,
            (false, false) => UNLIT,
        };
        pen.rect(x, y, wide, HIGH, rgb, 0xFF);
    }
}

/// A column of lamps for each tenth of the trigger's way. How many of them stand out tells how hard it pushes back there;
/// they are lit where it is pulled.
fn graph(pen: &Pen, graph: &Graph) {
    const FROM: f32 = 518.0;
    /// The lamps of a column, how many of them are in its lower part, their height and their distance.
    const LAMPS: usize = 9;
    const LOW: usize = 6;
    const HIGH: f32 = 5.0;
    const STEP: f32 = 8.0;
    if let Some(pulled) = graph.pulled {
        let x = LEFT + 304.0 * pulled.clamp(0.06, 0.94);
        pen.text(&format!("{:.0}%", pulled * 100.0), x, FROM + 10.0, 18.0, WHITE, Align::Middle);
        for i in 0..5 {
            let half = 6.0 - 1.2 * i as f32;
            pen.rect(x - half, FROM + 22.0 + 1.6 * i as f32, 2.0 * half, 1.6, TITLE, 0xFF);
        }
    }
    for (i, &force) in graph.force.iter().enumerate() {
        let hit = graph.pulled.is_some_and(|p| p * 10.0 >= i as f32 + 0.5);
        // The lowest lamp is there without resistance, too. Half a step is a lamp between lit and unlit.
        let (whole, part) = (usize::from(force / 2) + 1, force % 2 == 1);
        for n in 0..LAMPS {
            let of = if n < LOW { LOWER } else { UPPER };
            let on = match (hit, force > 0) {
                (true, _) => of[0],
                (false, true) => of[1],
                _ => of[2],
            };
            let rgb = match n {
                _ if n < whole => on,
                _ if n == whole && part => half(on, of[2]),
                _ => of[2],
            };
            pen.rect(LEFT + 31.0 * i as f32, FROM + 104.0 - HIGH - STEP * n as f32, 25.0, HIGH, rgb, 0xFF);
        }
    }
    for (text, x, align) in [(&graph.ends[0], LEFT, Align::Left), (&graph.ends[1], LEFT + 304.0, Align::Right)] {
        pen.text(text, x, FROM + 123.0, fit(text, 18.0, 148.0), HELD_BACK, align);
    }
}

/// What the selected row does, below the rows or beside the graph. Below few rows a long text has more room, upwards.
fn help(pen: &Pen, view: &View) {
    /// The room between the last row and the text.
    const APART: f32 = 6.0;
    let below = HELP_END - end(view).min(BOTTOM) - APART;
    let (x, room, to, high) = if view.graph.is_some() { (722.0, 322.0, 652.0, 140.0) } else { (LEFT, RIGHT - LEFT + 8.0, HELP_END, below) };
    let (text, tone) = &view.help;
    let tone = tone.unwrap_or(Tone::Text);
    let mut size = 19.0f32;
    let lines = loop {
        let mut lines: Vec<_> = flow(text, size, room).into_iter().map(|l| (l, tone)).collect();
        lines.extend(view.more.iter().flat_map(|(text, tone)| flow(text, size, room).into_iter().map(|l| (l, *tone))));
        if lines.len() as f32 * size * 1.38 <= high || size <= 12.0 {
            break lines;
        }
        size -= 0.5;
    };
    let step = size * 1.38;
    // A short text is in the middle of the place that it has on every page.
    let least = if view.graph.is_some() { high } else { HELP_END - BOTTOM - APART };
    let first = to - (step * lines.len() as f32).max(least) / 2.0 - step * (lines.len() as f32 - 1.0) / 2.0;
    for (i, (line, tone)) in lines.iter().enumerate() {
        pen.text(line, x, first + step * i as f32, fit(line, size, room), tone.rgb(), Align::Left);
    }
}

/// The keys of the device in use and what they do, and where the selection is in a long list.
fn foot(pen: &Pen, view: &View, device: Device) {
    const MID: f32 = 718.0;
    const TEXT: f32 = 19.0;
    let width = |key: &Key| match key {
        Key::Cap(name) => (wide(name) * 16.0 + 16.0).max(27.0),
        Key::Letter(_) => 28.0,
        Key::Shape(_) => 21.0,
    };
    let place = view.place.map_or(String::new(), |(at, of)| format!("{at} / {of}"));
    let hints: Vec<_> = view.hints.iter().map(|(what, text)| (keys(device, *what), text)).collect();
    let whole: f32 = hints.iter().map(|(keys, text)| keys.iter().map(|k| width(k) + 9.0).sum::<f32>() + wide(text) * TEXT).sum();
    let room = RIGHT - LEFT - if place.is_empty() { 0.0 } else { wide(&place) * TEXT + 16.0 };
    let gap = ((room - whole) / (hints.len().max(2) - 1) as f32).clamp(10.0, 26.0);
    // In a language with long words all of it is written closer.
    let k = (room / (whole + gap * hints.len().saturating_sub(1) as f32)).min(1.0);
    let mut x = LEFT;
    for (keys, text) in hints {
        for key in keys {
            let w = width(key) * k;
            match key {
                Key::Cap(name) => {
                    // A frame of a thin tube around the name.
                    pen.rect(x - 2.0, MID - 14.0, w + 4.0, 28.0, LIT, 0x24);
                    pen.rect(x, MID - 12.0, w, 24.0, LIT, 0xFF);
                    pen.rect(x + 1.6, MID - 10.4, w - 3.2, 20.8, BACK, 0xFF);
                    pen.bare(name, x + w / 2.0, MID - 0.5, 16.0 * k, CREAM, Align::Middle, 0.0);
                }
                Key::Letter(name) => {
                    if !pen.icon("disc", x + w / 2.0 + 1.5, MID - 1.0, (30.0, 30.0), false) {
                        pen.rect(x, MID - 13.0, w, 26.0, CREAM, 0xFF);
                    }
                    pen.bare(name, x + w / 2.0, MID - 0.5, 18.0 * k, INK, Align::Middle, 0.0);
                }
                Key::Shape(name) => {
                    if !pen.icon(name, x + w / 2.0, MID, (22.0, 22.0), false) {
                        let sign = match *name {
                            "cross" => "\u{00D7}",
                            "square" => "\u{25A1}",
                            "triangle" => "\u{25B3}",
                            _ => "\u{25CB}",
                        };
                        pen.text(sign, x + w / 2.0, MID, 22.0 * k, CREAM, Align::Middle);
                    }
                }
            }
            x += w + 9.0 * k;
        }
        pen.text(text, x, MID, TEXT * k, HELD_BACK, Align::Left);
        x += wide(text) * TEXT * k + gap * k;
    }
    pen.text(&place, RIGHT, MID, TEXT, Tone::Cyan.rgb(), Align::Right);
}

#[cfg(test)]
pub(crate) mod tests;
