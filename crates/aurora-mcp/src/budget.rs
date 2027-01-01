//! How much a session may ask and how much may reach the grid. The numbers
//! are Aurora's own choice, not Linden Lab's. What a day allows belongs to
//! the account, not to the session: connecting again gives nothing back.

use crate::{Now, Refusal};
use std::time::Instant;

/// The most things one message of the user's own inventory moves.
pub const CHUNK: u32 = 50;
/// The things a session that may make small changes unasked can change since
/// the user's last approval: past it, the user is asked again.
pub const SOFT_CAP: u32 = 25;

/// `rate` a second, at most `burst` at once.
#[derive(Debug, Clone, Copy)]
pub struct Bucket {
    tokens: f64,
    rate: f64,
    burst: f64,
    last: Instant,
}

impl Bucket {
    pub fn new(rate: f64, burst: f64, now: Instant) -> Bucket {
        Bucket {
            tokens: burst,
            rate,
            burst,
            last: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = self.last.max(now);
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
    }

    /// Whether there is one to take.
    pub fn has(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= 1.0
    }

    /// Takes one if there is one.
    pub fn take(&mut self, now: Instant) -> bool {
        let there = self.has(now);
        if there {
            self.tokens -= 1.0;
        }
        there
    }
}

/// What was used today: the viewer keeps it on disk between two starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Daily {
    /// Days since 1970, UTC.
    pub day: u64,
    pub actions: u32,
    pub lookups: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub requests_per_second: f64,
    pub request_burst: f64,
    pub actions_per_second: f64,
    /// Of the actions others see: the user's own inventory has no such limit.
    pub actions_per_day: u32,
    /// Groups of at most [`CHUNK`] changes nobody else sees.
    pub chunks_per_second: f64,
    pub lookups_per_second: f64,
    pub lookups_per_day: u32,
    /// Requests for pictures, whatever the number of pictures in one.
    pub looks_per_second: f64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            requests_per_second: 20.0,
            request_burst: 40.0,
            actions_per_second: 2.0,
            actions_per_day: 1500,
            chunks_per_second: 1.0,
            lookups_per_second: 8.0,
            lookups_per_day: 2000,
            looks_per_second: 0.1,
        }
    }
}

/// The right to send one action to the grid, or one group of changes, used up
/// by sending it: the viewer's send function asks for one, and only the core
/// makes them.
#[derive(Debug)]
#[must_use = "it was taken from the budget"]
pub struct GridToken {
    things: u32,
}

impl GridToken {
    /// How many things it may change.
    pub fn things(&self) -> u32 {
        self.things
    }
}

/// The right to ask the region about one parcel.
#[derive(Debug)]
#[must_use = "it was taken from the budget"]
pub struct LookupToken(());

/// What may reach the grid.
#[derive(Debug)]
pub struct GridBudget {
    limits: Limits,
    actions: Bucket,
    chunks: Bucket,
    lookups: Bucket,
    daily: Daily,
    paused: bool,
}

impl GridBudget {
    pub fn new(limits: Limits, daily: Daily, now: Now) -> GridBudget {
        GridBudget {
            limits,
            // one at a time, evenly
            actions: Bucket::new(limits.actions_per_second, 1.0, now.instant),
            chunks: Bucket::new(limits.chunks_per_second, 1.0, now.instant),
            lookups: Bucket::new(limits.lookups_per_second, limits.lookups_per_second.max(1.0), now.instant),
            daily,
            paused: false,
        }
    }

    /// A clock set back does not start the day again.
    fn today(&mut self, now: Now) {
        if now.day() > self.daily.day {
            self.daily = Daily {
                day: now.day(),
                ..Daily::default()
            };
        }
    }

    pub fn daily(&self) -> Daily {
        self.daily
    }

    /// Actions left today.
    pub fn left(&mut self, now: Now) -> u32 {
        self.today(now);
        self.limits.actions_per_day.saturating_sub(self.daily.actions)
    }

    /// The simulator refused something: nothing more is sent until
    /// [`Self::resume`].
    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Whether anything may be sent at all.
    pub fn open(&self) -> Result<(), Refusal> {
        if self.paused { Err(Refusal::GridPaused) } else { Ok(()) }
    }

    /// Whether `actions` more that others see may be planned today.
    pub fn check(&mut self, actions: u32, now: Now) -> Result<(), Refusal> {
        self.open()?;
        if self.left(now) < actions.max(1) {
            Err(Refusal::DailyBudget)
        } else {
            Ok(())
        }
    }

    /// The right to change `things` of the user's own that nobody else sees.
    pub(crate) fn chunk(&mut self, things: u32, now: Now) -> Option<GridToken> {
        if self.paused || !(1..=CHUNK).contains(&things) || !self.chunks.take(now.instant) {
            return None;
        }
        Some(GridToken { things })
    }

    pub(crate) fn action(&mut self, now: Now) -> Option<GridToken> {
        if self.check(1, now).is_err() || !self.actions.take(now.instant) {
            return None;
        }
        self.daily.actions += 1;
        Some(GridToken { things: 1 })
    }

    pub(crate) fn lookup(&mut self, now: Now) -> Option<LookupToken> {
        self.today(now);
        if self.daily.lookups >= self.limits.lookups_per_day || !self.lookups.take(now.instant) {
            return None;
        }
        self.daily.lookups += 1;
        Some(LookupToken(()))
    }
}

/// The room left for objects the assistant makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectRoom {
    /// Those it made that are still there.
    pub made: u32,
    /// What the parcel can still take.
    pub parcel_free: u32,
    /// The user's setting.
    pub limit: u32,
}

impl ObjectRoom {
    pub const DEFAULT_LIMIT: u32 = 200;
    /// The setting never goes past this.
    pub const MAX_LIMIT: u32 = 1000;

    /// How many more it may make: within the limit, and a tenth of the
    /// parcel's free room always left.
    pub fn left(&self) -> u32 {
        let own = self.limit.min(ObjectRoom::MAX_LIMIT).saturating_sub(self.made);
        own.min(self.parcel_free - self.parcel_free.div_ceil(10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(start: Instant, seconds: f64, day: u64) -> Now {
        Now {
            instant: start + Duration::from_secs_f64(seconds),
            unix: day * 86_400 + 60,
        }
    }

    #[test]
    fn a_burst_then_the_rate() {
        let start = Instant::now();
        let mut bucket = Bucket::new(20.0, 40.0, start);
        assert_eq!((0..100).filter(|_| bucket.take(start)).count(), 40);
        let later = start + Duration::from_millis(500);
        assert_eq!((0..100).filter(|_| bucket.take(later)).count(), 10);
        assert!(!bucket.take(start), "a clock that goes back gives nothing");
        assert!(!bucket.take(later), "nor does its return");
    }

    #[test]
    fn grid_actions_are_two_a_second() {
        let start = Instant::now();
        let mut budget = GridBudget::new(Limits::default(), Daily::default(), at(start, 0.0, 9));
        // asked 60 times a second for ten seconds
        let sent = (0..600)
            .filter(|n| budget.action(at(start, f64::from(*n) / 60.0, 9)).is_some())
            .count();
        assert!((19..=21).contains(&sent), "{sent}");
    }

    #[test]
    fn the_users_own_things_go_fifty_a_second_whatever_the_day_has_left() {
        let start = Instant::now();
        let used = Daily {
            day: 9,
            actions: 1500,
            lookups: 0,
        };
        let mut budget = GridBudget::new(Limits::default(), used, at(start, 0.0, 9));
        assert!(budget.chunk(0, at(start, 0.0, 9)).is_none());
        assert!(budget.chunk(CHUNK + 1, at(start, 0.0, 9)).is_none());
        assert_eq!(budget.chunk(CHUNK, at(start, 0.0, 9)).map(|t| t.things()), Some(50));
        assert!(budget.chunk(1, at(start, 0.5, 9)).is_none());
        assert!(budget.chunk(1, at(start, 1.1, 9)).is_some());
        assert_eq!(budget.daily().actions, 1500, "not counted");
        budget.pause();
        assert!(budget.chunk(1, at(start, 9.0, 9)).is_none());
    }

    #[test]
    fn a_day_ends_and_a_clock_set_back_does_not_start_it_again() {
        let start = Instant::now();
        let used = Daily {
            day: 9,
            actions: 1499,
            lookups: 2000,
        };
        let mut budget = GridBudget::new(Limits::default(), used, at(start, 0.0, 9));
        assert_eq!(budget.left(at(start, 0.0, 9)), 1);
        assert_eq!(budget.check(2, at(start, 0.0, 9)), Err(Refusal::DailyBudget));
        assert!(budget.lookup(at(start, 0.0, 9)).is_none());
        assert!(budget.action(at(start, 0.0, 9)).is_some());
        assert!(budget.action(at(start, 5.0, 9)).is_none());
        assert_eq!(budget.check(1, at(start, 5.0, 9)), Err(Refusal::DailyBudget));
        assert_eq!(budget.left(at(start, 6.0, 8)), 0, "yesterday again");
        assert_eq!(budget.left(at(start, 7.0, 10)), 1500);
        assert!(budget.lookup(at(start, 7.0, 10)).is_some());
        assert_eq!(budget.daily().day, 10);
    }

    #[test]
    fn a_refusal_of_the_region_pauses_the_queue() {
        let start = Instant::now();
        let mut budget = GridBudget::new(Limits::default(), Daily::default(), at(start, 0.0, 9));
        budget.pause();
        assert_eq!(budget.check(1, at(start, 0.0, 9)), Err(Refusal::GridPaused));
        assert!(budget.action(at(start, 0.0, 9)).is_none());
        budget.resume();
        assert!(budget.action(at(start, 0.0, 9)).is_some());
    }

    #[test]
    fn objects_stay_under_the_limit_and_leave_a_tenth_of_the_parcel() {
        let left = |made, parcel_free, limit| ObjectRoom { made, parcel_free, limit }.left();
        assert_eq!(left(0, 5000, 200), 200);
        assert_eq!(left(150, 5000, 200), 50);
        assert_eq!(left(300, 5000, 200), 0);
        assert_eq!(left(0, 100, 200), 90);
        assert_eq!(left(0, 5, 200), 4);
        assert_eq!(left(0, 1, 200), 0);
        assert_eq!(left(0, 0, 200), 0);
        assert_eq!(left(0, 50_000, 40_000), 1000, "the setting is capped");
    }
}
