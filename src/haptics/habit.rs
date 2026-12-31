//! Small knocks of the road that follow each other in a row: raised reflectors, joints, low edges, rails. The first ones are felt as
//! they are, each further one is a little weaker, down to a level at which it is still felt ([`WEAKEST`]); after some time without them they
//! are as strong as before. Each kind has a row of its own, so that another one is felt at once. Of two small knocks close to each other only
//! the stronger one is felt.
//!
//! Hard knocks (a pothole, a kerb, a speed bump) have no row: they are always felt as they are. A small one right beside them is not.
//!
//! The skids of the vehicle have such a row as well.
//!
//! road.rs and nearby.rs ask for the share of each knock on the audio thread.

/// The kinds of small knocks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Of {
    /// A raised reflector on the road (nearby.rs).
    Reflector,
    /// A joint between two slabs, or a ridge across the road.
    Joint,
    /// A low edge: a grating, a manhole cover, a patch in the tarmac; and a light knock of a spring.
    Edge,
    /// A rail or a sleeper of a railway.
    Rail,
    /// The tyres lose their grip ([`Habit::another`]).
    Skid,
}
const KINDS: usize = Of::Skid as usize + 1;

/// Number of knocks in a row that are felt as they are, and the number from which on they are at their weakest; and how weak that is for
/// each kind (dB). In between, each one is weaker than the one before by the same amount. A player who drives along a row of reflectors
/// on purpose has to feel all of them, and a driver has to feel every loss of grip.
const FRESH: f32 = 3.0;
const WORN: f32 = 8.0;
const WEAKEST: [f32; KINDS] = [3.0, 8.0, 12.0, 12.0, 6.0];
/// Time without a knock of this kind after which its strength begins to return, and after which all of it has returned (s).
const RETURNS: [f32; 2] = [3.0, 8.0];
/// Of two knocks within this time (s) the second one is left out, unless it is stronger than the first one by the other value (dB).
const APART: f32 = 0.15;
const STRONGER: f32 = 4.0;
/// Two reflectors or two joints within this time (s) are one knock, under two wheels.
const ONE: f32 = 0.015;

/// The knocks of one kind.
#[derive(Clone, Copy)]
struct Row {
    /// How many there have been in a row; after a pause, a part of them.
    many: f32,
    /// Time since the last one (s), and its share.
    ago: f32,
    share: f32,
}

impl Row {
    const NONE: Self = Self { many: 0.0, ago: 99.0, share: 1.0 };

    /// What a pause of this length (s) leaves of the row.
    fn after(&self, ago: f32) -> f32 {
        let [from, to] = RETURNS;
        self.many * (1.0 - ((ago - from) / (to - from)).clamp(0.0, 1.0))
    }

    /// The share of the next knock of this kind.
    fn next(&self, of: Of) -> f32 {
        let worn = ((self.after(self.ago) + 1.0 - FRESH) / (WORN - FRESH)).clamp(0.0, 1.0);
        10f32.powf(-WEAKEST[of as usize] * worn / 20.0)
    }

    /// The next knock comes. `ago`: the time since then (s; negative: until then).
    fn comes(&mut self, of: Of, ago: f32) -> f32 {
        *self = Self { many: (self.after(self.ago) + 1.0).min(WORN), ago, share: self.next(of) };
        self.share
    }
}

pub(super) struct Habit {
    on: bool,
    rows: [Row; KINDS],
    /// The last knock that is felt: the time since then (s; negative: until then), its level (dB), and its kind (None: a hard one).
    last: (f32, f32, Option<Of>),
    /// For the log: number of knocks of each kind that were felt as they are, more weakly, and not at all.
    told: [[u32; 3]; KINDS],
}

impl Habit {
    pub(super) fn new() -> Self {
        Self { on: false, rows: [Row::NONE; KINDS], last: (99.0, 0.0, None), told: [[0; 3]; KINDS] }
    }

    /// Called before each block. `on`: as configured.
    pub(super) fn turn(&mut self, on: bool) {
        if on != self.on {
            *self = Self { on, ..Self::new() };
        }
    }

    /// `seconds` later.
    pub(super) fn step(&mut self, seconds: f32) {
        self.last.0 += seconds;
        self.rows.iter_mut().for_each(|row| row.ago += seconds);
    }

    /// A small knock with this level (dB above the perception threshold) comes in `after` seconds. Returns its share; None: it is
    /// left out.
    pub(super) fn small(&mut self, of: Of, high: f32, after: f32) -> Option<f32> {
        if !self.on {
            return Some(1.0);
        }
        let (ago, last, what) = self.last;
        let apart = (ago + after).abs();
        let row = &self.rows[of as usize];
        if matches!(of, Of::Reflector | Of::Joint) && what == Some(of) && apart < ONE {
            return Some(row.share);
        }
        if apart < APART && high + 20.0 * row.next(of).log10() < last + STRONGER {
            self.told[of as usize][2] += 1;
            return None;
        }
        let share = self.rows[of as usize].comes(of, -after);
        self.count(of, share);
        self.last = (-after, high + 20.0 * share.log10(), Some(of));
        Some(share)
    }

    /// The rear wheels meet what the front wheels have met, whose knock had this share (0: it was left out). `of`: its kind; None: a
    /// hard one. Returns the share of this knock, which is no further one in the row; None: it is left out as well, or it comes too
    /// soon after the last one.
    pub(super) fn again(&mut self, of: Option<Of>, share: f32) -> Option<f32> {
        if !self.on {
            return Some(1.0);
        }
        if share == 0.0 || !self.has_room(self.last.0) {
            return None;
        }
        self.last.0 = 0.0;
        if let Some(of) = of {
            let row = &mut self.rows[of as usize];
            (row.many, row.ago) = (row.after(row.ago), 0.0);
        }
        Some(share)
    }

    /// Another event of a kind that is no knock. Returns its share.
    pub(super) fn another(&mut self, of: Of) -> f32 {
        if !self.on {
            return 1.0;
        }
        let share = self.rows[of as usize].comes(of, 0.0);
        self.count(of, share);
        share
    }

    /// The last knock consists of several ones, the last of which comes in `after` seconds.
    pub(super) fn goes_on(&mut self, after: f32) {
        self.last.0 = -after;
    }

    /// A hard knock is felt now.
    pub(super) fn hard(&mut self) {
        self.last = (0.0, f32::MAX, None);
    }

    /// Whether another knock is felt `after` seconds after the one before it (s).
    pub(super) fn has_room(&self, after: f32) -> bool {
        !self.on || after >= APART
    }

    /// The share of the last knock of this kind, for another part of it.
    pub(super) fn share(&self, of: Of) -> f32 {
        if self.on { self.rows[of as usize].share } else { 1.0 }
    }

    fn count(&mut self, of: Of, share: f32) {
        self.told[of as usize][usize::from(share < 1.0)] += 1;
    }

    /// Summary for the log since the last call. None: there were none.
    pub(super) fn told(&mut self) -> Option<String> {
        let told = std::mem::take(&mut self.told);
        let each: Vec<_> = ["reflectors", "joints", "edges", "rails", "skids"].iter().zip(told).filter(|(_, n)| *n != [0; 3]).map(|(name, [all, less, none])| format!("{name} {all} + {less} weaker + {none} left out")).collect();
        (!each.is_empty()).then(|| format!("small knocks: {}", each.join(", ")))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::Of::*;
    use super::*;

    /// The state is shared with the thread of the mixer, so only one of these tests runs at a time.
    pub(in super::super) fn new(on: bool) -> (Habit, std::sync::MutexGuard<'static, ()>) {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut habit = Habit::new();
        habit.turn(on);
        (habit, one)
    }

    /// The shares (dB) of knocks of this kind at these times (s). None: left out.
    fn at(habit: &mut Habit, of: Of, high: f32, times: &[f32]) -> Vec<Option<f32>> {
        let mut now = 0.0;
        times.iter().map(|&t| {
            habit.step(t - now);
            now = t;
            habit.small(of, high, 0.0).map(|share| (20.0 * share.log10()).round())
        }).collect()
    }

    #[test]
    fn a_row_gets_weaker_from_the_fourth_one_on_and_comes_back() {
        for every in [0.16, 0.5, 2.9] {
            let (mut habit, _one) = new(true);
            let row: Vec<f32> = (0..12).map(|i| every * i as f32).collect();
            assert_eq!(at(&mut habit, Joint, 30.0, &row), [0.0, 0.0, 0.0, -2.0, -3.0, -5.0, -6.0, -8.0, -8.0, -8.0, -8.0, -8.0].map(Some), "every {every} s");
            // After three seconds the strength begins to return.
            let after = |pause: f32| { let mut row = Row { ago: pause, ..habit.rows[Joint as usize] }; (20.0 * row.comes(Joint, 0.0).log10()).round() };
            assert_eq!([0.5, 3.0, 4.0, 5.5, 7.0, 8.0, 60.0].map(after), [-8.0, -8.0, -7.0, -3.0, 0.0, 0.0, 0.0]);
        }
        let (mut habit, _one) = new(true);
        // A row of reflectors is felt to its end.
        assert_eq!(at(&mut habit, Reflector, 30.0, &(0..40).map(|i| 0.3 * i as f32).collect::<Vec<_>>()).last(), Some(&Some(-3.0)));
        habit.step(8.0);
        assert_eq!(at(&mut habit, Reflector, 30.0, &[0.0, 0.3, 0.6, 0.9]), [0.0, 0.0, 0.0, -1.0].map(Some));
    }

    #[test]
    fn each_kind_has_a_row_of_its_own() {
        let (mut habit, _one) = new(true);
        assert_eq!(at(&mut habit, Joint, 27.0, &[0.0, 0.3, 0.6, 0.9, 1.2, 1.5, 1.8, 2.1]).last(), Some(&Some(-8.0)));
        for of in [Reflector, Edge, Rail] {
            habit.step(0.3);
            assert_eq!(habit.small(of, 27.0, 0.0), Some(1.0), "{of:?}");
        }
        habit.step(0.3);
        assert!(habit.small(Joint, 27.0, 0.0).unwrap() < 0.40);
    }

    #[test]
    fn of_two_knocks_close_to_each_other_the_stronger_one_is_felt() {
        let (mut habit, _one) = new(true);
        assert_eq!(habit.small(Edge, 26.0, 0.0), Some(1.0));
        habit.step(0.05);
        assert_eq!((habit.small(Reflector, 28.0, 0.0), habit.small(Joint, 22.0, 0.05)), (None, None), "no more than a little stronger");
        assert_eq!(habit.small(Rail, 36.0, 0.0), Some(1.0));
        habit.step(0.16);
        assert_eq!(habit.small(Reflector, 23.0, 0.0), Some(1.0));
        // One that is due later counts at that time, and two wheels on the same thing are one.
        habit.step(0.5);
        assert_eq!((habit.small(Reflector, 30.0, 0.10), habit.small(Reflector, 30.0, 0.105)), (Some(1.0), Some(1.0)));
        assert_eq!(habit.rows[Reflector as usize].many, 2.0);
        assert_eq!((habit.small(Edge, 26.0, 0.0), habit.has_room(0.1), habit.has_room(0.2)), (None, false, true));
        // Beside a hard one there is no small one. It does not count itself.
        habit.step(0.5);
        habit.hard();
        habit.step(0.1);
        assert_eq!(habit.small(Rail, 38.0, 0.0), None);
        habit.step(0.06);
        assert_eq!(habit.small(Rail, 38.0, 0.0), Some(1.0));
        // One that is hardly felt any more does not take the place of another kind.
        at(&mut habit, Joint, 27.0, &(1..12).map(|i| 0.3 * i as f32).collect::<Vec<_>>());
        habit.step(0.02);
        assert_eq!(habit.small(Edge, 26.0, 0.0), Some(1.0));
    }

    #[test]
    fn the_wheels_behind_have_the_share_of_those_in_front() {
        let (mut habit, _one) = new(true);
        let row = |habit: &mut Habit| at(habit, Edge, 26.0, &(0..10).map(|i| 0.3 * i as f32).collect::<Vec<_>>());
        assert_eq!(row(&mut habit).last(), Some(&Some(-12.0)));
        habit.step(0.2);
        assert_eq!((habit.again(Some(Edge), 0.1), habit.again(Some(Edge), 0.1)), (Some(0.1), None), "the second one comes too soon");
        assert_eq!(habit.rows[Edge as usize].many, WORN, "no further one in the row");
        // A minute later: a hard one is felt behind as in front, and the row is over.
        habit.step(60.0);
        habit.hard();
        habit.step(0.2);
        assert_eq!(habit.again(None, 1.0), Some(1.0));
        habit.step(0.5);
        assert_eq!(habit.small(Edge, 26.0, 0.0), Some(1.0));
        // The wheels behind come long after those in front: the row has faded in between.
        row(&mut habit);
        habit.step(8.0);
        assert_eq!(habit.again(Some(Edge), 0.1), Some(0.1));
        habit.step(0.3);
        assert_eq!(habit.small(Edge, 26.0, 0.0), Some(1.0));
        // What was left out in front is left out behind.
        habit.step(0.3);
        assert_eq!(habit.again(Some(Edge), 0.0), None);
    }

    #[test]
    fn two_wheels_on_the_same_joint_are_one_knock() {
        let (mut habit, _one) = new(true);
        assert_eq!((habit.small(Joint, 28.0, 0.02), habit.small(Joint, 28.0, 0.02), habit.small(Joint, 28.0, 0.032)), (Some(1.0), Some(1.0), Some(1.0)));
        assert_eq!(habit.rows[Joint as usize].many, 1.0);
        // The wheels behind, 0.1 s later: left out.
        habit.step(0.12);
        assert_eq!(habit.small(Joint, 28.0, 0.0), None);
    }

    /// Skids in a row get weaker like the small knocks, but they neither take the place of one nor give way to it.
    #[test]
    fn skids_have_a_row_of_their_own() {
        let (mut habit, _one) = new(true);
        assert_eq!(habit.small(Edge, 26.0, 0.0), Some(1.0));
        let row: Vec<f32> = (0..9).map(|_| { habit.step(2.0); (20.0 * habit.another(Skid).log10()).round() }).collect();
        assert_eq!(row, [0.0, 0.0, 0.0, -1.0, -2.0, -4.0, -5.0, -6.0, -6.0]);
        assert_eq!(habit.small(Reflector, 26.0, 0.0), Some(1.0));
        habit.turn(false);
        assert!((0..9).all(|_| habit.another(Skid) == 1.0));
    }

    #[test]
    fn the_summary_counts_them() {
        let (mut habit, _one) = new(true);
        assert_eq!(habit.told(), None);
        at(&mut habit, Rail, 36.0, &[0.0, 0.05, 0.2, 0.4, 0.6, 0.8]);
        assert_eq!(habit.told().as_deref(), Some("small knocks: rails 3 + 2 weaker + 1 left out"));
    }
}
