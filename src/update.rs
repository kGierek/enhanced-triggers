//! Whether a newer version is out: once per start, a thread of its own asks GitHub for
//! the latest release (one HTTPS request through WinHTTP, nothing downloaded), and the
//! script shows a short notice once the player is in the game. Off with `check_updates`.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::w;

use crate::vh::Api;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// "pid version": this game has been told about this version already (a reload).
const MARKER: &str = "ENHANCED_TRIGGERS_UPDATE";
/// The notice, in the menu's language: the newer version, then the installed one. The related mods
/// use the same wording.
pub(crate) const NOTICE: &str = "Enhanced Triggers {} is out. You have {}.";
/// More of an answer than this is not read.
const MOST: usize = 512 * 1024;
/// Each of WinHTTP's steps: resolving, connecting, sending, receiving (ms).
const TIMEOUT: i32 = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    /// The newer version, as "1.2.3".
    Newer(String),
    Current,
    /// Why not: "offline or unavailable", "HTTP 403", ...
    Skipped(String),
}

/// What the thread found, for the script.
static OUTCOME: Mutex<Option<Outcome>> = Mutex::new(None);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

fn marker() -> String {
    // SAFETY: a plain query.
    format!("{} {VERSION}", unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() })
}

/// From `start`, once.
pub(crate) fn start() {
    if !crate::settings::check_updates() {
        tracing::info!("update check: off");
        return;
    }
    if std::env::var(MARKER).is_ok_and(|v| v == marker()) {
        // Asked in this game already (a reload of the same version).
        return;
    }
    match std::thread::Builder::new().name("et-update".into()).spawn(run) {
        Ok(thread) => *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread),
        Err(e) => tracing::warn!("update check: no thread: {e}"),
    }
}

fn run() {
    let outcome = match fetch() {
        Err(why) => Outcome::Skipped(why),
        Ok(body) => match tag_name(&body).and_then(|t| Some((t, parse(t)?))) {
            None => Outcome::Skipped("its version tag is not understood".into()),
            Some((tag, latest)) => match parse(VERSION) {
                Some(installed) if latest > installed => Outcome::Newer(tag.trim_start_matches(['v', 'V']).to_owned()),
                _ => Outcome::Current,
            },
        },
    };
    if STOP.load(Acquire) {
        return;
    }
    match &outcome {
        Outcome::Newer(v) => tracing::info!("update available: v{v} (installed: v{VERSION})"),
        Outcome::Current => tracing::info!("up to date (v{VERSION})"),
        Outcome::Skipped(why) => tracing::info!("update check skipped ({why})"),
    }
    *OUTCOME.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
}

/// `text` as a C string of UTF-16.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A WinHTTP handle of this thread's own, closed when dropped.
struct Own(*mut c_void);

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

const OFFLINE: &str = "offline or unavailable";

/// The latest release, as GitHub tells it.
fn fetch() -> Result<Vec<u8>, String> {
    let offline = || OFFLINE.to_owned();
    let agent = wide(&format!("EnhancedTriggers/{VERSION} (+https://github.com/kGierek/enhanced-triggers)"));
    // SAFETY: WinHTTP's functions, each with what it asks for; every handle is closed
    // once (`Own`).
    unsafe {
        // Windows' own proxy settings; before Windows 8.1, WinHTTP's.
        let mut session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, std::ptr::null(), std::ptr::null(), 0);
        }
        if session.is_null() {
            return Err(offline());
        }
        let session = Own(session);
        WinHttpSetTimeouts(session.0, TIMEOUT, TIMEOUT, TIMEOUT, TIMEOUT);
        let connect = WinHttpConnect(session.0, w!("api.github.com"), INTERNET_DEFAULT_HTTPS_PORT, 0);
        if connect.is_null() {
            return Err(offline());
        }
        let connect = Own(connect);
        let path = w!("/repos/kGierek/enhanced-triggers/releases/latest");
        let request = WinHttpOpenRequest(connect.0, w!("GET"), path, std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        if request.is_null() {
            return Err(offline());
        }
        let own = Own(request);
        let request = own.0;
        if STOP.load(Acquire) {
            return Err(offline());
        }
        let headers = wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28");
        let sent = WinHttpSendRequest(request, headers.as_ptr(), (headers.len() - 1) as u32, std::ptr::null(), 0, 0, 0);
        if sent == 0 || STOP.load(Acquire) || WinHttpReceiveResponse(request, std::ptr::null_mut()) == 0 || STOP.load(Acquire) {
            return Err(offline());
        }
        let (mut status, mut size) = (0u32, 4u32);
        let flags = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        if WinHttpQueryHeaders(request, flags, std::ptr::null(), (&raw mut status).cast(), &mut size, std::ptr::null_mut()) == 0 {
            return Err(offline());
        }
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let mut body = Vec::new();
        let mut buf = [0u8; 8192];
        while body.len() < MOST {
            if STOP.load(Acquire) {
                return Err(offline());
            }
            let mut read = 0u32;
            let want = buf.len().min(MOST - body.len()) as u32;
            if WinHttpReadData(request, buf.as_mut_ptr().cast(), want, &mut read) == 0 {
                return Err(offline());
            }
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..(read as usize).min(buf.len())]);
        }
        Ok(body)
    }
}

/// The first `"tag_name": "..."` in the answer, without its quotes.
fn tag_name(body: &[u8]) -> Option<&str> {
    const KEY: &[u8] = b"\"tag_name\"";
    let at = body.windows(KEY.len()).position(|w| w == KEY)? + KEY.len();
    let rest = body[at..].trim_ascii_start().strip_prefix(b":")?.trim_ascii_start().strip_prefix(b"\"")?;
    let end = rest.iter().position(|&b| b == b'"')?;
    std::str::from_utf8(&rest[..end]).ok()
}

/// "1.2.3", "v1.2" or "1": the numbers, missing ones 0. Nothing after them ("-rc1").
pub(crate) fn parse(tag: &str) -> Option<[u32; 3]> {
    let tag = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    let mut out = [0; 3];
    let mut parts = tag.split('.');
    for slot in &mut out {
        match parts.next() {
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => *slot = p.parse().ok()?,
            Some(_) => return None,
            None => break,
        }
    }
    parts.next().is_none().then_some(out)
}

/// Delay from when the game has a player until the notice is shown, its display time, and the fade-out time
/// at the end (ms). The same in all related mods.
const AFTER: u64 = 8_000;
const SHOWN: u64 = 6_500;
const FADES: u64 = 400;
/// Its position: ViceHook's own notifications start at 0.86 and extend upwards, and each of the related mods
/// has its own line: 0 Fire Rate Fix, 1 this mod, 2 Dynamic Weather & Seasons.
const LINE: f32 = 1.0;
const Y: f32 = 0.86 - 0.046 * LINE;

/// When the notice is shown: once.
#[derive(Default)]
struct Turn {
    /// The game had a player for the first time; the notice began (ms).
    player: Option<u64>,
    begun: Option<u64>,
}

impl Turn {
    /// From each frame: for how long it is still shown (ms), None where it is not. `player`: there
    /// is one; `news`: there is something to tell, and the game is in front.
    fn step(&mut self, ms: u64, player: bool, news: bool) -> Option<u64> {
        if player {
            self.player.get_or_insert(ms);
        }
        if news && self.player.is_some_and(|at| ms.saturating_sub(at) >= AFTER) {
            self.begun.get_or_insert(ms);
        }
        self.begun.map(|at| SHOWN.saturating_sub(ms.saturating_sub(at))).filter(|&left| left > 0)
    }
}

/// The colours of its ground, its bar and its text (RRGGBBAA) with `left` ms to go: ViceHook's own.
fn colours(left: u64) -> [u32; 3] {
    let fade = (left as f32 / FADES as f32).min(1.0);
    [0x0E11_18E8, 0xFF3E_9AFF, 0xF2F2_F7FFu32].map(|c| c & 0xFFFF_FF00 | ((c & 0xFF) as f32 * fade) as u32)
}

/// As ViceHook draws a notification of its own, whose time cannot be chosen.
fn draw(api: &Api, text: &str, left: u64) {
    let [ground, bar, words] = colours(left);
    api.rect(0.015, Y, 0.30, 0.040, ground);
    api.rect(0.015, Y, 0.004, 0.040, bar);
    api.text(text, 0.026, Y + 0.009, 0.019, words, 0);
}

struct Pending {
    turn: Turn,
    /// The newer version.
    notice: Option<String>,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { turn: Turn { player: None, begun: None }, notice: None });

fn mark() {
    // SAFETY: the process's own environment, as any program sets it; from the script.
    unsafe { std::env::set_var(MARKER, marker()) };
}

/// From the script, each frame.
pub(crate) fn poll(api: &Api) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let Pending { turn, notice } = &mut *pending;
    // SAFETY: a plain query.
    let ms = unsafe { GetTickCount64() };
    let outcome = match OUTCOME.try_lock() {
        Ok(mut o) => o.take(),
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().take(),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    match outcome {
        Some(Outcome::Newer(v)) => {
            api.log(&format!("{}: update available: v{v} (installed: v{VERSION})", crate::NAME));
            *notice = Some(v);
        }
        Some(Outcome::Current) => {
            api.log(&format!("{}: up to date", crate::NAME));
            mark();
        }
        Some(Outcome::Skipped(why)) => {
            // Not marked: a reload of the same copy may ask again, once online.
            api.log(&format!("{}: update check skipped ({why})", crate::NAME));
        }
        None => {}
    }
    if !crate::settings::check_updates() {
        *notice = None;
    }
    let ped = crate::ammo::PLAYER_PED_ID;
    let player = turn.player.is_none() && api.has(ped) && api.ask(ped, &[]) != [0, 0];
    let begun = turn.begun.is_some();
    let left = turn.step(ms, player, !begun && notice.is_some() && api.in_view());
    if !begun && turn.begun.is_some() {
        mark();
        tracing::info!("update: told in the game");
    }
    match (left, &*notice) {
        (Some(left), Some(v)) => draw(api, &crate::lang::fill(NOTICE, &[v, VERSION]), left),
        (None, Some(_)) if begun => *notice = None,
        _ => {}
    }
}

/// The mod leaves the game (a reload), on the script thread: the request is given up at
/// its next step, without waiting. Its handles stay the thread's: WinHTTP forbids closing
/// one while a call on it runs.
pub(crate) fn leave() {
    STOP.store(true, Release);
}

/// Waits up to `most` for the thread to end; whether it has (or there was none).
pub(crate) fn join(most: Duration) -> bool {
    let Some(thread) = THREAD.lock().unwrap_or_else(|e| e.into_inner()).take() else { return true };
    let start = Instant::now();
    while !thread.is_finished() {
        if start.elapsed() >= most {
            // Let go of: it still runs in this module.
            drop(thread);
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = thread.join();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real request: `--ignored`, with a network.
    #[test]
    #[ignore]
    fn github_answers() {
        let body = fetch();
        let tag = body.as_deref().map(|b| tag_name(b).map(str::to_owned));
        println!("fetch: {:?}, tag: {tag:?}", body.as_ref().map(Vec::len));
        assert!(tag.is_ok_and(|t| t.is_some_and(|t| parse(&t).is_some())));
    }

    #[test]
    fn the_tag_is_found() {
        let body = br#"{"url":"x","html_url":"y","id":1,"author":{"login":"kGierek"},"tag_name" :  "v0.2.6","name":"0.2.6","body":"see \"tag_name\": \"v9\""}"#;
        assert_eq!(tag_name(body), Some("v0.2.6"));
        assert_eq!(tag_name(br#"{"tag_name":"0.3.0"}"#), Some("0.3.0"));
        assert_eq!(tag_name(br#"{"body":"no tag \"tag_name\": \"v9\""}"#), None, "escaped in a text is not it");
        let bad: [&[u8]; 6] = [b"", b"{}", br#"{"tag_name": 5}"#, br#"{"tag_name": "v1"#, br#"{"tag_name""#, br#"{"name": "v1"}"#];
        for bad in bad {
            assert_eq!(tag_name(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn versions_are_read() {
        assert_eq!(parse("0.2.0"), Some([0, 2, 0]));
        assert_eq!(parse("v0.2.1"), Some([0, 2, 1]));
        assert_eq!(parse("V1.2"), Some([1, 2, 0]));
        assert_eq!(parse("1"), Some([1, 0, 0]));
        assert_eq!(parse("v4294967295.0.0"), Some([u32::MAX, 0, 0]));
        for bad in ["", "v", "0.2.0-rc1", "1.2.3.4", "1..2", ".1", "1.", "v 1", " 1", "1.2.x", "4294967296", "+1", "-1", "vv1", "１"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn newer_is_newer() {
        let p = |t| parse(t).unwrap();
        assert!(p("0.2.10") > p("v0.2.9"));
        assert!(p("v1.0") > p("0.99.99"));
        assert!(p("0.3") > p("0.2.99"));
        assert!(!(p("v0.2.5") > p("0.2.5")), "the same is not newer");
        assert!(!(p("0.2.4") > p("0.2.5")));
        assert!(parse(VERSION).is_some(), "{VERSION}");
    }

    #[test]
    fn the_notice_is_shown_once_a_while_after_the_player_is_there() {
        let mut t = Turn::default();
        for ms in (1_000..20_000).step_by(20) {
            assert_eq!(t.step(ms, false, true), None, "no player yet");
        }
        assert_eq!(t.step(20_000, true, true), None);
        for ms in (20_020..28_000).step_by(20) {
            assert_eq!(t.step(ms, ms % 40 == 0, true), None, "{ms}");
        }
        assert_eq!([28_000, 28_020, 34_499, 34_500, 34_520, 90_000].map(|ms| t.step(ms, false, true)), [Some(6_500), Some(6_480), Some(1), None, None, None]);
        // Told later, or in front later: at once then, and for as long.
        let mut t = Turn::default();
        t.step(1_000, true, false);
        assert_eq!((t.step(60_000, false, false), t.step(61_000, false, true), t.step(67_499, false, false), t.step(67_500, false, true)), (None, Some(6_500), Some(1), None));
    }

    #[test]
    fn the_notice_looks_like_vicehooks() {
        assert_eq!(colours(SHOWN), [0x0E1118E8, 0xFF3E9AFF, 0xF2F2F7FF]);
        assert_eq!(colours(400), colours(SHOWN));
        assert_eq!(colours(200), [0x0E111874, 0xFF3E9A7F, 0xF2F2F77F]);
        assert_eq!(colours(0), [0x0E111800, 0xFF3E9A00, 0xF2F2F700]);
        assert!((Y - 0.814).abs() < 1e-6, "{Y}");
        assert_eq!(crate::lang::fill(NOTICE, &["0.2.6", "0.2.5"]), "Enhanced Triggers 0.2.6 is out. You have 0.2.5.");
    }
}
