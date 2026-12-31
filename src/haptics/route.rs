//! Selects the output mode of the haptics: shared mode through Windows' mixer, or exclusive mode directly to the
//! controller's audio device. Exclusive mode reduces the output latency by 20 to 40 ms (latency.rs), but blocks the
//! controller's speaker and headphone jack for every other stream.
//!
//! It is therefore used only while nothing else needs the device ([`DeviceUse::occupancy`]); otherwise playback
//! switches to shared mode automatically. In exclusive mode only two blocks are buffered, so a late playback thread
//! causes an underrun. Repeated underruns increase the block length. Each underrun also raises the latency until the
//! stream is reopened, which is done during silence.
//!
//! A program that opens the device while it is in exclusive use receives AUDCLNT_E_DEVICE_IN_USE. Windows does not
//! report such an attempt, so exclusive mode does not end because of it.

use std::fmt;

/// An audio session on the controller's output that is not the mod's own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct AudioSession {
    /// File name of the program.
    pub(super) program: String,
    /// In this process: of the launcher or the title.
    pub(super) internal: bool,
    /// At least one of its streams is running.
    pub(super) playing: bool,
}

/// File name of the program from the identifier of an audio session, `endpoint|path%b{GUID}`.
pub(super) fn program_name(identifier: &str) -> String {
    let path = identifier.rsplit_once("%b").map_or(identifier, |(path, _)| path);
    let name = path.rsplit(['\\', '|']).next().unwrap_or(path);
    if name.is_empty() { "unknown program".to_owned() } else { name.to_owned() }
}

/// How the controller's output is used apart from the haptics.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct DeviceUse {
    /// Windows' default output (console or multimedia role), and its default output for communications.
    pub(super) default_output: bool,
    pub(super) communications_output: bool,
    /// Headphones are connected to the controller's jack.
    pub(super) headphones: bool,
    /// None: Windows does not provide a list.
    pub(super) sessions: Option<Vec<AudioSession>>,
}

impl DeviceUse {
    /// Reasons against exclusive mode:
    ///
    /// - The default output for communications is none: Windows assigns this role automatically to a device with a
    ///   microphone, as a controller has, and it says nothing about actual use.
    /// - Opening the device in exclusive mode disconnects all shared-mode streams on it. A session of another program
    ///   therefore counts while it is playing, but not while it only exists. One of the launcher or the title always
    ///   counts: it can carry the title's sounds for the controller's speaker, which may start at any time.
    /// - `exclusive`: the haptics are using the device in exclusive mode. No other session can play then, so the list is
    ///   not evaluated; otherwise a session that is out of date would end exclusive mode again and again.
    pub(super) fn occupancy(&self, exclusive: bool) -> Occupancy {
        let session = |matches: fn(&AudioSession) -> bool| !exclusive && self.sessions.iter().flatten().any(matches);
        Occupancy::FREE
            .with(Occupancy::DEFAULT_OUTPUT, self.default_output)
            .with(Occupancy::HEADPHONES, self.headphones)
            .with(Occupancy::INTERNAL_SESSION, session(|s| s.internal))
            .with(Occupancy::PLAYING_PROGRAM, session(|s| !s.internal && s.playing))
            .with(Occupancy::UNKNOWN_SESSIONS, !exclusive && self.sessions.is_none())
    }
}

/// For the log, including what does not count as occupied.
impl fmt::Display for DeviceUse {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let yes = |is: bool| if is { "yes" } else { "no" };
        write!(
            f,
            "Windows' default output: {}, for communications: {}, headphones connected: {}, other audio sessions: ",
            yes(self.default_output),
            yes(self.communications_output),
            yes(self.headphones),
        )?;
        let Some(sessions) = &self.sessions else { return f.write_str("no list from Windows") };
        if sessions.is_empty() {
            return f.write_str("none");
        }
        for (i, s) in sessions.iter().enumerate() {
            let (separator, process) = (if i > 0 { ", " } else { "" }, if s.internal { ", in this process" } else { "" });
            write!(f, "{separator}{} ({}{process})", s.program, if s.playing { "playing" } else { "idle" })?;
        }
        Ok(())
    }
}

/// The reasons for which the device is not opened in exclusive mode; several can apply at once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Occupancy(u32);

impl Occupancy {
    pub(super) const FREE: Self = Self(0);
    pub(super) const DEFAULT_OUTPUT: Self = Self(1);
    pub(super) const HEADPHONES: Self = Self(2);
    pub(super) const INTERNAL_SESSION: Self = Self(4);
    pub(super) const PLAYING_PROGRAM: Self = Self(8);
    pub(super) const UNKNOWN_SESSIONS: Self = Self(16);

    const TEXTS: [(Self, &str); 5] = [
        (Self::DEFAULT_OUTPUT, "the controller is Windows' default output"),
        (Self::HEADPHONES, "headphones are connected to the controller"),
        (Self::INTERNAL_SESSION, "the launcher or the game has an audio stream on the controller"),
        (Self::PLAYING_PROGRAM, "another program plays on the controller"),
        (Self::UNKNOWN_SESSIONS, "the audio streams on the controller cannot be determined"),
    ];

    /// Texts for the menu, for the reasons that the player can remove; the first one that applies is shown.
    pub(super) const NOTES: [(Self, &str); 5] = [
        (Self::HEADPHONES, "Playing, but a little late: headphones are connected to the controller."),
        (Self::DEFAULT_OUTPUT, "Playing, but a little late: the controller is Windows' default sound output."),
        (Self::PLAYING_PROGRAM, Self::OTHER_SOUND),
        (Self::INTERNAL_SESSION, Self::OTHER_SOUND),
        (Self::UNKNOWN_SESSIONS, Self::OTHER_SOUND),
    ];
    const OTHER_SOUND: &str = "Playing, but a little late: other sound uses the controller.";

    /// See [`Self::NOTES`]. None: exclusive mode is in use, or not used for a different reason.
    pub(super) fn note(self) -> Option<&'static str> {
        Self::NOTES.iter().find(|(reason, _)| self.0 & reason.0 != 0).map(|(_, note)| *note)
    }

    /// With `reason` added if it `applies`.
    pub(super) fn with(self, reason: Self, applies: bool) -> Self {
        if applies { Self(self.0 | reason.0) } else { self }
    }

    /// Encoding for an atomic.
    pub(super) fn to_u32(self) -> u32 {
        self.0
    }

    pub(super) fn from_u32(number: u32) -> Self {
        Self(number)
    }
}

impl fmt::Display for Occupancy {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let texts = Self::TEXTS.iter().filter(|(reason, _)| self.0 & reason.0 != 0).map(|(_, text)| *text);
        f.write_str(&texts.collect::<Vec<_>>().join("; "))
    }
}

/// Why shared mode is used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SharedReason {
    Disabled,
    Occupied(Occupancy),
    /// Exclusive mode failed recently.
    RetryLater,
    /// The device has been free for less than [`CALM`].
    RecentlyFreed,
}

impl fmt::Display for SharedReason {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("as configured"),
            Self::Occupied(occupancy) => occupancy.fmt(f),
            Self::RecentlyFreed => f.write_str("the device was in use until a moment ago"),
            Self::RetryLater => f.write_str("exclusive mode failed, next attempt later"),
        }
    }
}

/// Block lengths in frames: 5, 10 and 20 ms. Measured over 70 minutes, the playback thread is more than 4 ms late once
/// in 5 minutes and more than 8 ms late once in 14 minutes.
const BLOCKS: [u32; 3] = [240, 480, 960];
/// Number of underruns within this time (s) that leads to the next block length. Further underruns within `BURST`
/// seconds belong to the same stall.
const UNDERRUNS: usize = 2;
const PERIOD: f64 = 600.0;
const BURST: f64 = 3.0;
/// The device must have been free for this long before switching back to exclusive mode (s).
const CALM: f64 = 10.0;
/// Delay before the next attempt after a failure, doubled each time up to the second value (s).
const RETRY: [f64; 2] = [60.0, 600.0];

/// All times are in seconds on one clock.
pub(super) struct RoutePolicy {
    block: usize,
    underruns: Vec<f64>,
    last_underrun: f64,
    free_since: Option<f64>,
    not_before: f64,
    failures: i32,
    /// `select` was called before: until then a free device counts as free for long.
    started: bool,
}

impl RoutePolicy {
    pub(super) const fn new() -> Self {
        Self { block: 0, underruns: Vec::new(), last_underrun: f64::MIN, free_since: None, not_before: 0.0, failures: 0, started: false }
    }

    /// The block length for exclusive mode, or the reason for shared mode. `exclusive`: the mode in use.
    pub(super) fn select(&mut self, now: f64, enabled: bool, occupancy: Occupancy, exclusive: bool) -> Result<u32, SharedReason> {
        let started = std::mem::replace(&mut self.started, true);
        if occupancy != Occupancy::FREE {
            self.free_since = None;
            return Err(if enabled { SharedReason::Occupied(occupancy) } else { SharedReason::Disabled });
        }
        let since = *self.free_since.get_or_insert(if started { now } else { f64::MIN });
        if !enabled {
            Err(SharedReason::Disabled)
        } else if now < self.not_before {
            Err(SharedReason::RetryLater)
        } else if !exclusive && now - since < CALM {
            Err(SharedReason::RecentlyFreed)
        } else {
            Ok(BLOCKS[self.block])
        }
    }

    /// An underrun in exclusive mode. Whether the block length increases; None: it belongs to the previous one.
    pub(super) fn on_underrun(&mut self, now: f64) -> Option<bool> {
        if now - self.last_underrun < BURST {
            return None;
        }
        self.last_underrun = now;
        self.underruns.retain(|at| now - at < PERIOD);
        self.underruns.push(now);
        let longer = self.underruns.len() >= UNDERRUNS && self.block + 1 < BLOCKS.len();
        if longer {
            self.block += 1;
            self.underruns.clear();
        }
        Some(longer)
    }

    /// Exclusive mode could not be opened, or its stream failed.
    pub(super) fn on_failure(&mut self, now: f64) {
        self.not_before = now + (RETRY[0] * 2f64.powi(self.failures)).min(RETRY[1]);
        self.failures = (self.failures + 1).min(10);
    }

    /// Exclusive mode has been working for a while.
    pub(super) fn on_success(&mut self) {
        self.failures = 0;
    }

    /// The controller was disconnected: earlier failures do not apply to the next connection.
    pub(super) fn on_disconnect(&mut self) {
        (self.free_since, self.not_before, self.failures, self.started) = (None, 0.0, 0, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: Occupancy = Occupancy::FREE;

    fn device(sessions: &[(&str, bool, bool)]) -> DeviceUse {
        let session = |&(program, internal, playing): &(&str, bool, bool)| AudioSession { program: program.to_owned(), internal, playing };
        DeviceUse { default_output: false, communications_output: false, headphones: false, sessions: Some(sessions.iter().map(session).collect()) }
    }

    #[test]
    fn communications_role_and_idle_sessions_of_other_programs_do_not_occupy_the_device() {
        let used = DeviceUse { communications_output: true, ..device(&[("chat.exe", false, false)]) };
        assert_eq!(used.occupancy(false), FREE);
        assert_eq!(RoutePolicy::new().select(0.0, true, used.occupancy(false), false), Ok(240));
        assert_eq!(
            used.to_string(),
            "Windows' default output: no, for communications: yes, headphones connected: no, other audio sessions: chat.exe (idle)"
        );
        // Actual use counts, with or without the role.
        for communications_output in [false, true] {
            let playing = DeviceUse { communications_output, ..device(&[("chat.exe", false, true)]) };
            assert_eq!(playing.occupancy(false), Occupancy::PLAYING_PROGRAM);
            assert_eq!(DeviceUse { communications_output, headphones: true, ..device(&[]) }.occupancy(false), Occupancy::HEADPHONES);
        }
        assert_eq!(device(&[("game.exe", true, false)]).occupancy(false), Occupancy::INTERNAL_SESSION);
        assert_eq!(DeviceUse { sessions: None, ..device(&[]) }.occupancy(false), Occupancy::UNKNOWN_SESSIONS);
    }

    #[test]
    fn exclusive_mode_ends_for_the_default_output_and_headphones_only() {
        let sessions = [Some(vec![]), None, device(&[("game.exe", true, true), ("chat.exe", false, true)]).sessions];
        for sessions in sessions {
            let used = DeviceUse { sessions, ..device(&[]) };
            assert_eq!(used.occupancy(true), FREE, "{used}");
            assert_eq!(DeviceUse { default_output: true, ..used.clone() }.occupancy(true), Occupancy::DEFAULT_OUTPUT);
            assert_eq!(DeviceUse { headphones: true, ..used }.occupancy(true), Occupancy::HEADPHONES);
        }
    }

    #[test]
    fn all_reasons_are_reported_at_once() {
        let used = DeviceUse { default_output: true, headphones: true, ..device(&[("game.exe", true, false), ("chat.exe", false, true)]) };
        assert_eq!(
            SharedReason::Occupied(used.occupancy(false)).to_string(),
            "the controller is Windows' default output; headphones are connected to the controller; \
             the launcher or the game has an audio stream on the controller; another program plays on the controller"
        );
        assert!(used.to_string().ends_with("other audio sessions: game.exe (idle, in this process), chat.exe (playing)"), "{used}");
        assert!(device(&[]).to_string().ends_with("other audio sessions: none"));
        assert!(DeviceUse { sessions: None, ..used }.to_string().ends_with("other audio sessions: no list from Windows"));
        assert!(Occupancy::TEXTS.iter().all(|(reason, text)| reason.to_string() == *text));
    }

    #[test]
    fn program_name_is_read_from_the_session_identifier() {
        let of = |rest: &str| program_name(&format!(r"{{0.0.0.00000000}}.{{394e043e-b72a-4f85-b6e5-c2928e3d76d7}}|{rest}"));
        assert_eq!(of(r"\Device\HarddiskVolume3\Program Files\a%b\chat.exe%b{00000000-0000-0000-0000-000000000000}"), "chat.exe");
        assert_eq!(of("#%b{A9EF3FD9-4240-455E-A4D5-F2B3301887B2}"), "#");
        assert_eq!([of(""), program_name("")], ["unknown program", "unknown program"]);
    }

    #[test]
    fn a_free_device_is_used_exclusively_from_the_start() {
        let mut p = RoutePolicy::new();
        assert_eq!(p.select(0.0, true, FREE, false), Ok(240));
        assert_eq!(p.select(0.1, true, FREE, true), Ok(240));
        // Disabled in the menu, then enabled again.
        assert_eq!(p.select(5.0, false, FREE, true), Err(SharedReason::Disabled));
        assert_eq!(p.select(6.0, true, FREE, false), Ok(240));
    }

    #[test]
    fn any_other_use_switches_to_shared_mode_until_the_device_is_free_for_ten_seconds() {
        for (used, _) in Occupancy::TEXTS {
            assert_eq!(Occupancy::from_u32(used.to_u32()), used);
            let mut p = RoutePolicy::new();
            assert_eq!(p.select(0.0, true, used, false), Err(SharedReason::Occupied(used)), "at the start");
            p = RoutePolicy::new();
            assert_eq!(p.select(0.0, true, FREE, false), Ok(240));
            assert_eq!(p.select(7.0, true, used, true), Err(SharedReason::Occupied(used)));
            assert_eq!(p.select(8.0, true, FREE, false), Err(SharedReason::RecentlyFreed));
            // Another use in between restarts the ten seconds.
            assert_eq!(p.select(15.0, true, used, false), Err(SharedReason::Occupied(used)));
            assert_eq!(p.select(17.0, true, FREE, false), Err(SharedReason::RecentlyFreed));
            assert_eq!(p.select(26.9, true, FREE, false), Err(SharedReason::RecentlyFreed));
            assert_eq!(p.select(27.1, true, FREE, false), Ok(240));
        }
    }

    #[test]
    fn repeated_underruns_increase_the_block_length() {
        let mut p = RoutePolicy::new();
        assert_eq!([0.0, 700.0, 1400.0, 2100.0].map(|now| p.on_underrun(now)), [Some(false); 4], "one in twelve minutes is tolerated");
        assert_eq!([2100.1, 2100.2, 2101.0, 2102.9].map(|now| p.on_underrun(now)), [None; 4], "all part of one stall");
        assert_eq!(p.select(2110.0, true, FREE, true), Ok(240));
        assert_eq!(p.on_underrun(2150.0), Some(true));
        assert_eq!(p.select(2151.0, true, FREE, true), Ok(480));
        assert_eq!([2200.0, 2300.0, 2400.0, 2500.0].map(|now| p.on_underrun(now)), [Some(false), Some(true), Some(false), Some(false)], "20 ms is the maximum");
        assert_eq!(p.select(2600.0, true, FREE, true), Ok(960));
        // A PC under permanent overload: one underrun per second.
        p = RoutePolicy::new();
        let longer: Vec<u32> = (0..10u32).filter(|&s| p.on_underrun(f64::from(s)) == Some(true)).collect();
        assert_eq!((longer, p.select(10.0, true, FREE, true)), (vec![3, 9], Ok(960)));
    }

    #[test]
    fn failures_are_retried_with_increasing_delay() {
        let mut p = RoutePolicy::new();
        assert_eq!(p.select(0.0, true, FREE, false), Ok(240));
        let mut now = 0.0;
        for delay in [60.0, 120.0, 240.0, 480.0, 600.0, 600.0] {
            p.on_failure(now);
            assert_eq!(p.select(now + delay - 1.0, true, FREE, false), Err(SharedReason::RetryLater));
            now += delay + 0.1;
            assert_eq!(p.select(now, true, FREE, false), Ok(240), "{delay}");
        }
        // After success the delay starts from the beginning.
        p.on_success();
        p.on_failure(now);
        assert_eq!(p.select(now + 61.0, true, FREE, false), Ok(240));
        // Disconnected and connected again: no delay.
        p.on_failure(now + 62.0);
        p.on_disconnect();
        assert_eq!(p.select(now + 63.0, true, FREE, false), Ok(240));
    }
}
