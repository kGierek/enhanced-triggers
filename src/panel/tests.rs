//! The panel as it is drawn: what the tests of the menu use, and tests of its own.

use super::*;

thread_local! {
    /// The window's size for a test.
    pub(crate) static WINDOW: std::cell::Cell<Option<(f32, f32)>> = const { std::cell::Cell::new(None) };
}

/// A text as it was drawn, or a picture (its text is empty), in the panel's units. Where the panel is mirrored, the
/// places are as if it were not.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Piece {
    pub(crate) text: String,
    pub(crate) left: f32,
    pub(crate) right: f32,
    pub(crate) mid: f32,
    /// The size of its font, or the picture's height.
    pub(crate) size: f32,
}

impl std::fmt::Display for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:?} from {:.0} to {:.0} at {:.0}, {:.1} high", self.text, self.left, self.right, self.mid, self.size)
    }
}

/// Draws `view` in a window of [`WINDOW`]'s size: the calls, one on each line.
fn calls(api: &Api, stand: Stand, device: Device, view: &View) -> Vec<String> {
    crate::vh::fake::DRAWN.lock().unwrap().clear();
    draw(api, stand, device, view);
    std::mem::take(&mut *crate::vh::fake::DRAWN.lock().unwrap())
}

/// The same: its texts, without their shadows, and its pictures.
pub(crate) fn drawn(api: &Api, stand: Stand, device: Device, view: &View) -> Vec<Piece> {
    let pen = Pen::new(api, stand, WINDOW.get().unwrap());
    let (w, h) = pen.window;
    let all = calls(api, stand, device, view);
    let mut parts = all.iter().filter(|l| !l.starts_with('R')).map(|l| l.splitn(8, ' ').collect::<Vec<_>>()).peekable();
    let mut out = Vec::new();
    while let Some(p) = parts.next() {
        let n = |i: usize| p[i].parse::<f32>().unwrap();
        let (x, y) = ((n(2) * w - pen.x) / pen.k, (n(3) * h - pen.y) / pen.k);
        let (text, left, wide, mid, size) = if p[0] == "I" {
            let high = n(5) * h / pen.k;
            (String::new(), x, n(4) * w / pen.k, y + high / 2.0, high)
        } else {
            let shadow = p[5] == format!("{INK:06x}ff");
            if shadow && parts.peek().is_some_and(|next| next[0] == "T" && next[7] == p[7]) {
                continue;
            }
            let (text, size) = (p[7].trim_matches(['\u{202B}', '\u{202C}']), n(4) * h / pen.k);
            let wide = wide(text) * size;
            (text.to_owned(), x - wide * n(6) / 2.0, wide, y + 0.665 * size, size)
        };
        let left = if pen.mirror { WIDE - left - wide } else { left };
        out.push(Piece { text, left, right: left + wide, mid, size });
    }
    out
}

/// What is wrong with a view as it is drawn: a text or a small picture that leaves the panel or runs into another one
/// on its line, a text too small to be read or cut off, a help that leaves its place, a title or a key's mark that is
/// not there.
pub(crate) fn faults(api: &Api, stand: Stand, device: Device, view: &View) -> Vec<String> {
    /// Pictures from this height on stand behind texts or apart from them.
    const LARGE: f32 = 26.0;
    /// The middle of the line of the keys, and half its height.
    const KEYS: (f32, f32) = (718.0, 14.0);
    let (large, all): (Vec<_>, Vec<_>) = drawn(api, stand, device, view).into_iter().partition(|p| p.text.is_empty() && p.size > LARGE);
    let of_the_keys = |p: &Piece| p.left >= LEFT - 4.0 && (p.mid - KEYS.0).abs() < 5.0;
    let mut out = wrong(&all);
    // The help stands below the rows, or beside the resistance of a trigger.
    let (left, top) = if view.graph.is_some() { (LEFT + 330.0, 502.0) } else { (LEFT - 1.0, end(view).min(BOTTOM)) };
    for p in all.iter().filter(|p| p.left >= left && p.mid > top && !of_the_keys(p)) {
        if p.mid - p.size / 2.0 < top || p.mid + p.size / 2.0 > KEYS.0 - KEYS.1 {
            out.push(format!("the help leaves its place: {p}"));
        }
    }
    // What is broken into lines is there to its end: above the title, above the rows and below them.
    let letters = |text: &str| text.chars().filter(|c| !" |".contains(*c)).collect::<String>();
    let read = |left: f32, from: f32, to: f32| all.iter().filter(|p| p.left >= left && p.mid > from && p.mid < to).map(|p| letters(&p.text)).collect::<String>();
    let text = view.said.as_ref().map_or("", |s| &s.0);
    let rows = TOP_SAID + SAID * said(view).0.len().saturating_sub(2) as f32;
    let help = view.help.0.clone() + view.more.as_ref().map_or("", |more| &more.0);
    for (text, left, from, to) in [(view.crumb.as_str(), LEFT - 1.0, 20.0, 60.0), (text, LEFT - 1.0, 160.0, rows), (&help, left, top, KEYS.0 - 5.0)] {
        if !read(left, from, to).starts_with(&letters(text)) {
            out.push(format!("cut off: {text}: {}", read(left, from, to)));
        }
    }
    let size = head_size(&view.title);
    let (left, mid) = (LEFT - art::SIGN_EDGE * size, HEAD + (art::SIGN_MID - art::SIGN_BASE + art::SIGN_HIGH / 2.0) * size);
    if !all.iter().any(|p| p.text == view.title) && !large.iter().any(|p| (p.left - left).abs() < 1.5 && (p.mid - mid).abs() < 1.5) {
        out.push(format!("no title: {}", view.title));
    }
    let marks: usize = view.hints.iter().map(|h| keys(device, h.0).len()).sum();
    let there = all.iter().filter(|p| of_the_keys(p)).count();
    if there != marks + view.hints.len() + usize::from(view.place.is_some()) {
        out.push(format!("a key without its mark: {there} of {marks}, {:?}", view.hints));
    }
    out
}

/// What is wrong with the places and sizes of these.
fn wrong(all: &[Piece]) -> Vec<String> {
    /// The smallest font, and the least room between two on a line.
    const SMALLEST: f32 = 11.5;
    const GAP: f32 = 3.0;
    let mut out = Vec::new();
    for (i, p) in all.iter().enumerate() {
        let half = p.size / 2.0;
        if p.left < 0.0 || p.right > WIDE || p.mid - half < 0.0 || p.mid + half > HIGH {
            out.push(format!("outside: {p}"));
        }
        if !p.text.is_empty() && p.size < SMALLEST {
            out.push(format!("too small: {p}"));
        }
        for o in all[..i].iter().filter(|o| (o.mid - p.mid).abs() < 0.8 * (half + o.size / 2.0)) {
            if p.left < o.right + GAP && o.left < p.right + GAP {
                out.push(format!("one over the other: {o}; {p}"));
            }
        }
    }
    out
}

#[test]
fn faults_are_found() {
    let text = |left, right, mid, size| Piece { text: "text".to_owned(), left, right, mid, size };
    let beside = |other: Piece| {
        let all = wrong(&[text(400.0, 500.0, 300.0, 20.0), other]);
        all.iter().map(|fault| fault.split(':').next().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!((beside(text(504.0, 600.0, 300.0, 20.0)), beside(text(450.0, 600.0, 318.0, 20.0))), (vec![], vec![]));
    assert_eq!(beside(text(501.0, 600.0, 305.0, 20.0)), ["one over the other"]);
    assert_eq!(beside(text(1000.0, 1085.0, 300.0, 20.0)), ["outside"]);
    assert_eq!(beside(text(504.0, 600.0, 300.0, 11.0)), ["too small"]);
    // A view as a whole: without faults, and with a help that is much too long for its place.
    WINDOW.set(Some((1920.0, 1080.0)));
    crate::art::tests::AT_ONCE.set(true);
    let (api, stand) = (crate::vh::fake::api(), Stand { size: 1.0, place: 0, alpha: 255 });
    let of = |help: String| {
        let view = View { title: "Brake".to_owned(), help: (help, None), hints: vec![(Use::Sections, "Section".to_owned())], ..View::default() };
        faults(&api, stand, Device::PlayStation, &view)
    };
    assert_eq!(of("A help.".to_owned()), [""; 0]);
    // It ends at the same place, and does not fit between that and the rows.
    assert!(of("much too long ".repeat(400)).iter().any(|fault| fault.starts_with("cut off: much too long")));
}

#[test]
fn many_rows_fit_and_the_rest_scrolls() {
    assert_eq!([5, 9, 11, 12, 168].map(|n| fits(n, false, false)), [5, 9, 11, 11, 11]);
    assert_eq!([5, 9, 11].map(|n| fits(n, true, false)), [5, 9, 9]);
    assert_eq!(fits(12, false, true), 6);
}

#[test]
fn widths_are_those_of_the_font() {
    // The font of the menu; and the other one, for texts with letters that the former lacks.
    crate::settings::reset();
    assert_eq!(own("Snow"), Some(wide("Snow")));
    assert!(own("Snow\u{017F}").is_none() && (wide("Snow\u{017F}") - wide("\u{017F}") - 2.51).abs() < 0.02);
    assert!((wide("\u{0142}\u{017F}") - (72.0 + 90.0) / 250.0).abs() < 0.001);
    assert!(wide("\u{96EA}") > 0.9);
}

#[test]
fn texts_flow_into_lines() {
    let lines = |text: &str, room: f32| flow(text, 10.0, room);
    assert_eq!(lines("one two three", 1000.0), ["one two three"]);
    assert_eq!(lines("one two three", 45.0), ["one two", "three"]);
    assert_eq!(lines("one|two three", 1000.0), ["one", "two three"]);
    assert_eq!(lines("unbreakable word", 20.0), ["unbreakable", "word"]);
    assert_eq!(lines("雪が降る。雪", 41.0), ["雪が降", "る。雪"]);
    assert_eq!(lines("", 10.0), [""; 0]);
}

/// The rows of every kind, the lines above them and the resistance below: where they stand, and in which colour.
#[test]
fn rows_of_every_kind_have_their_place() {
    WINDOW.set(Some((1920.0, 1080.0)));
    crate::art::tests::AT_ONCE.set(true);
    let api = crate::vh::fake::api();
    let stand = Stand { size: 1.0, place: 0, alpha: 255 };
    let checked = |view: &View| {
        assert_eq!(faults(&api, stand, Device::Keyboard, view), [""; 0]);
        drawn(&api, stand, Device::Keyboard, view)
    };
    let row = |label: &str, kind| Line { label: label.to_owned(), value: format!("{label}'s"), kind, ..Line::default() };
    let mut view = View { column: 186.0, rows: [("One", Kind::Heading), ("Two", Kind::Choice), ("Three", Kind::Inset), ("Four", Kind::Clash)].map(|(label, kind)| row(label, kind)).to_vec(), sel: Some(3), ..View::default() };
    let all = checked(&view);
    let of = |text: &str| all.iter().find(|p| p.text == text).cloned();
    let [one, two, three] = ["One", "Two", "Three"].map(|text| of(text).unwrap());
    assert!(of("One's").is_none() && one.size < two.size && (one.left - two.left).abs() < 1.0 && (three.left - two.left - INSET).abs() < 1.0);
    // The colour of a text.
    let calls = |view: &View| calls(&api, stand, Device::Keyboard, view);
    let colour = |view: &View, text: &str| calls(view).iter().rev().find(|line| line.ends_with(&format!(" {text}"))).map(|line| line.split(' ').nth(5).unwrap()[..6].to_owned());
    assert_eq!(["Two's", "Four's", "One"].map(|text| colour(&view, text)), ["c4c8d4", "ffe27a", "4fe3e0"].map(|rgb| Some(rgb.to_owned())));
    view.sel = Some(1);
    assert_eq!(["Two's", "Four's"].map(|text| colour(&view, text)), ["ffffff", "ffc65c"].map(|rgb| Some(rgb.to_owned())));
    // A sample; that of a row without effect is half as strong; and a frame has four sides.
    let rects = |view: &View, rgb: &str| calls(view).iter().filter(|line| line.starts_with('R') && line.ends_with(&format!(" {rgb}ff"))).count();
    let sample = |sample, asleep| Line { sample: Some(sample), asleep, ..row("Five", Kind::Choice) };
    view.sel = None;
    view.rows = vec![sample(Sample::Colour(0x12_34_56), false), sample(Sample::Colour(0xAB_CD_EF), true)];
    assert_eq!((rects(&view, "123456"), rects(&view, "abcdef"), rects(&view, "5c6d83"), half(0xAB_CD_EF, BACK)), (1, 0, 1, 0x5C_6D_83));
    view.rows = vec![sample(Sample::Frame, false)];
    assert_eq!(rects(&view, "c4c8d4"), 4);
    // A second line below a label, or two where it is long, and up to six above the rows, which then begin lower: the lines
    // above, the place of the first label, the distance of the two, and the lines below the second one.
    let long = "a text that is much too long for one line of the panel, as it goes on and on until there is no more room for it, and then a little further";
    let tall = |lines: usize, unders: [&str; 2]| {
        let said = Some((vec!["said"; lines].join("|"), Tone::Text));
        let rows = unders.map(|under| Line { under: under.to_owned(), ..row("Six", Kind::Plain) }).to_vec();
        let view = View { column: 186.0, rows, said, ..View::default() };
        let all = if lines > 6 { drawn(&api, stand, Device::Keyboard, &view) } else { checked(&view) };
        let rows: Vec<f32> = all.iter().filter(|p| p.text == "Six").map(|p| p.mid).collect();
        (all.iter().filter(|p| p.text == "said").count(), rows[0].round(), (rows[1] - rows[0]).round(), all.iter().filter(|p| p.mid > rows[1] + 5.0).count())
    };
    assert_eq!([2, 4, 9].map(|lines| tall(lines, ["short"; 2])), [(2, 246.0, 84.0, 1), (4, 292.0, 84.0, 1), (6, 338.0, 84.0, 1)]);
    assert_eq!(tall(1, ["short", long]), (1, 246.0, 106.0, 2));
    // The lamps of a column by the resistance, in half steps: how many are half lit, and how many are between that and unlit;
    // where the trigger is pulled, all of the former are lit.
    let lamps = |force: u8, pulled: Option<f32>| {
        let view = View { column: 186.0, graph: Some(Graph { force: [force; 10], pulled, ..Graph::default() }), ..View::default() };
        let count = |of: [u32; 2]| of.map(|rgb| rects(&view, &format!("{rgb:06x}"))).iter().sum::<usize>() / 10;
        (count([LOWER[0], UPPER[0]]), count([LOWER[1], UPPER[1]]), count([half(LOWER[1], LOWER[2]), half(UPPER[1], UPPER[2])]))
    };
    assert_eq!([0, 1, 2, 5, 16].map(|force| lamps(force, None)), [(0, 0, 0), (0, 1, 1), (0, 2, 0), (0, 3, 1), (0, 9, 0)]);
    assert_eq!([0, 4, 16].map(|force| lamps(force, Some(1.0)).0), [1, 3, 9]);
}

/// The bars of a scale are narrower beside a long label, and there are none beside one that leaves no room for them.
#[test]
fn bars_take_the_room_beside_the_label() {
    let api = crate::vh::fake::api();
    // One unit is one pixel.
    let stand = Stand { size: 1.0 / SCALE, place: 0, alpha: 255 };
    WINDOW.set(Some((2000.0, 1000.0)));
    let bars = |letters: usize, many: usize| {
        let row = Line { label: "n".repeat(letters), value: "On".to_owned(), kind: Kind::Choice, scale: Some((1, many)), ..Line::default() };
        let all = calls(&api, stand, Device::Keyboard, &View { column: 186.0, rows: vec![row], ..View::default() });
        let bar = |line: &&String| line.starts_with('R') && [LIT, UNLIT].iter().any(|rgb| line.ends_with(&format!(" {rgb:06x}ff")));
        all.iter().filter(bar).map(|line| (line.split(' ').nth(4).unwrap().parse::<f32>().unwrap() * 2000.0).round()).collect::<Vec<_>>()
    };
    for (letters, wide) in [(10, 10.0), (17, 7.0), (20, 4.0)] {
        assert_eq!(bars(letters, 10), [wide; 10]);
    }
    for (letters, wide) in [(20, 18.0), (22, 12.0)] {
        assert_eq!(bars(letters, 3), [wide; 3]);
    }
    assert_eq!((bars(22, 10), bars(23, 3), bars(3, 0)), (vec![], vec![], vec![]));
}

/// The tube beside the sections shines in the colour of the light bar, less for a dark one, and not at all without one.
#[test]
fn the_tube_has_the_colour_of_the_light_bar() {
    let api = crate::vh::fake::api();
    let stand = Stand { size: 1.0 / SCALE, place: 0, alpha: 255 };
    WINDOW.set(Some((2000.0, 1000.0)));
    // The light around it: how many strips there are, and how solid all of them are together; and the colour of the tube itself.
    let shines = |light: Option<u32>| {
        let all = calls(&api, stand, Device::Keyboard, &View { light, ..View::default() });
        let rgb = format!("{:06x}", light.unwrap_or(0));
        let ends = |line: &String| line.rsplit(' ').next().unwrap().to_owned();
        let strips: Vec<u32> = all.iter().filter(|line| line.starts_with('R')).map(ends).filter(|end| end.starts_with(&rgb) && !end.ends_with("ff")).map(|end| u32::from_str_radix(&end[6..], 16).unwrap()).collect();
        let size = |line: &&String, n: usize| line.split(' ').nth(n).unwrap().parse::<f32>().unwrap();
        let tube = all.iter().find(|line| line.starts_with('R') && (size(line, 4) * 2000.0 - TUBE).abs() < 0.6 && size(line, 5) > 0.6 && size(line, 3) > 0.01).map(ends);
        (strips.len(), strips.iter().sum::<u32>(), tube.unwrap())
    };
    let [red, dark] = [Some(0xFF_20_20), Some(0x40_08_08)].map(shines);
    assert!(red.0 > 30 && dark.0 > 20 && red.1 > 3 * dark.1, "{red:?} {dark:?}");
    assert_eq!((shines(None).0, shines(None).2, shines(Some(0)).2), (0, format!("{GLASS:06x}ff"), format!("{GLASS:06x}ff")));
    assert!(red.2.starts_with("ff") && red.2 != dark.2);
}

/// The panel is within the window at every place, in windows of every shape.
#[test]
fn the_panel_is_in_the_window() {
    let api = crate::vh::fake::api();
    for window in [(1920.0, 1080.0), (3440.0, 1440.0), (1280.0, 960.0), (1280.0, 800.0), (5120.0, 1440.0), (800.0, 600.0)] {
        for (size, place) in (0..5).flat_map(|p| [0.7, 1.0, 1.3].map(|s| (s, p))) {
            let pen = Pen::new(&api, Stand { size, place, alpha: 255 }, window);
            assert!(pen.x >= 0.0 && pen.y >= 0.0, "{window:?} {size} {place}");
            assert!(pen.x + WIDE * pen.k <= window.0 + 1.0 && pen.y + HIGH * pen.k <= window.1 + 1.0, "{window:?} {size} {place}");
        }
    }
}

/// A value that is not the default has a colour of its own, on the selected row as on the others, and there a plate behind it.
#[test]
fn a_changed_value_has_its_own_colour_on_every_row() {
    let api = crate::vh::fake::api();
    WINDOW.set(Some((1920.0, 1080.0)));
    // The value's colour, and whether there is a plate.
    let shown = |kind: Kind, changed: bool, sel: bool| {
        let row = Line { label: "Label".to_owned(), value: "Value".to_owned(), kind, changed, ..Line::default() };
        let view = View { rows: vec![row], sel: sel.then_some(0), column: 186.0, ..View::default() };
        let all = calls(&api, Stand { size: 1.0, place: 0, alpha: 128 }, Device::Keyboard, &view);
        // The last one: its shadow is drawn before it.
        let value = all.iter().rfind(|l| l.starts_with('T') && l.ends_with(" Value")).unwrap();
        let plate = all.iter().any(|l| l.starts_with('R') && l.ends_with(&format!(" {BACK:06x}ff")));
        (value.split(' ').nth(5).unwrap().to_owned(), plate)
    };
    let cyan = format!("{:06x}ff", Tone::Cyan.rgb());
    for (kind, sel) in [Kind::Choice, Kind::Opens, Kind::Plain].into_iter().flat_map(|k| [(k, false), (k, true)]) {
        let (as_at_first, plate) = shown(kind, false, sel);
        assert!(as_at_first != cyan && !plate, "{kind:?}, selected: {sel}");
        assert_eq!(shown(kind, true, sel), (cyan.clone(), sel), "{kind:?}, selected: {sel}");
    }
}

/// The picture without the menu has to be ViceHook's last one before the title pauses itself; a title that runs on shows the menu again.
#[test]
fn the_menu_is_gone_before_the_title_is_paused() {
    let since = AtomicU64::new(0);
    let shows = |front, held, now| shows(&since, front, held, now);
    assert_eq!([shows(true, false, 1000), shows(true, true, 1030), shows(true, true, 9000), shows(true, false, 9030)], [true, false, false, true]);
    assert_eq!([shows(false, true, 10_000), shows(false, false, 10_030), shows(false, false, 10_000 + BEHIND)], [false; 3]);
    assert!(shows(false, false, 10_030 + BEHIND) && !shows(false, true, 10_060 + BEHIND) && shows(true, false, 12_000));
    assert!(!shows(false, false, 13_000), "each time anew");
}

/// Only while the menu is in it, the window in which ViceHook goes on showing its last picture is moved out of sight, by another thread.
#[cfg(windows)]
#[test]
fn the_last_picture_is_moved_out_of_sight() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let (none, class) = (std::ptr::null_mut(), windows_sys::core::w!("ViceHookOverlay"));
    // SAFETY: a window of this test.
    unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), lpszClassName: class, ..std::mem::zeroed() });
        let how = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let window = CreateWindowExW(how, class, std::ptr::null(), WS_POPUP, 10, 20, 300, 200, none, none, none, std::ptr::null());
        if window.is_null() {
            eprintln!("no screen here");
            return;
        }
        for (is, to) in [(false, (10, 20, 310)), (true, (OUTSIDE, OUTSIDE, OUTSIDE + 300))] {
            super::drawn(is);
            std::thread::spawn(out_of_sight).join().unwrap();
            let mut message = std::mem::zeroed();
            while PeekMessageW(&mut message, none, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            let mut r = RECT::default();
            GetWindowRect(window, &mut r);
            assert_eq!((r.left, r.top, r.right), to, "{is}");
        }
        super::drawn(false);
        DestroyWindow(window);
    }
}
