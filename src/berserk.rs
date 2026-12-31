//! The options of the mod Berserk, for a page of the menu. Berserk itself provides the list, in English: headings,
//! options, their values and a description of each option. Nothing of this is defined here. The two functions that it
//! provides for this purpose (fire.rs) are called only from the script, where Berserk's own script runs, too.

use crate::fire::lends;

/// Parameters: buffer, and its size. Returns the length of the entire list; if it does not fit, nothing is written.
type Options = unsafe extern "C" fn(*mut u8, u32) -> u32;
/// Parameters: name of the option and its length, value and its length. Returns 1 if the value has been set.
type Choose = unsafe extern "C" fn(*const u8, u32, *const u8, u32) -> u32;

/// A line of the list.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Line {
    Heading(String),
    Option { name: String, title: String, now: String, values: Vec<(String, String)>, help: String },
}

impl Line {
    pub(crate) fn name(&self) -> Option<&str> {
        if let Line::Option { name, .. } = self { Some(name) } else { None }
    }

    /// The current value as it is to be shown: its label, or the value itself if it is not one of the listed ones.
    pub(crate) fn shown(&self) -> &str {
        let Line::Option { now, values, .. } = self else { return "" };
        values.iter().find(|v| v.0 == *now).map_or(now, |v| &v.1)
    }

    /// The next or the previous value, continuing at the other end of the list. If the current value is not one of the
    /// listed ones: the first or the last one.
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

/// Maximum length of the list (bytes).
const MOST: usize = 1 << 20;

/// The entire list with the current values. None: Berserk is not running, or has nothing to show. Called by the script.
pub(crate) fn list() -> Option<Vec<Line>> {
    let mut to = vec![0u8; 16 << 10];
    // If the list does not fit, it is read again into a larger buffer. It may have become longer by then, hence up to
    // three attempts.
    for _ in 0..3 {
        let [options, _] = lends()?;
        // SAFETY: Berserk is running, and has provided this address of its function immediately before.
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

/// Sets an option. Returns whether Berserk has accepted the value. Called by the script.
pub(crate) fn choose(name: &str, value: &str) -> bool {
    let Some([_, choose]) = lends() else { return false };
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, Choose>(choose)(name.as_ptr(), name.len() as u32, value.as_ptr(), value.len() as u32) == 1 }
}

/// Parses the list. A heading is `#` and its text; an option is its name, title, current value, values (`value=label`,
/// separated by `|`) and description; all separated by tabs. Lines with another format are left out.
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

    /// The side of Berserk: the current value of each option, and the requests received. Berserk and the fire rate
    /// exclude each other, and the value "bad" is not accepted.
    pub(crate) static HAS: Mutex<[&str; 3]> = Mutex::new(["on", "1", "7%"]);
    pub(crate) static ASKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    /// By how many repetitions of " x" the list is longer.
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
            // SAFETY: the list fits into the buffer.
            unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, all.len()) };
        }
        all.len() as u32
    }

    pub(crate) unsafe extern "C" fn choose_it(name: *const u8, name_len: u32, value: *const u8, value_len: u32) -> u32 {
        // SAFETY: pointers and lengths are those that `choose` passes.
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
        // Without listed values, the current value is shown as it is, and there is nothing to choose. The first "="
        // separates a value from its label.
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
        // The list does not fit into the first buffer: it is read again.
        *LONGER.lock().unwrap() = 20_000;
        assert!(matches!(&list().unwrap()[4], Line::Option { help, .. } if help.len() > 40_000));
        *LONGER.lock().unwrap() = MOST;
        assert_eq!(list(), None);
        *LONGER.lock().unwrap() = 0;
        *HAS.lock().unwrap() = ["on", "1", "7%"];
        assert!(choose("Rate", "3") && !choose("KillBoost", "bad") && !choose("What", "on"));
        assert_eq!(list().unwrap()[1].shown(), "Off");
        // Berserk has stopped, provides only one of the two functions, or has been unloaded.
        now(2100);
        assert!(list().is_none() && !choose("Rate", "1"));
        crate::fire::tests::lent(Some((options as *const () as usize, 0, 0)));
        assert!(list().is_none() && lends().is_none());
        crate::fire::tests::lent(None);
        assert!(list().is_none());
        ASKED.lock().unwrap().clear();
    }
}
