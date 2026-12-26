//! The options of the mod Berserk, for a page of the menu. That mod says itself what there is, in English: headings,
//! options, their values and what each does. Nothing of it is known here. It lends two functions for it (fire.rs), which
//! are called from the script only, where that mod has its own.

use crate::fire::lends;

/// (where to write, how much fits) -> how long all of it is; nothing is written where it does not fit.
type Options = unsafe extern "C" fn(*mut u8, u32) -> u32;
/// (name, its length, value, its length) -> 1: done.
type Choose = unsafe extern "C" fn(*const u8, u32, *const u8, u32) -> u32;

/// A line of its list.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Line {
    Heading(String),
    Option { name: String, title: String, now: String, values: Vec<(String, String)>, help: String },
}

impl Line {
    pub(crate) fn name(&self) -> Option<&str> {
        if let Line::Option { name, .. } = self { Some(name) } else { None }
    }

    /// What it is set to, as that is shown; its own word for it where that is none of the values.
    pub(crate) fn shown(&self) -> &str {
        let Line::Option { now, values, .. } = self else { return "" };
        values.iter().find(|v| v.0 == *now).map_or(now, |v| &v.1)
    }

    /// The next value, or the one before, round the list's end; from what is none of them, the first or the last.
    pub(crate) fn beside(&self, next: bool) -> Option<&str> {
        let Line::Option { now, values, .. } = self else { return None };
        let n = values.len();
        let to = match values.iter().position(|v| v.0 == *now) {
            _ if n == 0 => return None,
            Some(i) if next => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => if next { 0 } else { n - 1 },
        };
        Some(&values[to].0)
    }
}

/// So much its list may be at the most.
const MOST: usize = 1 << 20;

/// All of its list, as it is now; None: that mod is not there, or has nothing to show. From the script.
pub(crate) fn list() -> Option<Vec<Line>> {
    let mut to = vec![0u8; 16 << 10];
    // Once more where it did not fit; it may be longer again by then, but not for ever.
    for _ in 0..3 {
        let [options, _] = lends()?;
        // SAFETY: that mod is at work, and said a moment ago that this is where its function is.
        let long = unsafe { std::mem::transmute::<usize, Options>(options)(to.as_mut_ptr(), to.len() as u32) } as usize;
        if long <= to.len() {
            let lines = lines(&String::from_utf8_lossy(&to[..long]));
            return lines.iter().any(|l| l.name().is_some()).then_some(lines);
        }
        if long > MOST {
            return None;
        }
        to = vec![0; long + 1024];
    }
    None
}

/// Whether it took it. From the script.
pub(crate) fn choose(name: &str, value: &str) -> bool {
    let Some([_, choose]) = lends() else { return false };
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Choose>(choose)(name.as_ptr(), name.len() as u32, value.as_ptr(), value.len() as u32) == 1 }
}

/// What is no line of the list as it was agreed on is left out.
fn lines(text: &str) -> Vec<Line> {
    text.lines().filter_map(|line| {
        let mut parts = line.split('\t');
        let mut part = || parts.next().map(str::to_owned);
        let name = part()?;
        if name == "#" {
            return Some(Line::Heading(part()?));
        }
        let (title, now, values) = (part()?, part()?, part()?);
        let values = values.split('|').filter_map(|v| v.split_once('=')).map(|(value, label)| (value.to_owned(), label.to_owned())).collect();
        (!name.is_empty()).then(|| Line::Option { name, title, now, values, help: part().unwrap_or_default() })
    }).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// That mod's side: what it has, each with what it is now; and what was asked for. Berserk and Rate switch each other
    /// off, and it takes no "bad".
    pub(crate) static HAS: Mutex<[&str; 3]> = Mutex::new(["on", "1", "7%"]);
    pub(crate) static ASKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    /// Its list is longer by so much.
    static LONGER: Mutex<usize> = Mutex::new(0);

    fn all() -> String {
        let [berserk, rate, kill] = *HAS.lock().unwrap();
        format!(
            "#\tModes\nMode\tBerserk\t{berserk}\toff=Off|on=On (default)\tKills make your guns faster.\nRate\tFire rate\t{rate}\t0.5=x0.5|1=x1 (default)|3=x3 = chaos\tHow fast all guns are.\n\
             #\tKills\nKillBoost\tKill\t{kill}\toff=Off|10%=10% (default)|bad=Bad\tEvery kill makes your guns so much faster.{}\n",
            " x".repeat(*LONGER.lock().unwrap())
        )
    }

    pub(crate) unsafe extern "C" fn options(to: *mut u8, size: u32) -> u32 {
        let all = all();
        if all.len() <= size as usize {
            // SAFETY: it fits.
            unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, all.len()) };
        }
        all.len() as u32
    }

    pub(crate) unsafe extern "C" fn choose_it(name: *const u8, name_len: u32, value: *const u8, value_len: u32) -> u32 {
        // SAFETY: as it was called.
        let [name, value] = [(name, name_len), (value, value_len)].map(|(at, n)| std::str::from_utf8(unsafe { std::slice::from_raw_parts(at, n as usize) }).unwrap().to_owned());
        ASKED.lock().unwrap().push((name.clone(), value.clone()));
        let known = |v: &str| ["off", "on", "0.5", "1", "3", "10%"].into_iter().find(|k| *k == v);
        let Some(value) = known(&value) else { return 0 };
        let mut has = HAS.lock().unwrap();
        match name.as_str() {
            "Mode" => (has[0], has[1]) = (value, if value == "on" { "1" } else { has[1] }),
            "Rate" => (has[0], has[1]) = ("off", value),
            "KillBoost" => has[2] = value,
            _ => return 0,
        }
        1
    }

    #[test]
    fn the_list_is_read_as_it_was_agreed_on() {
        let one = "KillBoost\tKill\ton\toff=Off|5%=5%|on=10% (default)|15%=15%\tEvery kill makes your guns so much faster.";
        let got = lines(&format!("#\tBerserk\n{one}\n\nnonsense\n\ta\tb\tc=d\te\nA\tB\t2\t\t\r\nC\tD\t1\t1=a=b|2"));
        assert_eq!(got[0], Line::Heading("Berserk".into()));
        assert_eq!((got[1].name(), got[1].shown(), got[1].beside(true), got[1].beside(false)), (Some("KillBoost"), "10% (default)", Some("15%"), Some("5%")));
        // No values: shown as it is, and nothing to choose. The first "=" parts a value from its label.
        assert_eq!((got.len(), got[2].shown(), got[2].beside(true), got[3].shown()), (4, "2", None, "a=b"));
        let other = &lines("K\tKill\t7%\toff=Off|10%=10%\t")[0];
        assert_eq!((other.shown(), other.beside(true), other.beside(false)), ("7%", Some("off"), Some("10%")));
    }

    #[test]
    fn it_is_asked_only_while_it_is_at_work() {
        let now = |ago| crate::fire::tests::lent(Some((options as *const () as usize, choose_it as *const () as usize, ago)));
        now(0);
        *LONGER.lock().unwrap() = 0;
        assert_eq!(list().map(|l| l.len()), Some(5));
        // More than there was room for at first: asked again.
        *LONGER.lock().unwrap() = 20_000;
        assert!(matches!(&list().unwrap()[4], Line::Option { help, .. } if help.len() > 40_000));
        *LONGER.lock().unwrap() = MOST;
        assert_eq!(list(), None);
        *LONGER.lock().unwrap() = 0;
        *HAS.lock().unwrap() = ["on", "1", "7%"];
        assert!(choose("Rate", "3") && !choose("KillBoost", "bad") && !choose("What", "on"));
        assert_eq!(list().unwrap()[1].shown(), "Off");
        // It stands still, it lends only one of the two, it has left.
        now(2100);
        assert!(list().is_none() && !choose("Rate", "1"));
        crate::fire::tests::lent(Some((options as *const () as usize, 0, 0)));
        assert!(list().is_none() && lends().is_none());
        crate::fire::tests::lent(None);
        assert!(list().is_none());
        ASKED.lock().unwrap().clear();
    }
}
