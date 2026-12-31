//! Detects incoming calls and messages on the player's phone for haptics/phone.rs. No native reports them, but both are
//! sounds played by the game's scripts, and the title keeps lists of these sounds while they are playing. A message is
//! the sound NOTIFICATION of a phone's bank. Any other sound of a phone's set or bank that starts while the phone is in
//! the pocket is either a ringtone, which lasts until the call is answered, or a short message tone; the result is
//! stored, so that the same sound is known from its start the next time.
//!
//! Diagnostic builds report all sounds that scripts play, to identify further sounds of the phone.

use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::haptics::measure::ON;
use crate::haptics::small::{Does, RINGTONES, does};
use crate::haptics::tattoo::{MACHINE, VISIT};
use crate::loader::peek;
use crate::vh::Api;

/// _GET_MOBILE_PHONE_STATE_FOR_PED (ped) -> int: how the phone is being used; -1: it is in the pocket.
pub(crate) const STATE: u64 = 0xA056_7FFC_02A3_0D36;

/// A list of the sounds that scripts play, in the title's memory: its address, the size of an entry (in units of 8
/// bytes) and the number of entries. An entry holds the hash of its name at index 2 (0: unused) and the address of the
/// entry of its set or bank at index 3. Build 1.0.2.1.
struct List<const LONG: usize, const MANY: usize>(usize);
type Place<const LONG: usize> = [usize; LONG];
/// The sets, the banks and the assets, each followed by the list of the sounds played from them.
const SETS: List<9, 4> = List(0xAA5_26A0);
const SOUNDS: List<16, 16> = List(0xAA5_2808);
const BANKS: List<13, 40> = List(0xAA4_D770);
const OF_BANKS: List<20, 100> = List(0xAA4_E820);
const ASSETS: List<16, 16> = List(0xAA5_3008);
const OF_ASSETS: List<12, 32> = List(0xAA5_3888);
/// Index in the entry of a sound: the active sound itself (0: none). Index in the entry of a set: the address of its
/// table, with the number of its sounds at 0xD and 8 bytes per sound from 0x11 on, the first 4 of which are the hash of
/// its name. The table is sorted by these hashes.
const ITSELF: usize = 5;
const WITHIN: usize = 5;

impl<const LONG: usize, const MANY: usize> List<LONG, MANY> {
    /// The entries in use.
    fn taken(&self, base: usize) -> impl Iterator<Item = Place<LONG>> {
        peek::<[Place<LONG>; MANY]>(base + self.0).into_iter().flatten().filter(|p| p[2] as u32 != 0)
    }

    /// Name hash of the entry at the address `place`.
    fn name(&self, base: usize, place: usize) -> Option<u32> {
        let from = place.checked_sub(base + self.0)?;
        if from % (8 * LONG) != 0 || from / (8 * LONG) >= MANY {
            return None;
        }
        peek::<u32>(place + 16).filter(|name| *name != 0)
    }
}

/// Whether a script plays this sound of this asset (name hashes).
pub(crate) fn plays(base: usize, name: u32, asset: u32) -> bool {
    OF_ASSETS.taken(base).any(|s| s[2] as u32 == name && s[7] as u8 != 0 && ASSETS.name(base, s[3]) == Some(asset))
}

/// Name hashes of the phone's sound sets. The title itself uses the first one.
const PHONES: [u32; 3] = [0x028C_8633, 0x653E_1465, 0x7799_97B4];
/// Typing sound that the title itself plays from the first set. Any set that contains it belongs to a phone, too.
const TYPES: u32 = 0x8869_C087;
/// Sounds of the phone's bank with a known name: NOTIFICATION, a message (1.7 s long); and DIAL_AND_REMOTE_RING and
/// HANG_UP, which belong to calls made by the player.
const NOTIFICATION: u32 = 0x175D_347A;
const OWN_CALLS: [u32; 2] = [0xFBA1_0395, 0xC458_24E7];

/// Handles of the sounds with the name `sound` that scripts are playing now, one for each time it was started.
pub(crate) fn playing(base: usize, sound: u32) -> impl Iterator<Item = usize> {
    OF_BANKS.taken(base).filter(move |s| s[2] as u32 == sound && lives(base, s[ITSELF])).map(|s| s[ITSELF])
}

/// Name hashes of the sounds from the set `set` that scripts are playing now.
pub(crate) fn from_set(base: usize, set: u32) -> impl Iterator<Item = u32> {
    SOUNDS.taken(base).filter(move |s| s[ITSELF] != 0 && SETS.name(base, s[3]) == Some(set)).map(|s| s[2] as u32)
}

/// Name hashes of all sounds in a set.
fn within(base: usize, set: u32) -> Vec<u32> {
    let Some(within) = SETS.taken(base).find(|s| s[2] as u32 == set).map(|s| s[WITHIN]) else { return vec![] };
    let many = peek::<u32>(within.wrapping_add(0xD)).unwrap_or(0).min(512) as usize;
    (0..many).map_while(|i| peek::<u32>(within.wrapping_add(0x11 + 8 * i))).collect()
}

/// Classification of a phone sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Is {
    /// A ringtone, with its index (from 1 on).
    Tone(u8),
    Message,
    /// It belongs to the use of the phone, for example to taking it out.
    Neither,
}

/// The sound that is playing now.
#[derive(Clone, Copy)]
struct Now {
    name: u32,
    since: f64,
    /// Whether the phone had been in the pocket for a while when the sound started.
    pocket: bool,
    /// The classification reported so far.
    told: Option<Is>,
}

/// Time since the phone was last in the hand after which a new sound is not attributed to its use (s).
const AWAY: f64 = 0.8;
/// The phone's state can change by itself when the phone starts to ring: a change within this time after the start of
/// the sound is not attributed to the player (s).
const WITH: f64 = 0.5;
/// Classification of an unknown sound (s). Within `LOOKS` it is not reported, as the phone may just be being taken out.
/// If the phone is out within `TAKES`, the sound belongs to its use. If it is still playing after `LASTS`, it is a
/// ringtone.
const LOOKS: f64 = 0.15;
const TAKES: f64 = 1.0;
const LASTS: f64 = 2.2;
/// Maximum duration of the haptics of a call (s).
const LONGEST: f64 = 40.0;

struct Phone {
    /// The sounds classified so far, and the number of ringtones among them.
    known: Vec<(u32, Is)>,
    tones: u8,
    now: Option<Now>,
    /// Whether the phone is in the hand, since when this state applies, when the phone was last in the hand (s), and
    /// whether it had been in the pocket for a while before it was taken out.
    out: bool,
    since: f64,
    last: f64,
    fresh: bool,
}

impl Phone {
    const NEW: Self = Self { known: Vec::new(), tones: 0, now: None, out: false, since: 0.0, last: 0.0, fresh: false };

    fn known(&self, name: u32) -> Option<Is> {
        self.known.iter().find(|k| k.0 == name).map(|k| k.1)
    }

    fn learns(&mut self, name: u32, is: Is) {
        self.known.retain(|k| k.0 != name);
        self.known.push((name, is));
    }

    /// Updates whether the phone is in the hand. Returns whether it had been in the pocket for a while until now.
    fn is_out(&mut self, at: f64, out: bool) -> bool {
        let away = at - self.last > AWAY;
        if out != self.out {
            (self.out, self.since, self.fresh) = (out, at, out && away);
        }
        if out {
            self.last = at;
            self.fresh && at - self.since < WITH
        } else {
            away
        }
    }

    /// One frame, at `at` (s). `plays`: the phone sounds playing now; `out`: whether the phone is in the hand.
    fn step(&mut self, at: f64, plays: &[u32], out: bool) -> Option<Does> {
        let pocket = self.is_out(at, out);
        // Sounds that are known to belong to the use of the phone are considered last.
        let next = plays.iter().copied().find(|n| self.known(*n) != Some(Is::Neither));
        let gone = |n: &Now| !plays.contains(&n.name) || n.told == Some(Is::Neither) && next.is_some_and(|other| other != n.name);
        if let Some(was) = self.now.take_if(|n| gone(n)) {
            match was.told {
                Some(Is::Tone(_)) => return Some(Does::Rings(0)),
                Some(Is::Message) => self.learns(was.name, Is::Message),
                _ => {}
            }
        }
        if self.now.is_none() {
            self.now = Some(Now { name: next.or(plays.first().copied())?, since: at, pocket, told: None });
        }
        let now = self.now?;
        let (known, goes) = (self.known(now.name), at - now.since);
        let taken = out && now.pocket && self.since > now.since + WITH;
        let is = match (now.told, known) {
            (None, Some(is)) => is,
            // The phone is in the hand: an unknown sound cannot be classified.
            (None, None) if !now.pocket => Is::Neither,
            // The phone is taken out: the sound belongs to that.
            (None | Some(Is::Message), None) if out && goes < TAKES => {
                self.learns(now.name, Is::Neither);
                Is::Neither
            }
            (None, None) if goes < LOOKS => return None,
            (None, None) => Is::Message,
            // The call is answered, the phone is taken out, or the maximum duration is reached.
            (Some(Is::Tone(_)), _) if taken || goes > LONGEST => Is::Neither,
            (Some(Is::Tone(_)), _) | (_, Some(Is::Tone(_))) => return None,
            // A sound that lasts this long is a ringtone, whatever it was classified as before.
            _ if goes > LASTS && now.pocket && !taken => {
                self.tones = (self.tones + 1).min(RINGTONES as u8);
                self.learns(now.name, Is::Tone(self.tones));
                Is::Tone(self.tones)
            }
            _ => return None,
        };
        self.now = Some(Now { told: Some(is), ..now });
        match is {
            Is::Tone(which) => Some(Does::Rings(which)),
            Is::Message => Some(Does::Message),
            Is::Neither => matches!(now.told, Some(Is::Tone(_))).then_some(Does::Rings(0)),
        }
    }
}

/// Handles of the scripts' sounds in the last frame. A new handle is a new sound, also where it has the same name.
struct Started {
    handles: Vec<usize>,
}

impl Started {
    /// The sounds that started since the last frame (name, name of the set or bank). `sounds`: all current ones, with
    /// their handles.
    fn step(&mut self, sounds: &[(usize, u32, u32)]) -> Vec<(u32, u32)> {
        let new = sounds.iter().filter(|s| !self.handles.contains(&s.0)).map(|s| (s.1, s.2)).collect();
        self.handles = sounds.iter().map(|s| s.0).collect();
        new
    }
}

/// Splits the sounds that have just started (name, set or bank): whether one of them is a message, and those that are
/// not the phone's own, as notifications, dialling and ringtones are no interface sounds of an app.
fn split(new: Vec<(u32, u32)>, mut is_phones: impl FnMut(u32) -> bool) -> (bool, Vec<(u32, u32)>) {
    let (phones, others): (Vec<_>, Vec<_>) = new.into_iter().partition(|sound| is_phones(sound.1));
    (phones.iter().any(|sound| sound.0 == NOTIFICATION), others)
}

/// Whether a sound of the phone may be a ringtone or another message tone: not if its name is known.
fn is_open(name: u32) -> bool {
    name != NOTIFICATION && !OWN_CALLS.contains(&name)
}

/// State kept from frame to frame.
struct Watch {
    phone: Phone,
    started: Started,
    /// The sets seen so far, and whether each of them belongs to a phone.
    sets: Vec<(u32, bool)>,
    tells: Tells,
}

impl Watch {
    /// Whether a set belongs to a phone. The result is stored.
    fn is_phones(&mut self, base: usize, set: u32) -> bool {
        if let Some(known) = self.sets.iter().find(|s| s.0 == set) {
            return known.1;
        }
        let within = within(base, set);
        let is = PHONES.contains(&set) || within.contains(&TYPES);
        self.sets.push((set, is));
        if ON && is {
            let names: Vec<String> = within.iter().map(|n| format!("{n:08X}")).collect();
            tracing::info!("phone: a script has the set {set:08X} with {} sounds: {}", within.len(), names.join(" "));
        }
        is
    }
}

/// Called by the script once per frame while calls, messages or interface sounds are needed.
pub(crate) fn poll(api: &Api, player: [u64; 2]) {
    static WATCH: Mutex<Watch> = Mutex::new(Watch { phone: Phone::NEW, started: Started { handles: Vec::new() }, sets: Vec::new(), tells: Tells::NEW });
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    if !api.has(STATE) {
        return;
    }
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let (base, at) = (crate::title::base(), BEGAN.elapsed().as_secs_f64());
    let state = api.ask(STATE, &player)[0] as i32;
    let sets = SOUNDS.taken(base).filter(|s| s[ITSELF] != 0).map(|s| (s[ITSELF], s[2] as u32, SETS.name(base, s[3]).unwrap_or(0)));
    let banks = OF_BANKS.taken(base).filter(|s| lives(base, s[ITSELF])).map(|s| (s[ITSELF], s[2] as u32, BANKS.name(base, s[3]).unwrap_or(0)));
    let sounds: Vec<_> = sets.chain(banks).collect();
    let plays = |name: u32| sounds.iter().any(|sound| sound.1 == name);
    crate::tattoo::frame(api, player, plays(VISIT), plays(MACHINE));
    let new = watch.started.step(&sounds);
    let (message, others) = split(new, |of| watch.is_phones(base, of));
    for (name, of) in others {
        if !crate::shop::played(api, name, of) {
            crate::haptics::menus::played(name, of);
        }
    }
    let plays: Vec<u32> = sounds.into_iter().filter(|s| is_open(s.1) && watch.is_phones(base, s.2)).map(|s| s.1).collect();
    let told = watch.phone.step(at, &plays, state >= 0);
    let message = message.then_some(Does::Message);
    message.into_iter().chain(told).for_each(does);
    if ON {
        watch.tells.step(at, base, state, message.or(told));
        crate::haptics::probe::phone([(state + 1) as u32, plays.first().copied().unwrap_or(0)]);
    }
}

/// Diagnostic builds: reports the sounds that the game's scripts play, to distinguish calls and messages from others.
struct Tells {
    state: i32,
    /// The sounds playing now: kind of list, name hash of the set or bank, name hash of the sound, and start time (s).
    there: Vec<(&'static str, u32, u32, f64)>,
    /// How often each sound has been reported, and the number of lines written.
    times: Vec<((u32, u32), u32)>,
    lines: u32,
}

/// Whether the sound of this handle is still active. A handle consists of the sound's number, its slot, and the part of
/// the title's sound engine that holds the slot.
fn lives(base: usize, handle: usize) -> bool {
    const ENGINE: usize = 0xAB7_3AA0;
    const PART: usize = 0x8AD0;
    let (number, place, part) = (handle as u32, handle >> 32 & 0x7FF, handle >> 48 & 0x1F);
    let at = |first: usize| peek::<usize>(base + ENGINE).filter(|e| *e != 0).map(|e| e + (part & 0xF) * PART + first + 4 * place);
    number != 0 && place != 0x7FF && part & 0xF != 0xF && at(if part & 0x10 != 0 { 0x7608 } else { 0x6208 }).and_then(peek::<u32>) == Some(number)
}

impl Tells {
    const NEW: Self = Self { state: -1, there: Vec::new(), times: Vec::new(), lines: 0 };

    fn say(&mut self, line: std::fmt::Arguments) {
        self.lines += 1;
        if self.lines <= 300 {
            tracing::info!("phone: {line}");
        }
    }

    fn step(&mut self, at: f64, base: usize, state: i32, told: Option<Does>) {
        if std::mem::replace(&mut self.state, state) != state {
            self.say(format_args!("state {state}"));
        }
        if let Some(told) = told {
            self.say(format_args!("{told:?}"));
        }
        let sets = SOUNDS.taken(base).filter(|s| s[ITSELF] != 0).map(|s| ("set", SETS.name(base, s[3]).unwrap_or(0), s[2] as u32));
        let banks = OF_BANKS.taken(base).filter(|s| lives(base, s[ITSELF])).map(|s| ("bank", BANKS.name(base, s[3]).unwrap_or(0), s[2] as u32));
        let assets = OF_ASSETS.taken(base).filter(|s| s[7] as u8 != 0).map(|s| ("asset", ASSETS.name(base, s[3]).unwrap_or(0), s[2] as u32));
        let now: Vec<_> = sets.chain(banks).chain(assets).collect();
        for (list, of, name, since) in std::mem::take(&mut self.there) {
            if now.contains(&(list, of, name)) {
                self.there.push((list, of, name, since));
            } else if self.times.iter().any(|t| t.0 == (of, name) && t.1 <= 5) {
                self.say(format_args!("{name:08X} of the {list} {of:08X} is over after {:.2} s", at - since));
            }
        }
        for (list, of, name) in now {
            if self.there.iter().any(|t| (t.0, t.1, t.2) == (list, of, name)) {
                continue;
            }
            self.there.push((list, of, name, at));
            let i = self.times.iter().position(|t| t.0 == (of, name)).unwrap_or_else(|| { self.times.push(((of, name), 0)); self.times.len() - 1 });
            self.times[i].1 += 1;
            if self.times[i].1 <= 5 {
                self.say(format_args!("a script plays {name:08X} of the {list} {of:08X}, the phone's state is {state}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PULLS_OUT: u32 = 11;
    const PINGS: u32 = 22;
    const SINGS: [u32; 2] = [33, 34];

    /// Runs for `seconds` at 30 frames per second with the phone sounds `plays`; `out`: whether the phone is in the
    /// hand. Returns the events and their times (s).
    fn goes(phone: &mut Phone, at: &mut f64, seconds: f64, plays: &[u32], out: bool) -> Vec<(f64, Does)> {
        let from = *at;
        (0..(seconds * 30.0).round() as i32).filter_map(|_| {
            *at += 1.0 / 30.0;
            phone.step(*at, plays, out).map(|told| (*at - from, told))
        }).collect()
    }

    /// Compares events with a tolerance of two frames.
    fn same(told: Vec<(f64, Does)>, meant: &[(f64, Does)], why: &str) {
        let near = told.len() == meant.len() && told.iter().zip(meant).all(|(a, b)| a.1 == b.1 && (a.0 - b.0).abs() < 0.07);
        assert!(near, "{why}: {told:.2?}, not {meant:?}");
    }

    #[test]
    fn a_message_is_short_and_a_ringtone_lasts_until_the_call_is_answered() {
        let (mut phone, mut at) = (Phone::NEW, 0.0);
        let mut goes = |seconds, plays: &[u32], out| goes(&mut phone, &mut at, seconds, plays, out);
        same(goes(5.0, &[], false), &[], "");
        // An unknown sound: reported with a short delay, as the phone may just be being taken out.
        same(goes(0.9, &[PINGS], false), &[(0.2, Does::Message)], "");
        same(goes(4.0, &[], false), &[], "");
        same(goes(0.9, &[PINGS], false), &[(0.03, Does::Message)], "known from now on");
        // A call: reported as a message at first, and recognized as a ringtone from then on.
        same(goes(5.0, &[SINGS[0]], false), &[(0.2, Does::Message), (2.27, Does::Rings(1))], "");
        same(goes(0.5, &[SINGS[0]], true), &[(0.03, Does::Rings(0))], "the phone is taken out");
        same(goes(9.0, &[], true), &[], "");
        same(goes(2.0, &[], false), &[], "");
        same(goes(3.0, &[SINGS[0]], false), &[(0.03, Does::Rings(1))], "");
        same(goes(3.0, &[], false), &[(0.03, Does::Rings(0))], "they give up");
        same(goes(4.0, &[SINGS[1]], false), &[(0.2, Does::Message), (2.27, Does::Rings(2))], "another ringtone is another one");
        same(goes(60.0, &[SINGS[1]], false), &[(36.07, Does::Rings(0))], "not for ever");
    }

    #[test]
    fn the_use_of_the_phone_is_no_message() {
        let (mut phone, mut at) = (Phone::NEW, 0.0);
        let mut goes = |seconds, plays: &[u32], out| goes(&mut phone, &mut at, seconds, plays, out);
        goes(5.0, &[], false);
        // The phone is taken out: the sound starts one or two frames before the state changes.
        same(goes(0.07, &[PULLS_OUT], false), &[], "");
        same(goes(0.3, &[PULLS_OUT], true), &[], "");
        goes(1.0, &[], true);
        // Sounds while the phone is used and put away remain unclassified.
        same(goes(0.3, &[44], true), &[], "");
        same(goes(0.5, &[45], false), &[], "");
        goes(3.0, &[], false);
        same(goes(0.5, &[PULLS_OUT], false), &[], "known by now");
        same(goes(0.5, &[44], false), &[(0.2, Does::Message)], "");
        goes(3.0, &[], false);
        // The state changes late: the sound is reported once, and classified after that.
        same(goes(0.4, &[46], false), &[(0.2, Does::Message)], "");
        same(goes(0.4, &[46], true), &[], "");
        goes(1.0, &[], true);
        goes(3.0, &[], false);
        same(goes(0.5, &[46], false), &[], "");
        // A message while the phone is in the hand is reported if its tone is known, whatever else is playing.
        goes(1.0, &[], true);
        same(goes(0.5, &[PULLS_OUT, 44], true), &[(0.03, Does::Message)], "");
        goes(1.0, &[], true);
        same(goes(0.5, &[PULLS_OUT], true), &[], "");
        same(goes(0.5, &[PULLS_OUT, 44], true), &[(0.03, Does::Message)], "or was there before");
        // The dialling tone of a call made by the player is not a ringtone, however long it lasts.
        goes(1.0, &[], true);
        same(goes(9.0, &[47], true), &[], "");
        goes(3.0, &[], false);
        same(goes(1.0, &[47], false), &[(0.2, Does::Message)], "nothing is known of it");
    }

    /// The title may change the phone's state as soon as it rings: the call then ends with its ringtone.
    #[test]
    fn a_phone_that_comes_up_by_itself_rings_too() {
        let (mut phone, mut at) = (Phone::NEW, 0.0);
        let mut goes = |seconds, plays: &[u32], out| goes(&mut phone, &mut at, seconds, plays, out);
        goes(5.0, &[], false);
        // The sound is attributed to taking the phone out at first, whichever of the two comes first. The call is
        // answered at once.
        same(goes(0.07, &[], true), &[], "");
        same(goes(1.5, &[SINGS[0]], true), &[], "");
        goes(9.0, &[], true);
        goes(3.0, &[], false);
        same(goes(0.07, &[SINGS[0]], false), &[], "");
        same(goes(4.0, &[SINGS[0]], true), &[(2.17, Does::Rings(1))], "");
        same(goes(5.0, &[], true), &[(0.03, Does::Rings(0))], "");
        goes(3.0, &[], false);
        // Recognized from then on: reported from its start until its end.
        same(goes(0.07, &[SINGS[0]], false), &[(0.03, Does::Rings(1))], "");
        same(goes(4.0, &[SINGS[0]], true), &[], "");
        same(goes(1.0, &[], true), &[(0.03, Does::Rings(0))], "");
    }

    #[test]
    fn each_sound_is_reported_once_when_it_starts() {
        let (mut started, step, back) = (Started { handles: vec![] }, 0xA1, 0xB2);
        assert_eq!(started.step(&[(1, step, 9)]), [(step, 9)]);
        assert_eq!(started.step(&[(1, step, 9)]), [], "still playing");
        assert_eq!(started.step(&[(1, step, 9), (2, step, 9)]), [(step, 9)], "the same sound again while the first one is playing");
        assert_eq!(started.step(&[(2, step, 9), (3, back, 9)]), [(back, 9)]);
        assert_eq!((started.step(&[]), started.step(&[(3, back, 9)])), (vec![], vec![(back, 9)]));
    }

    #[test]
    fn a_notification_of_the_phones_bank_is_a_message() {
        let is_phones = |of: u32| PHONES.contains(&of);
        // A message, a step in a menu, and a call made by the player.
        let (menu, step) = (0xC39B_8368, 0xA360_48B4);
        assert_eq!(split(vec![(NOTIFICATION, PHONES[0])], is_phones), (true, vec![]));
        assert_eq!(split(vec![(step, menu), (NOTIFICATION, PHONES[1])], is_phones), (true, vec![(step, menu)]));
        assert_eq!(split(vec![(OWN_CALLS[0], PHONES[0]), (NOTIFICATION, menu)], is_phones), (false, vec![(NOTIFICATION, menu)]));
        // Dialling lasts as long as a ringtone, but it is a call made by the player.
        assert_eq!([NOTIFICATION, OWN_CALLS[0], OWN_CALLS[1], SINGS[0]].map(is_open), [false, false, false, true]);
    }

    /// Reads simulated lists of the title.
    #[test]
    fn what_scripts_play_is_found_in_the_titles_lists() {
        // Spans all lists, from the first to the last one.
        let mut image = vec![0u64; 0x8000 / 8];
        let base = (image.as_ptr() as usize).wrapping_sub(SETS.0);
        // A set with three sounds, one of them the typing sound. Its table is not aligned.
        let names = [0x1111_1111, TYPES, 0xAAAA_AAAA];
        let mut table = vec![0u8; 0x11];
        table[0xD..].copy_from_slice(&3u32.to_le_bytes());
        names.iter().for_each(|n| { table.extend(n.to_le_bytes()); table.extend([7, 0, 0, 0]); });
        (image[9 + 2], image[9 + WITHIN]) = (0x5555, table.as_ptr() as u64);
        let first = (SOUNDS.0 - SETS.0) / 8;
        let place = |n: usize| first + 16 * n;
        for (n, name, there) in [(0, names[0], 0), (3, names[2], 0x1234_5678), (15, 0, 0x1234_5678)] {
            (image[place(n) + 2], image[place(n) + 3], image[place(n) + ITSELF]) = (name.into(), (base.wrapping_add(SETS.0) + 72) as u64, there);
        }
        assert_eq!(within(base, 0x5555), names);
        assert_eq!((within(base, 0x6666), SETS.name(base, base.wrapping_add(SETS.0) + 72), SETS.name(base, base.wrapping_add(SETS.0) + 71), SETS.name(base, 0)), (vec![], Some(0x5555), None, None));
        let all: Vec<_> = SOUNDS.taken(base).map(|s| (s[2] as u32, s[ITSELF] != 0)).collect();
        assert_eq!(all, [(names[0], false), (names[2], true)]);
        assert_eq!([0x5555, 0x6666].map(|set| from_set(base, set).collect::<Vec<_>>()), [vec![names[2]], vec![]]);
        let mut watch = Watch { phone: Phone::NEW, started: Started { handles: vec![] }, sets: vec![], tells: Tells::NEW };
        assert!(watch.is_phones(base, 0x5555) && watch.is_phones(base, PHONES[0]) && !watch.is_phones(base, 0x6666));
        // Without the title's image in memory.
        assert_eq!((SOUNDS.taken(0).count(), lives(0, 0x0001_0005_0000_0007)), (0, false));
        assert!(image[0] == 0);
    }
}
