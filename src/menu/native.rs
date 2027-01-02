//! Native VISE Settings page. ViceHook still runs the effects and the optional
//! standalone menu. Its script is suspended in Pause, so a short-lived worker
//! reads VISE's synchronized settings values until the page closes.
mod abi;
mod descriptions;
mod model;

use crate::{profiles, settings as s};
use abi::*;
use model::{Item, Options};
use std::ffi::CString;
use std::mem::size_of;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

static PAGE: Mutex<Option<Screen>> = Mutex::new(None);
static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static RETRY: Mutex<Option<Instant>> = Mutex::new(None);
static READY: AtomicBool = AtomicBool::new(false);
static ENTRY_ADDED: AtomicBool = AtomicBool::new(false);

pub(super) fn registered() -> bool {
    ENTRY_ADDED.load(Ordering::Acquire)
}

pub(super) fn overlay() -> bool {
    !READY.load(Ordering::Acquire) || s::VISE_OVERLAY.load(Ordering::Relaxed)
}

/// # Safety
/// VISE owns the host table until shutdown and provides a writable plugin info block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_init(host: *const Host, info: *mut Info) -> Status {
    if host.is_null() || info.is_null() || unsafe { (*host).major } != 1 {
        return 2;
    }
    // A native VISE plugin does not receive ViceHookOnLoad from the bridge.
    crate::ViceHookOnLoad();
    unsafe {
        info.write(Info {
            size: size_of::<Info>() as u32,
            major: 1,
            minor: 0,
            name: crate::DISPLAY_NAME.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            author: "kGierek / Nanquitas".into(),
        });
        if (*host).minor >= 5
            && (*host).size as usize >= size_of::<Host>()
            && let Some(register) = (*host).register_tick
        {
            let mut handle = Handle::default();
            if register((*host).ctx, tick, host as usize, &mut handle) == OK {
                // VISE decides whether the shared plugin list needs a renderer
                // immediately after loading plugins, before the first tick.
                if Ui::get().is_some() {
                    register_entry(&*host);
                }
            } else {
                tracing::warn!("VISE could not register the native menu tick");
            }
        }
    }
    OK
}

#[unsafe(no_mangle)]
pub extern "C" fn vise_plugin_shutdown(_: *const Host) {
    ENTRY_ADDED.store(false, Ordering::Release);
    READY.store(false, Ordering::Release);
    // All VISE callbacks have stopped. Drop the state before joining so the
    // worker can leave without calling back into a retired API.
    let page = PAGE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(worker) = WORKER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = worker.join();
    }
    if let Some(page) = page {
        page.destroy();
    }
    s::pick(None);
}

fn register_entry(host: &Host) -> bool {
    if registered() {
        return true;
    }
    let Some(register) = host.register_pause else { return false };
    // Prefer VISE Plugins even if direct rows are available. Older hosts
    // and installations without a list renderer accept the default placement.
    const BUNDLED: u32 = 2;
    let mut entry = Entry {
        size: size_of::<Entry>() as u32,
        flags: BUNDLED,
        label: crate::DISPLAY_NAME.into(),
        select,
        command: None,
        user: 0,
    };
    let mut handle = Handle::default();
    let mut status = register(host.ctx, &entry, &mut handle);
    if matches!(status, 1 | 3) {
        entry.flags = 0;
        status = register(host.ctx, &entry, &mut handle);
    }
    ENTRY_ADDED.store(status == OK, Ordering::Release);
    status == OK
}

extern "C" fn tick(user: Context, _: f64) {
    let _ = std::panic::catch_unwind(|| {
        if !crate::scripted() || crate::unload::gone() || READY.load(Ordering::Acquire) {
            return;
        }
        let mut retry = RETRY.lock().unwrap();
        let now = Instant::now();
        if retry.is_some_and(|t| t > now) {
            return;
        }
        *retry = Some(now + Duration::from_secs(3));
        // SAFETY: user is the size-checked table supplied at registration.
        let host = unsafe { &*(user as *const Host) };
        let Some(page) = Ui::get().and_then(Screen::create) else { return };
        if register_entry(host) {
            tracing::info!("Native Pause entry ready: Enhanced DualSense ({} rows)", page.rows.len());
            *PAGE.lock().unwrap() = Some(page);
            READY.store(true, Ordering::Release);
        } else {
            page.destroy();
        }
    });
}

extern "C" fn select(_: Context, _: Handle) -> i32 {
    std::panic::catch_unwind(|| {
        super::close_for_pause();
        let mut worker = WORKER.lock().unwrap();
        if worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return 1;
        }
        let mut state = PAGE.lock().unwrap();
        let Some(page) = state.as_mut() else { return 0 };
        if page.stale() {
            let ui = page.ui;
            state.take().unwrap().destroy();
            *state = Screen::create(ui);
            READY.store(state.is_some(), Ordering::Release);
        }
        let Some(page) = state.as_mut() else { return 0 };
        page.confirm = None;
        page.sync();
        let (ui, id) = (page.ui, page.id);
        drop(state);
        let Ok(thread) = std::thread::Builder::new().name("VISE settings".into()).spawn(poll) else {
            tracing::error!("Could not start VISE settings worker");
            return 0;
        };
        *worker = Some(thread);
        if ui.open.unwrap()(ui.ctx, id) != OK {
            return 0;
        }
        1
    })
    .unwrap_or(0)
}

fn poll() {
    let mut last_open = Instant::now();
    let mut seen = false;
    loop {
        std::thread::sleep(Duration::from_millis(16));
        let mut state = PAGE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(page) = state.as_mut() else { break };
        let ui = page.ui;
        let mut open = 0;
        if ui.is_open.unwrap()(ui.ctx, page.id, &mut open) != OK || crate::unload::gone() {
            break;
        }
        if open != 0 {
            if !seen {
                tracing::info!("Native Settings opened");
            }
            seen = true;
            last_open = Instant::now();
        }
        if seen {
            page.read(open != 0);
        }
        if open == 0 && last_open.elapsed() > if seen { Duration::from_millis(200) } else { Duration::from_secs(4) } {
            tracing::info!("Native Settings closed (shown={seen})");
            break;
        }
    }
    s::pick(None);
}

struct Control {
    id: Id,
    item: Item,
    options: Options,
    value: i32,
    help: String,
}

struct Screen {
    ui: Ui,
    id: Id,
    rows: Vec<Control>,
    files: Vec<profiles::Profile>,
    selected: usize,
    confirm: Option<(Item, Instant)>,
    upgrade: bool,
}

fn text(s: &str) -> CString {
    // VISE accepts 255 bytes per string. Avoid interpreting profile names
    // as game formatting codes.
    CString::new(s[..s.floor_char_boundary(255)].replace(['~', '\0'], " ")).unwrap()
}

impl Screen {
    fn create(ui: Ui) -> Option<Self> {
        let mut id = 0;
        if ui.create?(ui.ctx, text(crate::DISPLAY_NAME).as_ptr(), &mut id) != OK {
            return None;
        }
        let files = profiles::list();
        let selected = files.iter().position(|f| f.in_use).unwrap_or(0);
        let mut page = Self { ui, id, files, selected, rows: Vec::new(), confirm: None, upgrade: s::asks() };
        if page.populate().is_none() {
            tracing::warn!("VISE page creation stopped after {} rows", page.rows.len());
            page.destroy();
            return None;
        }
        Some(page)
    }

    fn destroy(self) {
        self.ui.destroy.unwrap()(self.ui.ctx, self.id);
    }

    fn stale(&self) -> bool {
        self.upgrade != s::asks()
            || profiles::list().iter().map(|f| &f.name).ne(self.files.iter().map(|f| &f.name))
            || self.rows.iter().any(|r| {
                matches!(r.item, Item::Key | Item::Pad | Item::Choice(s::SWIPE_UP..=s::SWIPE_RIGHT))
                    && r.item.options(&self.files).names != r.options.names
            })
    }

    fn populate(&mut self) -> Option<()> {
        let ui = self.ui;
        for tab in model::tabs() {
            let mut tid = 0;
            if ui.tab?(ui.ctx, self.id, text(tab.name).as_ptr(), &mut tid) != OK {
                return None;
            }
            for section in tab.sections {
                let mut sid = 0;
                if ui.section?(ui.ctx, tid, text(section.name).as_ptr(), &mut sid) != OK {
                    return None;
                }
                for item in section.items {
                    let options = item.options(&self.files);
                    let value = options.display(options.index(item, self.selected));
                    let label = match &options.slider {
                        Some(slider) => text(&format!("{} ({})", item.label(), slider.unit)),
                        None => text(item.label()),
                    };
                    let help = item.help();
                    let description = text(&help);
                    let strings: Vec<_> = options.names.iter().map(|n| text(n)).collect();
                    let pointers: Vec<_> = strings.iter().map(|n| n.as_ptr()).collect();
                    let kind = if options.slider.is_some() {
                        1
                    } else if options.names.is_empty() {
                        4
                    } else if options.names == ["Off", "On"] {
                        0
                    } else {
                        3
                    };
                    let mut desc = Descriptor {
                        size: size_of::<Descriptor>() as u32,
                        kind,
                        value,
                        default: options.display(options.default),
                        label: label.as_ptr(),
                        help: description.as_ptr(),
                        ..Default::default()
                    };
                    if let Some(slider) = &options.slider {
                        desc.min = slider.stops[0];
                        desc.max = *slider.stops.last()?;
                        desc.step = slider.step;
                    } else if kind == 3 {
                        desc.options = pointers.as_ptr();
                        desc.count = pointers.len() as u32;
                    }
                    let mut id = 0;
                    // The SDK copies all descriptors and strings during this call.
                    if ui.row?(ui.ctx, sid, &desc, &mut id) != OK {
                        return None;
                    }
                    self.rows.push(Control { id, item, options, value, help });
                }
            }
        }
        Some(())
    }

    fn sync(&mut self) {
        let ui = self.ui;
        for r in &mut self.rows {
            let value = r.options.display(r.options.index(r.item, self.selected));
            if value != r.value && ui.set.unwrap()(ui.ctx, r.id, value) == OK {
                r.value = value;
            }
            let mut help = r.item.help();
            if let Item::Choice(i) = r.item {
                let note = if let Some(other) = s::needs(i) {
                    let label = s::CHOICES[other].label;
                    match (other, s::needs_as(i)) {
                        (s::LIGHT_SHOWS, _) => "Outside the selected light effects. ".to_owned(),
                        (s::SWIPE_UP, _) => "Assign a swipe first. ".to_owned(),
                        (_, Some(value)) => format!("Requires {label} ({value}). "),
                        _ => format!("Inactive with the current {label} setting. "),
                    }
                } else if let Some(other) = s::rests(i) {
                    format!("Inactive while {} is on. ", s::CHOICES[other].label)
                } else {
                    String::new()
                };
                if note.len() + help.len() <= 255 {
                    help.insert_str(0, &note);
                }
            }
            if r.help != help && ui.help.unwrap()(ui.ctx, r.id, text(&help).as_ptr()) == OK {
                r.help = help;
            }
        }
    }

    fn read(&mut self, open: bool) {
        let ui = self.ui;
        let mut focus = 0;
        if open {
            ui.focus.unwrap()(ui.ctx, self.id, &mut focus);
        }
        let mut changed = false;
        let mut action = None;
        let mut picked = None;
        let mut focused = None;
        for r in &mut self.rows {
            if r.id == focus {
                focused = Some(r.item);
                if let Item::Choice(i) = r.item {
                    let colour =
                        if matches!(i, s::OWN_HUE..=s::OWN_BRIGHTNESS | s::OWN_TOUCH) { s::OWN_COLOUR } else { i };
                    picked = s::needs(colour).is_none().then_some(colour);
                }
            }
            let (mut value, mut dirty) = (0, 0);
            if ui.poll.unwrap()(ui.ctx, r.id, &mut value, std::ptr::null_mut(), &mut dirty) != OK || dirty == 0 {
                continue;
            }
            if r.options.names.is_empty() {
                if open {
                    action = Some((r.id, r.item));
                }
            } else if let Some(slider) = &r.options.slider {
                if value != r.value {
                    let index = slider.index(r.value, value);
                    r.value = value;
                    r.options.change(r.item, index);
                    changed = true;
                }
            } else if (0..r.options.names.len() as i32).contains(&value) {
                r.value = value;
                if r.item == Item::Profile {
                    self.selected = value as usize;
                } else {
                    r.options.change(r.item, value);
                    changed = true;
                }
            }
        }
        s::pick(picked);
        if changed {
            crate::swipe::again();
        } else if picked == Some(s::OWN_COLOUR)
            && s::own_touch()
            && let Some(point) = crate::swipe::point()
        {
            changed = s::own_at(point);
        }
        let cancel =
            self.confirm.is_some_and(|(item, since)| Some(item) != focused || since.elapsed() > Duration::from_secs(5));
        if cancel || changed {
            self.confirm = None;
        }
        if changed || cancel || action.is_some() {
            let feedback = action.map(|(id, item)| {
                let (save, message) = self.action(item);
                changed |= save;
                (id, message)
            });
            self.sync();
            if let Some((id, message)) = feedback {
                ui.help.unwrap()(ui.ctx, id, text(&message).as_ptr());
                if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                    row.help = message;
                }
            }
            if changed {
                s::save();
            }
        }
    }

    fn action(&mut self, item: Item) -> (bool, String) {
        use Item::*;
        let name = self.files.get(self.selected).map(|p| p.name.as_str());
        if matches!(item, Load | Delete) && name.is_none() {
            return (false, "Save a profile first, then reopen this page.".into());
        }
        if matches!(item, Load | Delete | Reset | Upgrade) && self.confirm.take().map(|c| c.0) != Some(item) {
            self.confirm = Some((item, Instant::now()));
            return (
                false,
                format!(
                    "Press again within five seconds to confirm {}. Move away to cancel.",
                    item.label().to_lowercase()
                ),
            );
        }
        let (save, message) = match item {
            Reset => {
                s::reset();
                (true, "All plugin settings restored.")
            }
            Save => match profiles::next(&profiles::list()) {
                Some(name) if profiles::save(&name) => {
                    return (false, format!("Saved {name}. Reopen this page to refresh the list."));
                }
                Some(_) => (false, "Could not write the profile. Check the profiles folder."),
                None => (false, "No free profiles. Delete one first."),
            },
            Load => match profiles::load(name.unwrap()) {
                profiles::Loaded::Yes(_) => (true, "Profile loaded."),
                profiles::Loaded::NotKept => (false, "Could not back up your settings. Nothing changed."),
                profiles::Loaded::Unreadable => (false, "Cannot read this file. Reopen this page to refresh the list."),
            },
            Delete if profiles::delete(name.unwrap()) => (false, "Deleted. Reopen this page to refresh the list."),
            Delete => (false, "Could not delete the file."),
            Upgrade | Keep if !s::asks() => (false, "Already answered."),
            Upgrade if !profiles::save(profiles::PREVIOUS) => (false, "Backup failed. Nothing changed."),
            Upgrade | Keep => {
                s::answer(item == Upgrade);
                (true, "Preferences saved.")
            }
            _ => (false, "No changes."),
        };
        (save, message.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coverage() {
        s::reset();
        let mut seen = [false; s::CHOICES.len()];
        let tabs = model::tabs();
        assert!(tabs.len() <= 8);
        for tab in tabs {
            let rows: Vec<_> = tab.sections.into_iter().flat_map(|section| section.items).collect();
            println!("{}: {}", tab.name, rows.len());
            assert!(rows.len() <= 128);
            for item in rows {
                if let Item::Choice(i) = item {
                    seen[i] = true;
                }
                let help = item.help();
                assert!(!help.trim().is_empty() && help.len() <= 255, "{item:?}: {help}");
                let options = item.options(&[]);
                assert!(options.names.len() <= 128 && options.names.iter().all(|n| !n.is_empty()), "{item:?}");
            }
        }
        let missing: Vec<_> = seen
            .iter()
            .enumerate()
            .filter(|(i, found)| !**found && *i != s::LANGUAGE)
            .map(|(i, _)| s::CHOICES[i].key)
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn numeric_sliders_keep_ini_units_and_stops() {
        s::reset();
        let mut count = 0;
        for (i, c) in s::CHOICES.iter().enumerate() {
            let item = Item::Choice(i);
            let options = item.options(&[]);
            let Some(slider) = &options.slider else {
                assert!(!c.choices.iter().all(|n| *n == "off" || n.ends_with('%')), "{}", c.key);
                continue;
            };
            count += 1;
            assert_eq!(options.values[options.default as usize], c.default);
            for (n, &v) in options.values.iter().enumerate() {
                let shown = options.display(n as i32);
                let name = c.choices[v as usize];
                if name == "off" {
                    assert_eq!(shown, if i == s::MENU_SLOW { 100 } else { 0 });
                } else {
                    assert_eq!(
                        name.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).unwrap(),
                        shown.to_string()
                    );
                }
                assert_eq!(slider.index(shown, shown), n as i32);
                if n != 0 {
                    let prev = slider.stops[n - 1];
                    assert_eq!(slider.index(prev, prev + slider.step), n as i32);
                    assert_eq!(slider.index(shown, shown - slider.step), n as i32 - 1);
                }
            }
        }
        println!("{count} numeric settings");
        assert!(count >= 89);
        for (i, expected) in [(s::HAPTICS_STRENGTH, (5, 200, 5)), (s::OWN_HUE, (0, 355, 5))] {
            let slider = Item::Choice(i).options(&[]).slider.unwrap();
            assert_eq!((slider.stops[0], *slider.stops.last().unwrap(), slider.step), expected);
        }
        let fade = Item::SearchFade;
        fade.options(&[]).change(fade, 0);
        assert_eq!(s::value(s::SEARCH_EDGE), 0);
        let edge = Item::Choice(s::SEARCH_EDGE);
        edge.options(&[]).change(edge, 0);
        assert_eq!(s::value(s::SEARCH_EDGE), 1);
        assert_eq!(fade.options(&[]).index(fade, 0), 1);
        s::reset();
    }

    #[test]
    fn two_priority_lists_remain_permutations() {
        s::reset();
        for i in [s::PLACE_1, s::FELT_1] {
            let item = Item::Choice(i);
            let options = item.options(&[]);
            let (order, _) = s::place(i).unwrap();
            let before = s::order(order);
            options.change(item, 3);
            assert_eq!(s::order(order)[0], before[3]);
            assert_eq!(s::order(order)[3], before[0]);
            assert!(s::twice(order, &s::order(order)).is_empty());
            options.change(item, before[0].into());
            assert_eq!(s::order(order), before);
        }
    }

    #[test]
    fn edits_round_trip_and_respect_exclusive_effects() {
        s::reset();
        let change = |i, value| {
            let item = Item::Choice(i);
            item.options(&[]).change(item, value);
        };
        change(s::PEDAL_LIGHT, 1);
        assert_eq!(s::value(s::RPM_LIGHT), 0);
        change(s::RPM_LIGHT, 2);
        assert_eq!(s::value(s::PEDAL_LIGHT), 0);
        change(s::OVERALL, 2);
        let ini = s::text();
        s::reset();
        s::as_if_loaded(Some(&ini));
        assert_eq!(s::value(s::OVERALL), 2);
        assert_eq!(s::value(s::RPM_LIGHT), 2);
        s::reset();
    }

    #[test]
    fn overlay_is_optional_and_profiles_cannot_take_over_shortcuts() {
        s::reset();
        assert!(overlay());
        READY.store(true, Ordering::Release);
        assert!(!overlay());
        Item::Overlay.options(&[]).change(Item::Overlay, 1);
        assert!(overlay());
        let ini = s::text();
        s::reset();
        s::take(&ini);
        assert!(!overlay());
        s::as_if_loaded(Some(&ini));
        assert!(overlay());
        READY.store(false, Ordering::Release);
        s::reset();
    }

    #[test]
    fn presets_keep_custom_settings() {
        s::reset();
        let item = Item::Group(crate::presets::PRESET);
        let options = item.options(&[]);
        assert_eq!(options.index(item, 0), 0);
        options.change(item, 1);
        assert_eq!(options.index(item, 0), 1);
        s::set(s::HAPTICS_RAIN, 3);
        let custom = options.names.len() as i32 - 1;
        assert_eq!(options.index(item, 0), custom);
        options.change(item, 2);
        options.change(item, custom);
        assert_eq!(s::value(s::HAPTICS_RAIN), 3);
        s::reset();
    }
}
