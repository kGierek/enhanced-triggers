//! The pictures of the menu. ViceHook scales a picture without filtering it down, so each one is made at the size it is
//! shown in, once: on a thread of its own, into a PNG file, whose path ViceHook gets. The files are kept in the temporary
//! folder and used again by the next start.
//! [`files`] has the small ones. Titles and the names of the sections are neon signs, drawn from the outlines of a font, and so is the
//! picture on the wall beside them ([`signs`]). The other texts
//! have fonts of their own, too ([`rows_font`]), which ViceHook draws.

mod files;
mod signs;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, MutexGuard, Once, OnceLock};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, SystemTime};

use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

use crate::settings;
use crate::vh::Api;
use files::FILES;

/// A picture to show.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Picture {
    /// A file of `src/art` by its name, and whether it is mirrored.
    File(&'static str, bool),
    /// The wall at the left of the menu with the sign of this section, and whether it is mirrored.
    Wall(&'static str, bool),
    /// This text as a neon sign, and whether it is lit.
    Sign(String, bool),
}

/// The pictures on the wall, in the order of the sections.
pub(crate) const SCENES: [&str; 4] = [signs::SIGNS[0].0, signs::SIGNS[1].0, signs::SIGNS[2].0, signs::SIGNS[3].0];

/// A picture that can be drawn: its number in ViceHook, and its size in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Image {
    pub texture: i32,
    pub wide: u32,
    pub high: u32,
}

/// The size of the wall in units of the panel.
pub(crate) const WALL: (f32, f32) = (316.0, 750.0);
/// The rounding of its corners at the left, which are those of the panel, in parts of its height.
const ROUND: f32 = 6.0 / 750.0;

/// The picture of a sign in parts of the font's size: the space left and right of the text, which its light needs, the distance of the
/// baseline from the top, and the whole height.
pub(crate) const SIGN_EDGE: f32 = 0.50;
pub(crate) const SIGN_BASE: f32 = 1.38;
pub(crate) const SIGN_HIGH: f32 = 2.05;
/// The middle of its capital letters above the baseline.
pub(crate) const SIGN_MID: f32 = 0.35;

/// A lit sign: its light from the outside in, each as the reach (parts of the font's size), the strength and the colour, then the tube.
const LIGHT: [(f32, f32, [f32; 3]); 3] = [(0.22, 2.0, [255.0, 25.0, 135.0]), (0.080, 1.5, [255.0, 45.0, 149.0]), (0.024, 1.3, [255.0, 95.0, 176.0])];
const TUBE: [f32; 3] = [255.0, 234.0, 245.0];
/// One that is not lit: the glass, and the shadow around it.
const GLASS: [f32; 3] = [150.0, 143.0, 181.0];
const SHADE: (f32, f32, [f32; 3]) = (0.040, 1.0, [5.0, 4.0, 12.0]);

/// Tilt Neon without its axes, with the Latin letters only and a kerning table (OFL, see THIRD-PARTY.txt).
const FONT: &[u8] = include_bytes!("art/title.ttf");

static FACE: LazyLock<Option<Face<'static>>> = LazyLock::new(|| Face::parse(FONT, 0).ok());

/// Whether the font of the signs has every letter of `text`.
pub(crate) fn writes(text: &str) -> bool {
    FACE.as_ref().is_some_and(|f| text.chars().all(|c| f.glyph_index(c).is_some()))
}

/// The width of `text` in that font, in parts of the font's size.
pub(crate) fn sign_width(text: &str) -> f32 {
    FACE.as_ref().map_or(0.0, |face| placed(face, text).1)
}

/// The fonts of all other texts, in the order of the option for them. They have the Latin letters only, without kerning, and their capital
/// letters, lines and baselines are those of the font that ViceHook uses otherwise (OFL, see THIRD-PARTY.txt).
const ROWS: [&[u8]; 3] = [include_bytes!("art/rows-round.ttf"), include_bytes!("art/rows-poster.ttf"), include_bytes!("art/rows-deco.ttf")];

static ROWS_FACES: LazyLock<[Option<Face<'static>>; ROWS.len()]> = LazyLock::new(|| ROWS.map(|font| Face::parse(font, 0).ok()));

/// Whether ViceHook has these fonts.
static HAS_ROWS: [AtomicBool; ROWS.len()] = [const { AtomicBool::new(cfg!(test)) }; ROWS.len()];

/// The selected one.
fn selected() -> usize {
    usize::from(settings::value(settings::FONT)).min(ROWS.len() - 1)
}

/// The number that ViceHook has given to the selected font. None: it knows no fonts from files, or cannot read this one.
pub(crate) fn rows_font(api: &Api) -> Option<i32> {
    static NUMBERS: [OnceLock<Option<i32>>; ROWS.len()] = [const { OnceLock::new() }; ROWS.len()];
    if !api.has_fonts() {
        return None;
    }
    let n = selected();
    *NUMBERS[n].get_or_init(|| {
        let number = rows_file(&std::env::temp_dir().join(crate::NAME), ROWS[n]).and_then(|path| path.to_str().map(|path| api.font(path))).filter(|n| *n >= 0);
        HAS_ROWS[n].store(number.is_some(), Relaxed);
        if number.is_none() {
            tracing::warn!("menu: its font {n} could not be loaded");
        }
        number
    })
}

/// The place of the selected font, if ViceHook has it.
pub(crate) fn rows_there() -> Option<usize> {
    Some(selected()).filter(|&n| HAS_ROWS[n].load(Relaxed))
}

/// The file with this font, which is named by its content.
fn rows_file(dir: &Path, font: &[u8]) -> Option<PathBuf> {
    let _ = std::fs::create_dir_all(dir);
    let sum = font.iter().fold(0xCBF2_9CE4_8422_2325u64, |sum, &b| (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
    let path = dir.join(format!("rows-{sum:016x}.ttf"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() == font.len() as u64) {
        let _ = std::fs::File::options().append(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        return Some(path);
    }
    let part = path.with_extension("part");
    std::fs::write(&part, font).ok()?;
    std::fs::rename(&part, &path).ok()?;
    Some(path)
}

/// The width of `text` in the selected font, in parts of the font's size. None: the text is not drawn in it, as it lacks a letter of it, or
/// as ViceHook does not have it.
pub(crate) fn rows_width(text: &str) -> Option<f32> {
    let face = ROWS_FACES[rows_there()?].as_ref()?;
    let wide = text.chars().map(|c| Some(f32::from(face.glyph_hor_advance(face.glyph_index(c)?)?))).sum::<Option<f32>>()?;
    Some(wide / f32::from(face.units_per_em()))
}

/// The glyphs of `text` with their places, and its width, in parts of the font's size.
fn placed(face: &Face, text: &str) -> (Vec<(GlyphId, f32)>, f32) {
    let unit = f32::from(face.units_per_em());
    let closer = |a: GlyphId, b: GlyphId| {
        let tables = face.tables().kern.into_iter().flat_map(|k| k.subtables);
        tables.filter(|t| t.horizontal).find_map(|t| t.glyphs_kerning(a, b)).map_or(0.0, f32::from)
    };
    let (mut out, mut x, mut last) = (Vec::new(), 0.0, None);
    for id in text.chars().filter_map(|c| face.glyph_index(c)) {
        x += last.map_or(0.0, |l| closer(l, id)) / unit;
        out.push((id, x));
        x += face.glyph_hor_advance(id).map_or(0.0, f32::from) / unit;
        last = Some(id);
    }
    (out, x)
}

// ---- What there is ----------------------------------------------------------

enum State {
    Making,
    /// The file is written; ViceHook does not know it yet.
    Made(PathBuf, u32, u32),
    Ready(Image),
    Failed,
}

type Key = (Picture, u32);

#[derive(Default)]
struct Shelf {
    all: HashMap<Key, State>,
    todo: VecDeque<Key>,
    /// The thread that makes them, and whether it still takes what is in `todo`: it ends when nothing is left.
    worker: Option<JoinHandle<()>>,
    working: bool,
    /// Pixels of one unit of the panel, see [`scaled`].
    scale: f32,
}

static SHELF: LazyLock<Mutex<Shelf>> = LazyLock::new(Mutex::default);

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(|e| e.into_inner())
}

/// The panel is drawn with this many pixels to one of its units. After a change, as the window or the panel gets another size, what
/// still waits to be made is no longer needed.
pub(crate) fn scaled(scale: f32) {
    // The tests of other modules draw at many scales at the same time.
    if !cfg!(test) {
        shelf().scaled(scale);
    }
}

/// `picture` at a height of `high` pixels. While it is being made, the closest other height that there is, to be scaled:
/// its size is then that of the one asked for. `None` without any, and where it cannot be shown.
pub(crate) fn get(api: &Api, picture: &Picture, high: u32) -> Option<Image> {
    if high == 0 || high > 4096 || !api.has_images() {
        return None;
    }
    #[cfg(test)]
    if tests::AT_ONCE.get() {
        return tests::at_once(picture, high);
    }
    let mut shelf = shelf();
    let key = (picture.clone(), high);
    match shelf.all.get(&key) {
        Some(&State::Ready(image)) => return Some(image),
        Some(State::Made(path, wide, high)) => {
            let (wide, high) = (*wide, *high);
            let texture = path.to_str().map_or(-1, |p| api.texture(p));
            let image = Image { texture, wide, high };
            shelf.all.insert(key, if texture < 0 { State::Failed } else { State::Ready(image) });
            return (texture >= 0).then_some(image);
        }
        Some(State::Failed) => return None,
        Some(State::Making) => {}
        None => {
            shelf.all.insert(key.clone(), State::Making);
            shelf.todo.push_back(key);
            shelf.start();
        }
    }
    shelf.near(picture, high)
}

/// Whether `picture` is being made at this height, so that [`get`] will have it soon.
pub(crate) fn coming(api: &Api, picture: &Picture, high: u32) -> bool {
    api.has_images() && matches!(shelf().all.get(&(picture.clone(), high)), Some(State::Making | State::Made(..)))
}

impl Shelf {
    fn scaled(&mut self, scale: f32) {
        if self.scale != scale {
            self.scale = scale;
            for key in self.todo.drain(..) {
                self.all.remove(&key);
            }
        }
    }

    /// Starts the thread, unless it runs.
    fn start(&mut self) {
        if self.working && self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        // One that has nothing left to do ends at once, without this lock.
        if let Some(last) = self.worker.take() {
            let _ = last.join();
        }
        self.worker = Builder::new().name("menu-art".into()).spawn(work).ok();
        self.working = self.worker.is_some();
    }

    fn near(&self, picture: &Picture, high: u32) -> Option<Image> {
        let ready = self.all.iter().filter_map(|((of, _), state)| match state {
            State::Ready(image) if of == picture => Some(image),
            _ => None,
        });
        let near = ready.min_by_key(|image| image.high.abs_diff(high))?;
        Some(Image { wide: (near.wide * high + near.high / 2) / near.high, high, ..*near })
    }
}

/// Makes what is to be made, one after the other.
fn work() {
    let dir = std::env::temp_dir().join(crate::NAME);
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let _ = std::fs::create_dir_all(&dir);
        clear(&dir);
    });
    let next = || {
        let mut shelf = shelf();
        let key = shelf.todo.pop_front();
        shelf.working = key.is_some();
        key
    };
    while let Some(key) = next() {
        let made = make(&dir, &key.0, key.1);
        if made.is_none() {
            tracing::warn!("menu: {:?} at {} px could not be made", key.0, key.1);
        }
        shelf().all.insert(key, made.map_or(State::Failed, |(path, wide, high)| State::Made(path, wide, high)));
    }
}

/// Waits until that thread has ended, so that this library can be unloaded. Nothing may be asked for afterwards.
#[allow(dead_code)]
pub(crate) fn join() {
    let mut shelf = shelf();
    shelf.todo.clear();
    let worker = shelf.worker.take();
    drop(shelf);
    if let Some(worker) = worker {
        let _ = worker.join();
    }
}

/// Removes files that no start has made or used for a month.
fn clear(dir: &Path) {
    const MONTH: Duration = Duration::from_secs(30 * 24 * 3600);
    let old = |t: SystemTime| t.elapsed().is_ok_and(|age| age > MONTH);
    for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if file.metadata().and_then(|m| m.modified()).is_ok_and(old) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// The file of `picture` at this height, with its size: an earlier one of the same content, or a new one.
fn make(dir: &Path, picture: &Picture, high: u32) -> Option<(PathBuf, u32, u32)> {
    // The number stands for the way in which signs are drawn.
    let how = format!("6 {high} {picture:?}");
    let of = match picture {
        Picture::File(name, _) => file(name)?,
        Picture::Wall(..) | Picture::Sign(..) => &[],
    };
    // Named by all that decides what is in it (two sums as FNV-1a makes them).
    let sum = |from: u64| how.as_bytes().iter().chain(of).fold(from, |sum, &b| (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
    let path = dir.join(format!("{:016x}{:016x}.png", sum(0xCBF2_9CE4_8422_2325), sum(0x6C62_272E_07BB_0142)));
    // Written under another name first, so that a file with this name is a whole one.
    if let Some((wide, high)) = std::fs::read(&path).ok().as_deref().and_then(size_of_png) {
        let _ = std::fs::File::options().append(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        return Some((path, wide, high));
    }
    let drawn = match picture {
        Picture::File(name, mirrored) => {
            let from = read_png(file(name)?)?;
            let wide = ((from.wide * high) as f32 / from.high as f32).round().max(1.0) as u32;
            let mut to = from.scaled(wide, high);
            if *mirrored {
                to.mirror();
            }
            to
        }
        Picture::Wall(name, mirrored) => {
            let mut to = wall(name, high)?;
            to.round_left(ROUND * high as f32);
            if *mirrored {
                to.mirror();
            }
            to
        }
        Picture::Sign(text, lit) => sign(text, *lit, high)?,
    };
    let part = path.with_extension("part");
    std::fs::write(&part, write_png(&drawn)).ok()?;
    std::fs::rename(&part, &path).ok()?;
    Some((path, drawn.wide, drawn.high))
}

fn file(name: &str) -> Option<&'static [u8]> {
    FILES.iter().find(|f| f.0 == name).map(|f| f.1)
}

// ---- Pixels -----------------------------------------------------------------

/// Red, green and blue times alpha, and alpha, all from 0 to 255.
type Pixel = [f32; 4];

struct Bitmap {
    wide: u32,
    high: u32,
    pixels: Vec<Pixel>,
}

impl Bitmap {
    fn new(wide: u32, high: u32) -> Self {
        Self { wide, high, pixels: vec![[0.0; 4]; (wide * high) as usize] }
    }

    /// Lays a colour over what is there, as solid as `cover` says for each pixel.
    fn lay(&mut self, rgb: [f32; 3], cover: impl Iterator<Item = f32>) {
        for (p, a) in self.pixels.iter_mut().zip(cover) {
            let a = a.clamp(0.0, 1.0);
            (0..4).for_each(|k| p[k] += (rgb.get(k).copied().unwrap_or(255.0) - p[k]) * a);
        }
    }

    fn mirror(&mut self) {
        self.pixels.chunks_exact_mut(self.wide as usize).for_each(<[_]>::reverse);
    }

    /// Takes away what lies outside the rounded corners at the left.
    fn round_left(&mut self, round: f32) {
        let reach = (round.ceil() as u32).min(self.wide).min(self.high);
        for (y, x) in (0..reach).flat_map(|y| (0..reach).map(move |x| (y, x))) {
            let (dx, dy) = (round - x as f32 - 0.5, round - y as f32 - 0.5);
            let inside = if dx > 0.0 && dy > 0.0 { (round + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) } else { 1.0 };
            for y in [y, self.high - 1 - y] {
                self.pixels[(y * self.wide + x) as usize].iter_mut().for_each(|c| *c *= inside);
            }
        }
    }

    /// The same picture in another size. Each new pixel is the mean of the area it covers.
    fn scaled(&self, wide: u32, high: u32) -> Self {
        let mut rows = Self::new(wide, self.high);
        for (x, parts) in shares(self.wide, wide).enumerate() {
            for y in 0..self.high as usize {
                let row = &self.pixels[y * self.wide as usize..];
                rows.pixels[y * wide as usize + x] = mean(&parts, |i| row[i]);
            }
        }
        let mut out = Self::new(wide, high);
        for (y, parts) in shares(self.high, high).enumerate() {
            for x in 0..wide as usize {
                out.pixels[y * wide as usize + x] = mean(&parts, |i| rows.pixels[i * wide as usize + x]);
            }
        }
        out
    }
}

/// For each of `to` pixels in a row, which of `from` pixels it covers and how much of each. Enlarged, it takes the nearest.
fn shares(from: u32, to: u32) -> impl Iterator<Item = Vec<(usize, f32)>> {
    let step = from as f32 / to as f32;
    (0..to).map(move |i| {
        let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
        let last = from as usize - 1;
        (a as usize..=(b.ceil() as usize).saturating_sub(1).min(last))
            .map(|p| (p, (b.min(p as f32 + 1.0) - a.max(p as f32)).max(0.0)))
            .collect()
    })
}

fn mean(parts: &[(usize, f32)], at: impl Fn(usize) -> Pixel) -> Pixel {
    let whole = parts.iter().map(|p| p.1).sum::<f32>().max(f32::EPSILON);
    let mut out = [0.0; 4];
    for &(i, share) in parts {
        let p = at(i);
        (0..4).for_each(|k| out[k] += p[k] * share / whole);
    }
    out
}

/// The outline of a glyph as straight lines, in pixels.
struct Outline {
    lines: Vec<[f32; 4]>,
    start: (f32, f32),
    at: (f32, f32),
    /// The glyph's place, and the pixels of one of the font's units.
    x: f32,
    base: f32,
    k: f32,
}

impl Outline {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.k, self.base - y * self.k)
    }
    fn to(&mut self, to: (f32, f32)) {
        self.lines.push([self.at.0, self.at.1, to.0, to.1]);
        self.at = to;
    }
    /// A curve in short lines: `on` gives its points, from 0 to 1.
    fn curve(&mut self, on: impl Fn(f32) -> (f32, f32)) {
        const PARTS: u8 = 12;
        (1..=PARTS).for_each(|i| self.to(on(f32::from(i) / f32::from(PARTS))));
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.place(x, y);
        self.start = self.at;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.to(self.place(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.place(x1, y1), self.place(x, y));
        self.curve(|t| {
            let [p, q, r] = [(1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t];
            (a.0 * p + b.0 * q + c.0 * r, a.1 * p + b.1 * q + c.1 * r)
        });
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.at, self.place(x1, y1), self.place(x2, y2), self.place(x, y));
        self.curve(|t| {
            let u = 1.0 - t;
            let [p, q, r, s] = [u * u * u, 3.0 * t * u * u, 3.0 * t * t * u, t * t * t];
            (a.0 * p + b.0 * q + c.0 * r + d.0 * s, a.1 * p + b.1 * q + c.1 * r + d.1 * s)
        });
    }
    fn close(&mut self) {
        self.to(self.start);
    }
}

/// Lays an outline over `cover`, which has for each pixel how much of it is covered. A point is inside where the outline
/// winds around it.
fn fill(lines: &[[f32; 4]], cover: &mut [f32], wide: usize) {
    /// The heights at which each row of pixels is looked at.
    const PER_ROW: usize = 16;
    let high = cover.len() / wide;
    let ys = lines.iter().flat_map(|l| [l[1], l[3]]);
    let (top, bottom) = ys.fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
    let mut crossed: Vec<(f32, i32)> = Vec::new();
    for y in top.max(0.0) as usize..(bottom.ceil().max(0.0) as usize).min(high) {
        let mut row = vec![0.0f32; wide];
        for i in 0..PER_ROW {
            let at = y as f32 + (i as f32 + 0.5) / PER_ROW as f32;
            crossed.clear();
            crossed.extend(lines.iter().filter(|l| (l[1] <= at) != (l[3] <= at)).map(|&[x0, y0, x1, y1]| (x0 + (at - y0) * (x1 - x0) / (y1 - y0), if y1 > y0 { 1 } else { -1 })));
            crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut wound, mut from) = (0, 0.0);
            for &(x, way) in &crossed {
                if wound == 0 {
                    from = x;
                }
                wound += way;
                if wound == 0 {
                    let (a, b) = (from.clamp(0.0, wide as f32), x.clamp(0.0, wide as f32));
                    (a as usize..b.ceil() as usize).for_each(|p| row[p] += (b.min(p as f32 + 1.0) - a.max(p as f32)) / PER_ROW as f32);
                }
            }
        }
        for (all, one) in cover[y * wide..].iter_mut().zip(row) {
            *all = 1.0 - (1.0 - *all) * (1.0 - one.clamp(0.0, 1.0));
        }
    }
}

/// `cover` spread over about `reach` pixels in each direction: three times the mean of a window, along the rows and along the columns.
fn spread(cover: &[f32], wide: usize, reach: f32) -> Vec<f32> {
    let half = (reach.round() as usize).max(1);
    let share = 1.0 / (2 * half + 1) as f32;
    let mut all = cover.to_vec();
    let mut line = Vec::new();
    let mut smooth = |all: &mut [f32], from: usize, step: usize, many: usize| {
        line.clear();
        line.extend((0..many).map(|i| all[from + i * step]));
        let mut sum: f32 = line.iter().take(half).sum();
        for i in 0..many {
            sum += line.get(i + half).copied().unwrap_or(0.0) - if i > half { line[i - half - 1] } else { 0.0 };
            all[from + i * step] = sum * share;
        }
    };
    let high = cover.len() / wide;
    for _ in 0..3 {
        (0..high).for_each(|y| smooth(&mut all, y * wide, 1, wide));
        (0..wide).for_each(|x| smooth(&mut all, x, wide, high));
    }
    all
}

/// Lays lines of this width over `cover`, with round ends. A line without a length is a round spot.
fn stroke(lines: &[[f32; 4]], width: f32, cover: &mut [f32], wide: usize) {
    let (high, reach) = (cover.len() / wide, width / 2.0 + 1.0);
    let along = |a: f32, b: f32, all: usize| (a.min(b) - reach).max(0.0) as usize..((a.max(b) + reach).ceil().max(0.0) as usize).min(all);
    for &[x0, y0, x1, y1] in lines {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let long = dx * dx + dy * dy;
        for y in along(y0, y1, high) {
            for x in along(x0, x1, wide) {
                let (px, py) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                let at = if long > 0.0 { ((px * dx + py * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
                let far = (px - at * dx).hypot(py - at * dy);
                let to = &mut cover[y * wide + x];
                *to = to.max((width / 2.0 + 0.5 - far).clamp(0.0, 1.0));
            }
        }
    }
}

/// The wall with the sign of this section, `high` pixels high.
fn wall(section: &str, high: u32) -> Option<Bitmap> {
    /// Its colour at the top and at the bottom, and the distance of the lines on it (units of the panel) with the strength of each of
    /// them and of its shadow.
    const PAINT: [[f32; 3]; 2] = [[23.0, 20.0, 45.0], [11.0, 10.0, 23.0]];
    const LINES: (f32, f32, f32) = (25.0, 0.045, 0.10);
    /// The light of the sign on the wall: how far it reaches to each side, and up and down, and its strength.
    const SHINES: ([f32; 2], f32) = ([270.0, 270.0], 0.27);
    /// The light around the tubes from the outside in: its reach (units of the panel) and its strength, and the width of their middle as a
    /// share of theirs.
    const HALO: [(f32, f32); 3] = [(12.0, 2.3), (5.0, 1.5), (1.6, 1.0)];
    const CORE: f32 = 0.40;
    let tubes = signs::SIGNS.iter().find(|of| of.0 == section)?.1;
    let k = high as f32 / WALL.1;
    let wide = (WALL.0 * k).round().max(1.0) as u32;
    let mut out = Bitmap::new(wide, high);
    let (thick, light) = (k.round().max(1.0) as u32, tubes[0].0.around);
    for (i, p) in out.pixels.iter_mut().enumerate() {
        let (x, y) = (i as u32 % wide, i as u32 / wide);
        let down = y as f32 / high as f32;
        let (row, line) = ((y as f32 / (LINES.0 * k)).floor(), LINES.0 * k);
        let under = y - (row * line).ceil() as u32;
        let (white, black) = if row > 0.0 && under < thick { (LINES.1, 0.0) } else if row > 0.0 && under < 2 * thick { (0.0, LINES.2) } else { (0.0, 0.0) };
        let far = ((x as f32 / k - signs::MIDDLE[0]) / SHINES.0[0]).hypot((y as f32 / k - signs::MIDDLE[1]) / SHINES.0[1]);
        let shines = SHINES.1 * (1.0 - far).max(0.0);
        *p = std::array::from_fn(|n| match n {
            3 => 255.0,
            _ => {
                let paint = PAINT[0][n] + (PAINT[1][n] - PAINT[0][n]) * down;
                let lined = (paint + (255.0 - paint) * white) * (1.0 - black);
                lined + (light[n] - lined) * shines
            }
        });
    }
    // The lines of each tube in pixels, with the sign in its place.
    let all: Vec<_> = tubes.iter().map(|tube| signs::lines(tube.2)).collect();
    let ends = |k: usize| all.iter().flatten().flat_map(move |l| [l[k], l[k + 2]]).fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
    let middle = [0, 1].map(|k| (ends(k).0 + ends(k).1) / 2.0);
    let placed = |l: &[f32; 4]| std::array::from_fn(|n| (signs::MIDDLE[n % 2] + (l[n] - middle[n % 2]) * signs::SIZE) * k);
    let mut gases: Vec<(&signs::Gas, [Vec<f32>; 2])> = Vec::new();
    for (&(gas, width, _), lines) in tubes.iter().zip(&all) {
        let lines: Vec<[f32; 4]> = lines.iter().map(placed).collect();
        let n = gases.iter().position(|of| std::ptr::eq(of.0, gas)).unwrap_or_else(|| {
            gases.push((gas, [const { Vec::new() }; 2].map(|_: Vec<f32>| vec![0.0; (wide * high) as usize])));
            gases.len() - 1
        });
        for (cover, share) in gases[n].1.iter_mut().zip([1.0, CORE]) {
            stroke(&lines, width * share * signs::SIZE * k, cover, wide as usize);
        }
    }
    for (gas, [cover, _]) in &gases {
        for (n, (reach, strong)) in HALO.into_iter().enumerate() {
            let rgb = if n + 1 < HALO.len() { gas.around } else { gas.tube };
            out.lay(rgb, spread(cover, wide as usize, reach * k).into_iter().map(|a| strong * a));
        }
    }
    for (gas, [cover, core]) in gases {
        out.lay(gas.tube, cover.into_iter());
        out.lay(gas.core, core.into_iter());
    }
    Some(out)
}

/// `text` as a neon sign, `high` pixels high in all.
fn sign(text: &str, lit: bool, high: u32) -> Option<Bitmap> {
    let face = FACE.as_ref()?;
    let size = high as f32 / SIGN_HIGH;
    let (glyphs, width) = placed(face, text);
    let wide = ((2.0 * SIGN_EDGE + width) * size).ceil().max(1.0) as u32;
    let mut cover = vec![0.0f32; (wide * high) as usize];
    for (id, x) in glyphs {
        let k = size / f32::from(face.units_per_em());
        let mut outline = Outline { lines: Vec::new(), start: (0.0, 0.0), at: (0.0, 0.0), x: (SIGN_EDGE + x) * size, base: SIGN_BASE * size, k };
        if face.outline_glyph(id, &mut outline).is_some() {
            fill(&outline.lines, &mut cover, wide as usize);
        }
    }
    let mut out = Bitmap::new(wide, high);
    let (around, tube) = if lit { (&LIGHT[..], TUBE) } else { (&[SHADE][..], GLASS) };
    for &(reach, strong, rgb) in around {
        out.lay(rgb, spread(&cover, wide as usize, reach * size).into_iter().map(|a| strong * a));
    }
    out.lay(tube, cover.into_iter());
    Some(out)
}

// ---- PNG --------------------------------------------------------------------

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];

fn be(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The size in a PNG file's header.
fn size_of_png(png: &[u8]) -> Option<(u32, u32)> {
    (png.starts_with(&PNG) && png.ends_with(b"IEND\xAE\x42\x60\x82")).then(|| Some((be(png, 16)?, be(png, 20)?)))?
}

/// A PNG with 8 bits a channel, not interlaced: with a palette, or with its colours in the pixels, with or without alpha.
fn read_png(png: &[u8]) -> Option<Bitmap> {
    let (wide, high) = size_of_png(png)?;
    // The bytes of a pixel.
    let size = match png.get(24..29)? {
        [8, 3, 0, 0, 0] => 1,
        [8, 2, 0, 0, 0] => 3,
        [8, 6, 0, 0, 0] => 4,
        _ => return None,
    };
    let (mut colours, mut alphas, mut packed) = (&[][..], &[][..], Vec::new());
    let mut at = PNG.len();
    while let Some(len) = be(png, at) {
        let data = png.get(at + 8..at + 8 + len as usize)?;
        match &png[at + 4..at + 8] {
            b"PLTE" => colours = data,
            b"tRNS" => alphas = data,
            b"IDAT" => packed.extend_from_slice(data),
            _ => {}
        }
        at += len as usize + 12;
    }
    let mut lines = decompress_to_vec_zlib(&packed).ok()?;
    let (row, high_) = (wide as usize * size, high as usize);
    if lines.len() != (row + 1) * high_ {
        return None;
    }
    for y in 0..high_ {
        let (before, now) = lines.split_at_mut(y * (row + 1));
        let up = y.checked_sub(1).map(|y| &before[y * (row + 1) + 1..]);
        let (how, now) = now[..row + 1].split_first_mut()?;
        for x in 0..row {
            let b = up.map_or(0, |u| i32::from(u[x]));
            let (a, c) = if x >= size { (i32::from(now[x - size]), up.map_or(0, |u| i32::from(u[x - size]))) } else { (0, 0) };
            let guess = match *how {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    [a, b, c].into_iter().min_by_key(|v| (p - v).abs()).unwrap_or(0)
                }
                _ => return None,
            };
            now[x] = now[x].wrapping_add(guess as u8);
        }
    }
    // Multiplied by its alpha.
    let pixel = |rgb: &[u8], a: u8| {
        let one = |k: usize| f32::from(rgb.get(k).copied().unwrap_or(0)) * f32::from(a) / 255.0;
        [one(0), one(1), one(2), f32::from(a)]
    };
    let palette: [Pixel; 256] = std::array::from_fn(|i| pixel(colours.get(i * 3..).unwrap_or_default(), alphas.get(i).copied().unwrap_or(255)));
    let of = |p: &[u8]| match size {
        1 => palette[usize::from(p[0])],
        3 => pixel(p, 255),
        _ => pixel(p, p[3]),
    };
    let pixels = lines.chunks_exact(row + 1).flat_map(|l| l[1..].chunks_exact(size).map(of)).collect();
    Some(Bitmap { wide, high, pixels })
}

/// A PNG file with 8 bits each of red, green, blue and alpha.
fn write_png(of: &Bitmap) -> Vec<u8> {
    let mut lines = Vec::with_capacity(((of.wide * 4 + 1) * of.high) as usize);
    for row in of.pixels.chunks_exact(of.wide as usize) {
        lines.push(0);
        for p in row {
            let whole = 255.0 / p[3].max(0.001);
            lines.extend([p[0] * whole, p[1] * whole, p[2] * whole, p[3]].map(|v| v.round().clamp(0.0, 255.0) as u8));
        }
    }
    let mut out = PNG.to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let from = out.len();
        out.extend(kind);
        out.extend(data);
        let sum = crc(&out[from..]);
        out.extend(sum.to_be_bytes());
    };
    let mut head = [of.wide.to_be_bytes(), of.high.to_be_bytes()].concat();
    head.extend([8, 6, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &compress_to_vec_zlib(&lines, 3));
    chunk(b"IEND", &[]);
    out
}

/// The checksum of a PNG chunk.
fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |sum, &b| (0..8).fold(sum ^ u32::from(b), |s, _| if s & 1 != 0 { s >> 1 ^ 0xEDB8_8320 } else { s >> 1 }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// Every picture is there at once, in its size but with nothing in it.
        pub(crate) static AT_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn at_once(picture: &Picture, high: u32) -> Option<Image> {
        let wide = match picture {
            Picture::File(name, _) => size_of_png(file(name)?).map(|(w, h)| ((w * high) as f32 / h as f32).round() as u32)?,
            Picture::Wall(..) => (WALL.0 * high as f32 / WALL.1).round() as u32,
            Picture::Sign(text, _) => ((2.0 * SIGN_EDGE + sign_width(text)) * high as f32 / SIGN_HIGH).ceil() as u32,
        };
        let mut files = crate::vh::fake::FILES.lock().unwrap();
        if files.is_empty() {
            files.push("none".into());
        }
        Some(Image { texture: 0, wide, high })
    }

    /// Waits until all that was asked for is made.
    pub(crate) fn settle() {
        while shelf().all.values().any(|s| matches!(s, State::Making)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("menu-art-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every file is one that can be read, keeps its shape in another size, and has something drawn in it.
    #[test]
    fn every_file_can_be_made() {
        let dir = dir("files");
        for (name, png) in FILES {
            let whole = read_png(png).unwrap_or_else(|| panic!("{name}"));
            let (path, wide, high) = make(&dir, &Picture::File(name, false), 40).unwrap();
            assert_eq!(high, 40, "{name}");
            assert!((wide as f32 / 40.0 - whole.wide as f32 / whole.high as f32).abs() < 0.02, "{name}: {wide}");
            assert_eq!(size_of_png(&std::fs::read(path).unwrap()), Some((wide, high)));
            assert!(whole.pixels.iter().any(|p| p[3] > 250.0), "{name}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_picture_made_before_is_used_again() {
        let dir = dir("again");
        let one = make(&dir, &Picture::Sign("Snow".into(), true), 120).unwrap();
        let first = std::fs::read(&one.0).unwrap();
        assert_eq!(make(&dir, &Picture::Sign("Snow".into(), true), 120).unwrap(), one);
        assert_ne!(make(&dir, &Picture::Sign("Time".into(), true), 120).unwrap().0, one.0);
        assert_ne!(make(&dir, &Picture::Sign("Snow".into(), true), 121).unwrap().0, one.0);
        // One that is cut off is made anew.
        std::fs::write(&one.0, &first[..first.len() / 2]).unwrap();
        make(&dir, &Picture::Sign("Snow".into(), true), 120).unwrap();
        assert_eq!(std::fs::read(&one.0).unwrap(), first);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn another_height_stands_in_for_one_that_is_being_made() {
        let api = crate::vh::fake::api();
        let picture = Picture::File("left", false);
        let ready = |high| {
            get(&api, &picture, high);
            settle();
            get(&api, &picture, high).unwrap()
        };
        assert!(!coming(&api, &picture, 61));
        let (small, large) = (ready(61), ready(240));
        assert!(!coming(&api, &picture, 61), "it is there");
        assert!(small.texture != large.texture && (small.high, large.high) == (61, 240));
        let shelf = shelf();
        let near = |high| shelf.near(&picture, high).unwrap();
        assert_eq!((near(62).texture, near(62).high), (small.texture, 62));
        assert_eq!((near(480).texture, near(480).high, near(480).wide), (large.texture, 480, 2 * large.wide));
        assert_eq!(shelf.near(&Picture::Sign("none of it".into(), true), 61), None);
    }

    #[test]
    fn what_waits_for_another_size_is_left_out() {
        let [waits, made] = ["left", "right"].map(|name| (Picture::File(name, false), 30));
        let mut shelf = Shelf { scale: 1.0, ..Shelf::default() };
        shelf.all.extend([(waits.clone(), State::Making), (made.clone(), State::Made("right.png".into(), 30, 30))]);
        shelf.todo.push_back(waits.clone());
        shelf.scaled(1.0);
        assert_eq!((shelf.todo.len(), shelf.all.len()), (1, 2));
        shelf.scaled(1.5);
        assert!(shelf.todo.is_empty() && !shelf.all.contains_key(&waits) && shelf.all.contains_key(&made));
    }

    /// A picture with its colours in the pixels is read as one with a palette; without alpha it is solid.
    #[test]
    fn pngs_of_each_kind_are_read() {
        let whole = read_png(file("cross").unwrap()).unwrap();
        let again = read_png(&write_png(&whole)).unwrap();
        assert_eq!((again.wide, again.high), (whole.wide, whole.high));
        assert!(whole.pixels.iter().zip(&again.pixels).all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.5)));
        // Two pixels of three bytes, the second told by its distance from the first.
        let mut solid = PNG.to_vec();
        for (kind, data) in [(b"IHDR", vec![0, 0, 0, 2, 0, 0, 0, 1, 8, 2, 0, 0, 0]), (b"IDAT", compress_to_vec_zlib(&[1, 10, 20, 30, 1, 2, 3], 6)), (b"IEND", vec![])] {
            solid.extend((data.len() as u32).to_be_bytes());
            solid.extend(kind);
            solid.extend(&data);
            solid.extend(crc(&[&kind[..], &data].concat()).to_be_bytes());
        }
        assert_eq!(read_png(&solid).unwrap().pixels, [[10.0, 20.0, 30.0, 255.0], [11.0, 22.0, 33.0, 255.0]]);
    }

    /// Each section has a sign of its own on the wall: its tubes are bright, the wall around them is dark, and it does not reach over the edges
    /// of the wall or into the names above it.
    #[test]
    fn each_wall_has_its_sign() {
        let mut all = Vec::new();
        for (name, tubes) in signs::SIGNS {
            assert!(tubes.iter().all(|tube| !signs::lines(tube.2).is_empty()), "{name}");
            let wall = wall(name, 375).unwrap();
            assert_eq!((wall.wide, wall.high), (158, 375));
            assert!(wall.pixels.iter().all(|p| p[3] == 255.0 && p.iter().all(|c| (0.0..=255.0).contains(c))), "{name}");
            let bright: Vec<_> = wall.pixels.iter().enumerate().filter(|(_, p)| p[0].max(p[1]).max(p[2]) > 240.0).map(|(i, _)| (i as u32 % wall.wide, i as u32 / wall.wide)).collect();
            assert!((300..6000).contains(&bright.len()), "{name}: {}", bright.len());
            assert!(bright.iter().all(|&(x, y)| (12..146).contains(&x) && (150..345).contains(&y)), "{name}");
            all.push(wall.pixels);
        }
        assert!((1..all.len()).all(|n| all[n] != all[n - 1]) && wall("none", 100).is_none());
        assert_eq!(SCENES, signs::SIGNS.map(|sign| sign.0));
        // A line goes to where it says, and a point stays one.
        assert_eq!(signs::lines("M1 2L3 4M5 6L5 6"), [[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 5.0, 6.0]]);
        let curve = signs::lines("M0 0C0 10 10 10 10 0");
        assert!(curve.last().unwrap()[2..] == [10.0, 0.0] && curve.iter().any(|l| (l[3] - 7.5).abs() < 0.01));
    }

    #[test]
    fn the_wall_has_the_panels_corners() {
        let mut all = Bitmap::new(100, 200);
        all.pixels.fill([255.0; 4]);
        all.round_left(10.0);
        let alpha = |x: u32, y: u32| all.pixels[(y * 100 + x) as usize][3];
        assert_eq!([alpha(0, 0), alpha(1, 1), alpha(0, 199), alpha(99, 0), alpha(4, 4), alpha(0, 10), alpha(10, 0)], [0.0, 0.0, 0.0, 255.0, 255.0, 255.0, 255.0]);
    }

    #[test]
    fn scaling_keeps_the_mean() {
        let mut from = Bitmap::new(7, 5);
        from.pixels.iter_mut().enumerate().for_each(|(i, p)| *p = [i as f32, 255.0 - i as f32, 7.0, 255.0]);
        let mean = |b: &Bitmap, k: usize| b.pixels.iter().map(|p| p[k]).sum::<f32>() / b.pixels.len() as f32;
        for (wide, high) in [(3, 2), (7, 5), (1, 1), (20, 11)] {
            let to = from.scaled(wide, high);
            assert_eq!(to.pixels.len(), (wide * high) as usize);
            assert!((0..4).all(|k| (mean(&to, k) - mean(&from, k)).abs() < 2.5), "{wide} x {high}");
        }
    }

    /// Each font of the rows has the letters of the languages that use it, and lines as high as those of the font that ViceHook uses
    /// otherwise. Its file is written once.
    #[test]
    fn the_fonts_of_the_rows() {
        let dir = dir("rows");
        for (font, face) in ROWS.iter().zip(ROWS_FACES.iter()) {
            let face = face.as_ref().unwrap();
            assert_eq!((face.ascender(), face.descender(), face.line_gap(), face.units_per_em(), face.weight().to_number()), (1079, -251, 0, 1000, 400));
            assert!("ąćęłńóśźż, 100% \u{201E}ÄÖÜß\u{201D} çñãê ğışİ ěščřž őű \u{2026}".chars().all(|c| face.glyph_index(c).is_some()));
            let high = face.glyph_bounding_box(face.glyph_index('H').unwrap()).unwrap().y_max;
            assert!((690..=710).contains(&high), "{high}");
            let path = rows_file(&dir, font).unwrap();
            assert_eq!((rows_file(&dir, font).unwrap(), std::fs::read(&path).unwrap()), (path.clone(), font.to_vec()));
            // One that is cut off is written anew.
            std::fs::write(&path, &font[..100]).unwrap();
            assert_eq!(std::fs::read(rows_file(&dir, font).unwrap()).unwrap().len(), font.len());
        }
        assert!(rows_width("雪").is_none() && rows_font(&crate::vh::fake::without_pictures()).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A lit sign shines in its colour around the letters, one that is not lit does not, and nothing of either is cut off at the edges.
    #[test]
    fn a_lit_sign_shines_around_its_letters() {
        let [on, off] = [true, false].map(|lit| sign("Brake", lit, 118).unwrap());
        assert_eq!((on.wide, on.high), (off.wide, off.high));
        let [tube, glass] = [&on, &off].map(|of| of.pixels.iter().filter(|p| p[3] > 250.0 && p[2] > 170.0).count());
        assert!(tube > 500 && glass > 300, "{tube} {glass}");
        let pink = |of: &Bitmap| of.pixels.iter().filter(|p| p[3] > 30.0 && p[0] > 0.9 * p[3] && p[1] < 0.5 * p[3]).count();
        assert!(pink(&on) > 3000 && pink(&off) == 0, "{} {}", pink(&on), pink(&off));
        for of in [&on, &off] {
            let edge = |i: usize| { let (x, y) = (i as u32 % of.wide, i as u32 / of.wide); x == 0 || y == 0 || x + 1 == of.wide || y + 1 == of.high };
            assert!(of.pixels.iter().enumerate().filter(|(i, _)| edge(*i)).all(|(_, p)| p[3] < 12.0));
        }
        assert!(writes("Brake") && writes("Ś") && !writes("雪"));
        assert!(sign_width("Vehicles") > sign_width("Brake") && sign_width("") == 0.0);
    }
}
