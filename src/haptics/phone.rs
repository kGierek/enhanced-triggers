//! The phone in the player's pocket: calls and messages.
//!
//! A message is a dry click with each of the two notes of its tone, like a selection in the phone (menus.rs). The notes are taken from the
//! title's mix, so that what is heard and what is felt are one. If they are not found, the tone is another one, and the clicks follow in the
//! same rhythm.
//!
//! A call is the only continuous vibration, as produced by the motor of a real phone. It has the rhythm of the ringtone, at full level at
//! first and then at a lower one.
//!
//! src/phone.rs reports calls and messages, but not which of the title's sounds is the ringtone. The title's own ringtones
//! are known ([`TUNES`]): the motor runs with each of their notes, also while the player tries them in the settings of the
//! phone, where no call is reported. The title's haptics for them are only the melody at a low level, and are muted
//! ([`instead`]). Any other ringtone is identified here: it starts together with the call, is still playing a second
//! later, and has had more than one note by then. Until then, or if none is found, the pattern is two long buzzes and a
//! pause.
//!
//! The vibration is omitted while a much stronger effect is active, such as a gunshot or an explosion, and ends when
//! the call is answered.

use super::{FRAME, LOUDER};
use super::grain::{Grains, Shape::Crisp};
use super::heard::What;
use super::listen::{Begun, Part, Tap, Wants};
use super::rain::{Dice, RATE};

/// Frequency of the simulated vibration motor (Hz), and the share of half that frequency, caused by its imbalance: small,
/// as it is near the resonance of the controller and would be felt as a bass.
/// Level in the right actuator, as a share of its range at 100%; and the relative level in the left one. An event in
/// one hand only is easily missed, so the difference between the hands is only 3 dB. A call lasts far longer than the other
/// small events and is felt much more strongly at the same level: its level relative to theirs.
const TURNS: f32 = 180.0;
const PURR: f32 = 0.12;
const HIGHEST: f32 = 1.118;
const LOUD: f32 = 0.25;
const LEFT: f32 = 0.70;
const CALLS: f32 = 0.55;
/// Time in which the motor starts and stops (s), and the random variation of its frequency from buzz to buzz.
const EDGE: f32 = 0.012;
const UNLIKE: f32 = 0.03;
/// A call has its full level for this long (s), then decreases within this time (s) to this share of it.
const STRONG: f32 = 1.2;
const DOWN: f32 = 2.8;
const LESS: f32 = 0.65;

/// Start and end of each buzz (s) of a call whose ringtone is not identified; and the period after which the pattern
/// repeats (s).
const CALL: [[f32; 2]; 2] = [[0.0, 0.42], [0.60, 1.02]];
const AGAIN: f32 = 2.7;

/// The tone of a message has two notes, each of which is this sound of the title, the second one higher. The title uses the
/// same sound for other tones as well.
const TONE: What = What::Piece(0x2601_4BE2);
/// The click with the first note, and the stronger one with the second note: frequency of the edge and of the body (Hz), level of the
/// body relative to the edge, and level of the edge as a share of the actuators' range at 100%. 32 and 34 dB above the perception
/// threshold (felt.rs) in the right hand, like a step and a selection in the phone, and 3 dB less in the left one ([`POCKET`]).
const TAPS: [([f32; 2], f32, f32); 2] = [([200.0, 125.0], 0.30, 0.45), ([185.0, 112.0], 0.55, 0.56)];
const POCKET: f32 = 0.37;
/// The body starts this much later than the edge (s), and the random variation of frequency and level.
const BODY: f32 = 0.003;
const VARIES: [f32; 2] = [0.03, 0.05];
/// Time between the two notes (s, measured).
const RHYTHM: f32 = 0.069;
/// Two sounds that begin closer together than this are one note; and the time after the message becomes audible at which
/// the tone counts as another one (mixer frames).
const ONE_NOTE: u64 = 1440;
const ANOTHER: u64 = 1920;

/// An effect this many times as strong as the vibration masks it, and for this long after it (s).
const COVERS: f32 = 2.5;
const AFTER: f32 = 0.08;

// Times in frames of the title's mixer (`u64`) and in steps of 256 frames (`u32`).
/// A sound that starts within `BEGINS` after the call is a candidate for the ringtone. The choice is made after `SURE`
/// among those still playing, at the latest after `LOOKS`.
const BEGINS: u64 = 12_000;
const SURE: u64 = 57_600;
const LOOKS: u64 = 240_000;
/// A sound without a note for this long is not the ringtone; and neither is one that still plays this long after the
/// end of the call.
const NO_NOTE: u32 = 750;
const ENDS: u64 = 19_200;
/// Minimum length of a buzz, its maximum length, so that a sustained note does not become a continuous vibration, and
/// the minimum pause between two buzzes.
const SHORTEST: u32 = 12;
const LONGEST: u32 = 80;
const BETWEEN: u32 = 5;
/// A quieter sound is not audible.
const FAINT: f32 = 0.003;

/// Number of ringtones that can be identified.
pub(crate) const RINGTONES: usize = 16;
/// Maximum number of candidates for the ringtone.
const MOST: usize = 64;

/// The banks of the title's ten ringtones.
const TUNES: [What; 10] = {
    let mut all = [What::Bank(17); 10];
    let mut i = 0;
    while i < all.len() {
        all[i] = What::Bank(17 + i as u32);
        i += 1;
    }
    all
};
/// What is listened to: the ringtones and the tone of a message.
const HEARD: [What; TUNES.len() + 1] = {
    let mut all = [TONE; TUNES.len() + 1];
    let mut i = 0;
    while i < TUNES.len() {
        all[i] = TUNES[i];
        i += 1;
    }
    all
};
static TUNE: Wants = Wants(&HEARD);

/// Whether this sound of the title is replaced here.
pub(super) fn instead(what: What) -> bool {
    TUNES.contains(&what)
}

/// A ringtone that plays without a call: its sound, its notes, and the last step processed.
struct Tries {
    sound: Begun,
    notes: Notes,
    step: u64,
}

/// Detects the notes of a ringtone from its level, step by step.
#[derive(Clone, Copy)]
struct Notes {
    /// Recent peak level, peak level of the current note, and the smoothed level before the current step.
    top: f32,
    note: f32,
    was: f32,
    /// Whether the motor runs, for how many steps this has been the case, and whether a note is waiting for the end of
    /// the pause.
    on: bool,
    since: u32,
    waits: bool,
    /// Steps since the last note began.
    ago: u32,
}

impl Notes {
    const NEW: Self = Self { top: 0.0, note: 0.0, was: 0.0, on: false, since: BETWEEN, waits: false, ago: 0 };

    /// Processes one step and returns whether the motor is to run.
    fn step(&mut self, loud: f32) -> bool {
        self.top = loud.max(self.top * 0.9985);
        let begins = loud > FAINT && loud > 0.25 * self.top && loud > 1.35 * self.was;
        (self.since, self.ago) = (self.since + 1, self.ago + 1);
        if self.on {
            self.note = self.note.max(loud);
            // The note has decayed, the next one starts, or the maximum length is reached.
            if self.since >= SHORTEST && (loud < 0.4 * self.note || begins && loud > self.note) || self.since >= LONGEST {
                (self.on, self.since, self.waits) = (false, 0, begins);
            }
        } else if begins || self.waits {
            self.waits = true;
            if self.since >= BETWEEN {
                *self = Self { on: true, note: loud, since: 0, waits: false, ago: 0, ..*self };
            }
        }
        self.was += (loud - self.was) * if loud > self.was { 0.35 } else { 0.15 };
        self.on
    }
}

/// A candidate for the ringtone, and the number of its notes so far.
struct Maybe {
    sound: Begun,
    notes: Notes,
    many: u32,
}

/// An incoming call.
struct Call {
    /// Index of the ringtone, when the script started it, and when it becomes audible (frames of the title's mixer).
    which: usize,
    from: u64,
    heard: u64,
    /// When the call was answered or ended.
    over: Option<u64>,
    /// All audible sounds that start during the call, the candidates among them, and the step up to which these have
    /// been processed.
    all: Tap,
    began: Vec<Maybe>,
    looked: u64,
    /// The ringtone, its notes, and the last step processed.
    tone: Option<Begun>,
    notes: Notes,
    step: u64,
}

/// A message that has arrived and has not had both clicks yet: when the script started its tone and when that is expected to become
/// audible (mixer frames), the number of clicks so far, and when the last note began.
#[derive(Clone, Copy)]
struct Message {
    from: u64,
    heard: u64,
    clicks: usize,
    last: u64,
}

pub(super) struct Phone {
    dice: Dice,
    grains: Grains,
    /// The motor: its phase over two revolutions (0 to 1), its frequency (Hz), its run-up (0 to 1), and its last level.
    turn: f32,
    hz: f32,
    up: f32,
    strong: f32,
    /// The last message, the current call, and the next sample to be generated (in frames of the title's mixer).
    message: Option<Message>,
    call: Option<Call>,
    tries: Option<Tries>,
    at: u64,
    /// The title's ringtones, and the notes of a message, as they begin.
    tunes: Option<Tap>,
    /// The sound of each ringtone, once identified.
    tones: [Option<What>; RINGTONES],
    /// Configured strength, and for how long another effect still masks the vibration (s).
    by: f32,
    covered: f32,
}

/// Steps without another note after which a ringtone of the title counts as one long tone, and has the pattern of a call.
const HELD: u32 = 470;

/// Whether the motor is to run for `sound` at the position `at`. `step`: the last step processed.
fn sings(sound: &Begun, notes: &mut Notes, step: &mut u64, at: u64) -> bool {
    if *step != at / FRAME as u64 {
        *step = at / FRAME as u64;
        notes.step(sound.loud_at(at));
    }
    notes.on || notes.ago > HELD && instead(sound.what) && sound.loud_at(at) > FAINT && within(CALL, (at.saturating_sub(sound.at)) as f32 / RATE % AGAIN)
}

/// Whether the pattern `when` has a buzz at `t` (s).
fn within(when: [[f32; 2]; 2], t: f32) -> bool {
    when.iter().any(|[from, to]| (*from..*to).contains(&t))
}

impl Phone {
    pub(super) const fn new(seed: u64) -> Self {
        Self { dice: Dice(seed | 1), grains: Grains::new(seed.rotate_left(13)), turn: 0.0, hz: TURNS, up: 0.0, strong: 0.0, message: None, call: None, tries: None, at: 0, tunes: None, tones: [None; RINGTONES], by: 0.0, covered: 0.0 }
    }

    /// A script starts the tone of a message at `from`, which becomes audible at about `heard`.
    pub(super) fn message(&mut self, from: u64, heard: u64) {
        self.message = Some(Message { from, heard, clicks: 0, last: 0 });
    }

    /// The next click of the message, for a note that begins at `at`; the next block starts at `from`.
    fn taps(&mut self, at: u64, from: u64) {
        let Some(message) = &mut self.message else { return };
        let n = message.clicks;
        (message.clicks, message.last) = (n + 1, at);
        if n + 1 >= TAPS.len() {
            self.message = None;
        }
        if self.covered > 0.0 {
            return;
        }
        let (hz, body, edge) = TAPS[n];
        let g = &mut self.grains;
        let (pitch, edge) = (g.unlike(VARIES[0]), edge * self.by * g.unlike(VARIES[1]));
        g.strike(at.saturating_sub(from) as f32 / RATE, (hz[0] * pitch, Crisp, edge), (hz[1] * pitch, Crisp, edge * body), BODY, POCKET);
    }

    /// The ringtone `which` starts at `from` and becomes audible at `heard`. None: the call has ended, although its sound may
    /// go on.
    pub(super) fn rings(&mut self, which: Option<usize>, from: u64, heard: u64) {
        match which {
            Some(which) => {
                let which = which % RINGTONES;
                let mut call = Call { which, from, heard, over: None, all: Tap::all(), began: Vec::with_capacity(MOST), looked: 0, tone: None, notes: Notes::NEW, step: 0 };
                // Its sound may have begun before this report.
                if let Some(Tries { sound, notes, step }) = self.tries.take().filter(|t| !t.sound.over()) {
                    self.tones[which] = Some(sound.what);
                    (call.tone, call.notes, call.step) = (Some(sound), notes, step);
                }
                self.call = Some(call);
            }
            None => {
                if let Some(call) = &mut self.call {
                    call.over.get_or_insert(from);
                }
            }
        }
    }

    /// Called before each block. `from`: the title's mixer frame of its first sample; `frames`: its length; `felt`:
    /// level of the other effects; `by`: configured strength.
    pub(super) fn hears(&mut self, from: u64, frames: usize, felt: f32, by: f32) {
        (self.at, self.by) = (from, by);
        if by <= 0.0 {
            (self.message, self.call) = (None, None);
        }
        self.covered = if felt > COVERS * LOUD * by { AFTER } else { self.covered - frames as f32 / RATE };
        let mut tunes = self.tunes.take().unwrap_or_else(|| Tap::new(&TUNE));
        let mut begun = None;
        for sound in tunes.by_ref().filter(|b| !b.already) {
            if sound.what != TONE {
                begun = Some(sound);
            } else if sound.group.part() != Part::Pad && self.message.is_some_and(|m| sound.at >= m.from && (m.clicks == 0 || sound.at >= m.last + ONE_NOTE)) {
                self.taps(sound.at, from);
            }
        }
        self.tunes = Some(tunes);
        if let Some(Message { heard, clicks: 0, .. }) = self.message && from >= heard + ANOTHER {
            // Another tone: both clicks from now on.
            self.taps(from, from);
            self.taps(from + (RHYTHM * RATE) as u64, from);
        }
        self.message.take_if(|m| from >= m.heard + 2 * ANOTHER + (RHYTHM * RATE) as u64);
        // The ringtones that the player tries, each until it ends or the next one begins. Those of a call belong to it.
        if let Some(sound) = begun.filter(|_| by > 0.0 && self.call.is_none()) {
            self.tries = Some(Tries { sound, notes: Notes::NEW, step: 0 });
        }
        self.tries.take_if(|t| by <= 0.0 || t.sound.over() && from > t.sound.at + ENDS);
        let Some(call) = &mut self.call else { return };
        let known = &mut self.tones[call.which];
        for sound in call.all.by_ref().filter(|b| !b.already && matches!(b.group.part(), Part::Effects)) {
            if instead(sound.what) {
                // Known from its first note on.
                (*known, call.tone) = (Some(sound.what), Some(sound));
            } else if *known == Some(sound.what) {
                // Set again each time the ringtone restarts.
                call.tone = Some(sound);
            } else if known.is_none() && sound.at < call.from + BEGINS && call.began.len() < MOST {
                call.began.push(Maybe { sound, notes: Notes::NEW, many: 0 });
            }
        }
        if !call.began.is_empty() {
            let steps = call.looked..from / FRAME as u64;
            call.looked = steps.end;
            call.began.retain_mut(|m| {
                for step in steps.start.max(m.sound.at / FRAME as u64)..steps.end {
                    let was = m.notes.on;
                    m.many += u32::from(m.notes.step(m.sound.loud_at(step * FRAME as u64)) && !was);
                }
                !m.sound.over()
            });
            if from >= call.from + SURE {
                // The loudest candidate with more than one note.
                let tone = call.began.iter().filter(|m| m.many > 1).max_by(|a, b| a.sound.loud().total_cmp(&b.sound.loud()));
                if let Some(Maybe { sound, notes, .. }) = tone {
                    (call.tone, call.notes, call.step, *known) = (Some(*sound), *notes, call.looked, Some(sound.what));
                }
                if known.is_some() || from >= call.from + LOOKS {
                    call.began.clear();
                }
            }
        }
        // The identified sound is not the ringtone (for example an engine or rain that started with the call), or it is
        // not playing this time.
        let lasts = call.over.is_some_and(|over| from > over + ENDS) && call.tone.is_some_and(|b| !b.over());
        if known.is_some_and(|known| !instead(known)) && (lasts || call.notes.ago > NO_NOTE || call.tone.is_none() && from >= call.from + SURE) {
            (*known, call.tone, call.notes) = (None, None, Notes::NEW);
            // No second search during this call.
            call.from = 0;
        }
        if call.over.is_some_and(|over| from > over + ENDS) {
            self.call = None;
        }
    }

    /// Level at which the motor is to run at this sample, or None.
    fn wanted(&mut self, at: u64) -> Option<f32> {
        let since = |then: u64| (at as i64 - then as i64) as f32 / RATE;
        if self.call.is_none() {
            let Tries { sound, notes, step } = self.tries.as_mut()?;
            return sings(sound, notes, step, at).then_some(CALLS);
        }
        let call = self.call.as_mut().filter(|c| c.over.is_none_or(|over| at < over))?;
        let t = since(call.heard);
        let on = if self.tones[call.which].is_some() {
            match &call.tone {
                Some(tone) => sings(tone, &mut call.notes, &mut call.step, at),
                None => {
                    if std::mem::replace(&mut call.step, at / FRAME as u64) != at / FRAME as u64 {
                        call.notes.step(0.0);
                    }
                    call.notes.on
                }
            }
        } else {
            t >= 0.0 && within(CALL, t % AGAIN)
        };
        on.then(|| CALLS * (1.0 - (1.0 - LESS) * ((t - STRONG) / DOWN).clamp(0.0, 1.0)))
    }

    /// Adds the clicks and the vibration to a part of the block and returns their level, that of a click a moment ahead (order.rs).
    pub(super) fn add(&mut self, to: &mut [[f32; 2]]) -> f32 {
        self.grains.blend(to);
        let mut loud = self.grains.soon(super::order::AHEAD).min(1.0) / LOUDER;
        if self.call.is_none() && self.tries.is_none() && self.up == 0.0 {
            self.at += to.len() as u64;
            return loud;
        }
        for to in to {
            let strong = self.wanted(self.at).filter(|_| self.covered <= 0.0);
            self.at += 1;
            let goes = 1.0 / (EDGE * RATE);
            if self.up == 0.0 && strong.is_some() {
                (self.turn, self.hz) = (0.0, TURNS * (1.0 + UNLIKE * (2.0 * self.dice.roll() - 1.0)));
            }
            self.up = if strong.is_some() { self.up + goes } else { self.up - goes }.clamp(0.0, 1.0);
            if self.up == 0.0 {
                continue;
            }
            // The level is kept while the motor stops.
            self.strong = strong.unwrap_or(self.strong);
            self.turn = (self.turn + 0.5 * self.hz / RATE).fract();
            let half = std::f32::consts::TAU * self.turn;
            let wave = ((2.0 * half).sin() + PURR * (half + 0.6).sin()) / HIGHEST;
            let is = LOUD * self.by * self.strong / LOUDER;
            let x = is * self.up * self.up * (3.0 - 2.0 * self.up) * wave;
            loud = loud.max(is);
            *to = [to[0] + LEFT * x, to[1] + x];
        }
        loud
    }
}

#[cfg(test)]
mod tests {
    use super::super::{RING, felt, listen};
    use super::*;

    /// Source numbers that no other test uses.
    const ID: u16 = 3400;
    const SINGS: What = What::Bank(900);
    /// Delay of the actuators' signal relative to the title's mixer (mixer frames of 256 samples), and the delay until
    /// a call becomes audible (frames).
    const LAG: u64 = 3;
    const LATE: u64 = 3360;
    const FRAMES: f32 = 187.5;

    /// The title's mixer and the sound thread, for exclusive use by one test.
    struct Pad {
        phone: Phone,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Pad {
        fn new() -> Self {
            let one = super::super::tests::one();
            (0..40).for_each(|_| RING.push(&[0.0; FRAME], &[0.0; FRAME]));
            Self { phone: Phone::new(5), _one: one }
        }

        fn rings(&mut self, which: Option<usize>) {
            self.phone.rings(which, RING.got(), RING.got() + LATE);
        }

        /// Runs for `seconds` and returns the signal at the actuators, starting with the sample that is audible at the
        /// time of the call. `felt`: level of the other effects; `sounds`: the title's sounds at a time (s from now),
        /// each with its source, its identification and its level.
        fn goes(&mut self, seconds: f32, felt: f32, sounds: &dyn Fn(f32) -> Vec<(u16, What, f32)>) -> Vec<[f32; 2]> {
            let mut all = Vec::new();
            for n in 0..(seconds * FRAMES) as usize + LAG as usize {
                let at = RING.got();
                // At least one sound is always playing.
                listen::heard_in_tests(ID, What::Made, 0, 0.001, at);
                for (id, what, loud) in sounds(n as f32 / FRAMES) {
                    listen::heard_in_tests(ID + id, what, 0, loud, at);
                }
                RING.push(&[0.0; FRAME], &[0.0; FRAME]);
                listen::frame();
                self.phone.hears(at + FRAME as u64 - LAG * FRAME as u64, FRAME, felt, 1.0);
                let mut block = [[0.0; 2]; FRAME];
                block.chunks_mut(128).for_each(|piece| _ = self.phone.add(piece));
                all.extend(block.map(|x| x.map(|x| x * LOUDER)));
            }
            all.split_off((LAG as usize - 1) * FRAME)
        }
    }

    fn quiet(_: f32) -> Vec<(u16, What, f32)> {
        vec![]
    }

    /// Start and end of each buzz (s), and its level in the right hand.
    fn buzzes(of: &[[f32; 2]]) -> Vec<([f32; 2], f32)> {
        let (mut all, mut last): (Vec<([f32; 2], f32)>, usize) = (vec![], 0);
        for (i, x) in of.iter().enumerate().filter(|(_, x)| x[1].abs() > 0.01) {
            // Longer than half a period of the motor.
            if all.is_empty() || i - last > 400 {
                all.push(([i as f32 / RATE; 2], 0.0));
            }
            let now = all.last_mut().unwrap();
            (now.0[1], now.1, last) = (i as f32 / RATE, now.1.max(x[1].abs()), i);
        }
        all
    }

    fn near(a: f32, b: f32, by: f32) -> bool {
        (a - b).abs() < by
    }

    /// Beginning of each click (s), and its level above the perception threshold in both hands (dB).
    fn clicks(of: &[[f32; 2]]) -> Vec<(f32, [f32; 2])> {
        let mut starts: Vec<usize> = vec![];
        for i in (0..of.len()).filter(|&i| of[i][1].abs() > 0.01) {
            if starts.last().is_none_or(|last| i - last > 1920) {
                starts.push(i);
            }
        }
        starts.iter().map(|&i| (i as f32 / RATE, [0, 1].map(|hand| felt::over(&of[i.saturating_sub(480)..(i + 1920).min(of.len())].iter().map(|x| x[hand]).collect::<Vec<_>>())))).collect()
    }

    /// The tone of a message as the title plays it: the first note at `at` (s) for 0.1 s, the second one 69 ms later.
    fn dings(at: f32) -> impl Fn(f32) -> Vec<(u16, What, f32)> {
        move |t| [(1, at, 0.1), (2, at + RHYTHM, 0.75)].iter().filter(|(_, from, long)| (*from..from + long).contains(&t)).map(|(id, ..)| (*id, TONE, 0.06)).collect()
    }

    #[test]
    fn a_message_is_a_dry_click_with_each_note_of_its_tone() {
        let mut pad = Pad::new();
        for at in [0.07, 0.05, 0.10] {
            pad.phone.message(RING.got(), RING.got() + LATE);
            let of = pad.goes(1.0, 0.1, &dings(at));
            let all = clicks(&of);
            let [(a, one), (b, other)] = all[..] else { panic!("{at}: {all:?}") };
            assert!(near(a, at, 0.007) && near(b - a, RHYTHM, 0.007), "{at}: {all:?}");
            assert!((30.0..33.5).contains(&one[1]) && (32.5..36.0).contains(&other[1]) && other[1] > one[1] + 1.0, "{all:?}");
            assert!([one, other].iter().all(|[left, right]| (2.0..4.0).contains(&(right - left))), "{all:?}");
            // Each click is over within 25 ms: nothing vibrates between the two notes or after them.
            let quiet = |from: f32, to: f32| of[(from * RATE) as usize..(to * RATE) as usize].iter().all(|x| x[1].abs() < 0.01);
            assert!(quiet(a + 0.025, b - 0.002) && quiet(b + 0.027, 1.0), "{at}");
            assert!(pad.phone.message.is_none() && pad.phone.up == 0.0 && pad.phone.grains.rests());
        }
        assert_eq!(pad.phone.add(&mut [[0.0; 2]; 64]), 0.0);
        // The same sound without a message, as in other tones of the title: nothing.
        assert!(clicks(&pad.goes(0.5, 0.0, &dings(0.1))).is_empty());
    }

    #[test]
    fn a_message_with_another_tone_has_the_same_two_clicks() {
        let mut pad = Pad::new();
        pad.phone.message(RING.got(), RING.got() + LATE);
        let all = clicks(&pad.goes(1.0, 0.0, &quiet));
        assert!(all.len() == 2 && near(all[0].0, 0.115, 0.012) && near(all[1].0 - all[0].0, RHYTHM, 0.003), "{all:?}");
        assert!(pad.phone.message.is_none());
        // Under something much stronger there is none, and it does not follow later.
        pad.phone.message(RING.got(), RING.got() + LATE);
        assert!(clicks(&pad.goes(0.5, COVERS * LOUD * 1.1, &dings(0.07))).is_empty() && clicks(&pad.goes(0.5, 0.0, &quiet)).is_empty());
    }

    #[test]
    fn a_call_is_two_long_ones_and_a_pause_and_gets_weaker() {
        let mut pad = Pad::new();
        pad.rings(Some(0));
        let of = pad.goes(8.0, 0.0, &quiet);
        let all = buzzes(&of);
        let starts: Vec<f32> = all.iter().map(|b| b.0[0] - 0.07).collect();
        assert!(starts.len() == 6 && starts.iter().zip([0.0, 0.6, 2.7, 3.3, 5.4, 6.0]).all(|(a, b)| near(*a, b, 0.012)), "{starts:?}");
        assert!(all.iter().all(|b| near(b.0[1] - b.0[0], 0.425, 0.015)));
        assert!(all[0].1 > 0.9 * CALLS * LOUD && near(all[5].1 / all[0].1, LESS, 0.03) && all.windows(2).all(|w| w[1].1 <= w[0].1 + 0.002), "{all:?}");
        let first = felt::best(&of[..48_000]);
        assert!((25.0..27.5).contains(&first), "{first}");
        // The reduced level is still well above the perception threshold.
        assert!((17.0..24.0).contains(&felt::best(&of[5 * 48_000..])), "{}", felt::best(&of[5 * 48_000..]));
        // The call is answered.
        pad.rings(None);
        assert!(buzzes(&pad.goes(3.0, 0.0, &quiet)).iter().all(|b| b.0[1] < 0.02) && pad.phone.call.is_none());
    }

    /// A repeated ringtone of three short notes and a longer one, each of which decays.
    const NOTES: [[f32; 2]; 4] = [[0.0, 0.12], [0.25, 0.12], [0.5, 0.12], [1.0, 0.4]];
    fn tone(t: f32) -> f32 {
        let t = t.max(0.0) % 2.0;
        NOTES.iter().filter(|[at, _]| t >= *at).map(|[at, long]| 0.1 * (-(t - at) / long).exp()).last().unwrap()
    }

    /// Ambient sounds of a street, and the ringtone from 0.07 s until `rings`.
    fn street(t: f32, rings: f32) -> Vec<(u16, What, f32)> {
        let mut all = vec![(1, What::Bank(35), if (t * 2.0).fract() < 0.1 { 0.3 } else { 0.0 }), (2, What::Made, 0.2)];
        if (t * 2.0).fract() < 0.1 {
            // Footsteps of a ped, each from another source.
            all.push((10 + (t * 2.0) as u16, What::Bank(1571), 0.4));
        }
        if (0.07..rings).contains(&t) {
            all.push((3, SINGS, tone(t - 0.07)));
        }
        all
    }

    #[test]
    fn it_buzzes_with_the_notes_of_its_ringtone_once_that_is_known() {
        let mut pad = Pad::new();
        // Sounds that play before the call.
        pad.goes(0.5, 0.0, &|t| street(t, 0.0));
        pad.rings(Some(2));
        let all = buzzes(&pad.goes(6.0, 0.0, &|t| street(t, 9.0)));
        assert!(near(all[0].0[1] - all[0].0[0], 0.425, 0.015), "the ringtone is not known yet: {all:?}");
        assert_eq!(pad.phone.tones[2], Some(SINGS));
        let on_notes = |all: &[([f32; 2], f32)], from: f32| {
            let meant: Vec<f32> = (0..3).flat_map(|n| NOTES.map(|note| note[0] + 2.0 * n as f32 + 0.07)).filter(|t| (from..5.9).contains(t)).collect();
            let is: Vec<f32> = all.iter().map(|b| b.0[0]).filter(|t| *t > from - 0.02 && *t < 5.9).collect();
            assert!(is.len() == meant.len() && is.iter().zip(&meant).all(|(a, b)| near(*a, *b, 0.015)), "{is:?} {meant:?}");
        };
        on_notes(&all, 2.0);
        pad.rings(None);
        pad.goes(1.0, 0.0, &|t| street(t, 0.05));
        assert!(pad.phone.call.is_none() && pad.phone.tones[2] == Some(SINGS), "over with the call");
        // The next call has its rhythm from the start. This does not identify another ringtone.
        pad.rings(Some(2));
        on_notes(&buzzes(&pad.goes(6.0, 0.0, &|t| street(t, 9.0))), 0.0);
        pad.rings(None);
        pad.goes(1.0, 0.0, &quiet);
        pad.rings(Some(3));
        assert!(buzzes(&pad.goes(1.0, 0.0, &quiet))[0].0[1] > 0.4);
        assert_eq!(pad.phone.tones[3], None);
    }

    /// One of the title's ringtones, without a call: each of its notes is a buzz at the full level, for as long as it plays, and
    /// the next one replaces it. In a call its rhythm is known from the first note on.
    #[test]
    fn a_ringtone_without_a_call_has_its_rhythm_too() {
        let mut pad = Pad::new();
        let plays = |bank: u32, from: f32, until: f32| move |t: f32| if (from..until).contains(&t) { vec![(3 + bank as u16, What::Bank(bank), tone(t - from))] } else { vec![] };
        // A tap receives only what begins after its creation.
        pad.goes(0.1, 0.0, &quiet);
        let of = buzzes(&pad.goes(7.0, 0.0, &plays(19, 0.07, 6.07)));
        let starts: Vec<f32> = of.iter().map(|b| b.0[0] - 0.07).collect();
        let meant: Vec<f32> = [0.0, 2.0, 4.0].iter().flat_map(|from| NOTES.map(|n| n[0] + from)).collect();
        assert!(starts.len() == 12 && starts.iter().zip(&meant).all(|(a, b)| near(*a, *b, 0.03)), "{starts:?}");
        assert!(of.iter().all(|b| near(b.1, CALLS * LOUD, 0.05 * LOUD)), "no weaker towards the end: {of:?}");
        assert!(pad.phone.tries.is_none() && buzzes(&pad.goes(1.0, 0.0, &quiet)).is_empty(), "over with its sound");
        // One long tone has the pattern of a call.
        let held = |bank: u32| move |t: f32| if (0.05..9.0).contains(&t) { vec![(3 + bank as u16, What::Bank(bank), 0.1)] } else { vec![] };
        let of = buzzes(&pad.goes(8.5, 0.0, &held(17)));
        assert!(of.len() == 6 && of[1..5].iter().all(|b| b.0[0] > 2.5 && near(b.0[1] - b.0[0], 0.425, 0.03)), "{of:?}");
        pad.goes(1.0, 0.0, &quiet);
        // Another one, and then a sound that is none.
        assert_eq!(buzzes(&pad.goes(1.9, 0.0, &plays(26, 0.05, 1.9))).len(), 4);
        pad.goes(0.5, 0.0, &quiet);
        assert!(buzzes(&pad.goes(1.9, 0.0, &plays(27, 0.05, 1.9))).is_empty());
        pad.rings(Some(5));
        let of = buzzes(&pad.goes(1.4, 0.0, &plays(23, 0.07, 9.0)));
        assert!(pad.phone.tones[5] == Some(What::Bank(23)) && of.len() == 4 && near(of[1].0[0] - of[0].0[0], 0.25, 0.03), "{of:?}");
        // Off.
        pad.rings(None);
        pad.goes(1.0, 0.0, &quiet);
        pad.goes(0.3, 0.0, &plays(20, 0.05, 9.0));
        pad.phone.hears(RING.got(), FRAME, 0.0, 0.0);
        assert!(pad.phone.tries.is_none());
        assert!((17..=26).all(|bank| instead(What::Bank(bank))) && ![16, 27].iter().any(|&bank| instead(What::Bank(bank))));
    }

    /// The sound of a call may begin before the call is reported, and may go on after its end: it has its rhythm from the
    /// report on, and no vibration after the end.
    #[test]
    fn a_call_begins_and_ends_with_its_reports() {
        let mut pad = Pad::new();
        let tune = |from: f32| move |t: f32| vec![(3, What::Bank(21), tone(t + from))];
        pad.goes(0.1, 0.0, &quiet);
        for known in [false, true] {
            assert_eq!(pad.phone.tones[4].is_some(), known);
            pad.goes(0.05, 0.0, &tune(0.0));
            pad.rings(Some(4));
            let of = buzzes(&pad.goes(3.9, 0.0, &tune(0.05)));
            assert!((7..=9).contains(&of.len()), "known {known}: {of:?}");
            pad.rings(None);
            pad.goes(0.1, 0.0, &tune(3.95));
            assert!(buzzes(&pad.goes(4.0, 0.0, &tune(4.05))).is_empty(), "after the end");
            pad.goes(1.0, 0.0, &quiet);
        }
    }

    /// Other sounds that start with the call: one without notes, and one that still plays after the call.
    #[test]
    fn an_engine_is_no_ringtone() {
        let mut pad = Pad::new();
        let engine = |t: f32| if t > 0.1 { vec![(4, What::Bank(907), 0.2 + 0.02 * (9.0 * t).sin())] } else { vec![] };
        pad.rings(Some(0));
        assert_eq!(buzzes(&pad.goes(8.0, 0.0, &engine)).len(), 6, "two long ones and a pause");
        assert_eq!(pad.phone.tones[0], None);
        // A sound that was identified as the ringtone, but is continuous now.
        pad.rings(None);
        pad.goes(0.6, 0.0, &quiet);
        pad.phone.tones[0] = Some(What::Bank(907));
        pad.rings(Some(0));
        let all = buzzes(&pad.goes(9.0, 0.0, &engine));
        assert!(all[0].0[0] < 0.2 && all[1].0[0] > 4.0 && all.len() > 2 && pad.phone.tones[0].is_none(), "{all:?}");
        pad.rings(None);
        pad.goes(1.0, 0.0, &engine);
        // A sound with a rhythm that is not the ringtone.
        let pump = |t: f32| vec![(5, What::Bank(908), if t > 0.05 { 0.2 * (-(t * 3.0).fract() * 5.0).exp() } else { 0.0 })];
        pad.goes(0.2, 0.0, &quiet);
        pad.rings(Some(0));
        pad.goes(3.0, 0.0, &|t| if t < 0.05 { vec![] } else { pump(t) });
        assert_eq!(pad.phone.tones[0], Some(What::Bank(908)));
        pad.rings(None);
        pad.goes(1.0, 0.0, &|t| pump(t + 3.0));
        assert!(pad.phone.tones[0].is_none() && pad.phone.call.is_none(), "it goes on without a call");
    }

    #[test]
    fn a_shot_masks_it_and_the_option_switches_it_off() {
        let mut pad = Pad::new();
        pad.rings(Some(0));
        assert!(buzzes(&pad.goes(1.0, COVERS * LOUD * 1.1, &quiet)).is_empty(), "under something stronger");
        assert!(!buzzes(&pad.goes(3.0, COVERS * LOUD * 0.9, &quiet)).is_empty(), "an engine under load");
        pad.phone.hears(RING.got(), FRAME, 0.0, 0.0);
        assert!(pad.phone.call.is_none() && pad.phone.message.is_none());
    }

    #[test]
    fn a_note_that_goes_on_does_not_hum() {
        let mut notes = Notes::NEW;
        let of = |notes: &mut Notes, long: usize, loud: &dyn Fn(usize) -> f32| (0..long).map(|n| notes.step(loud(n))).collect::<Vec<bool>>();
        let held = of(&mut notes, 400, &|_| 0.1);
        assert!(held[..LONGEST as usize].iter().all(|on| *on) && !held[LONGEST as usize + 2..].iter().any(|on| *on));
        // Notes in quick succession remain separate buzzes.
        let mut notes = Notes::NEW;
        let fast = of(&mut notes, 400, &|n| 0.1 * (-((n % 20) as f32) / 5.0).exp());
        let starts = fast.windows(2).filter(|w| w[1] && !w[0]).count();
        assert!((18..=20).contains(&starts), "{starts} of 20");
        // Silence, interrupted by levels below the limit of audibility.
        let mut notes = Notes::NEW;
        assert!(!of(&mut notes, 100, &|n| if n % 10 == 0 { FAINT * 0.9 } else { 0.0 }).contains(&true));
    }
}
