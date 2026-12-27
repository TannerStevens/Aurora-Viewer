//! How often a client may knock: a token bucket, and the refusals counted
//! before it is closed. Aurora's own.

use std::time::{Duration, Instant};

/// Rate refusals older than this are forgiven: a long-lived client that
/// goes over the rate now and then is not closed for it.
pub const STRIKE_WINDOW: Duration = Duration::from_secs(10);

/// The rate refusals of one connection, counted within [`STRIKE_WINDOW`].
#[derive(Debug, Clone)]
pub struct Strikes {
    count: u32,
    since: Instant,
}

impl Strikes {
    pub fn new(now: Instant) -> Strikes {
        Strikes { count: 0, since: now }
    }

    /// One more refusal: how many in the current window.
    pub fn add(&mut self, now: Instant) -> u32 {
        if now.saturating_duration_since(self.since) > STRIKE_WINDOW {
            self.count = 0;
            self.since = now;
        }
        self.count += 1;
        self.count
    }
}

/// A token bucket: `rate` tokens a second, at most `burst`.
#[derive(Debug, Clone)]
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

    /// Takes a token if there is one.
    pub fn take(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_then_the_rate() {
        let start = Instant::now();
        let mut bucket = Bucket::new(20.0, 40.0, start);
        assert_eq!((0..100).filter(|_| bucket.take(start)).count(), 40);
        // half a second later: ten more
        let later = start + Duration::from_millis(500);
        assert_eq!((0..100).filter(|_| bucket.take(later)).count(), 10);
        // an hour of silence refills the burst, not more
        let much_later = later + Duration::from_secs(3600);
        assert_eq!((0..100).filter(|_| bucket.take(much_later)).count(), 40);
        // a clock that goes back never gives tokens
        assert!(!bucket.take(start));
    }

    #[test]
    fn strikes_are_counted_within_their_window() {
        let start = Instant::now();
        let mut strikes = Strikes::new(start);
        assert_eq!(strikes.add(start), 1);
        assert_eq!(strikes.add(start + Duration::from_secs(5)), 2);
        assert_eq!(strikes.add(start + STRIKE_WINDOW), 3);
        // past the window: forgiven
        let later = start + STRIKE_WINDOW + Duration::from_secs(1);
        assert_eq!(strikes.add(later), 1);
        assert_eq!(strikes.add(later), 2);
        // a clock that goes back never resets them
        assert_eq!(strikes.add(start), 3);
    }
}
