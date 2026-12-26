//! A count of recent calls per caller, kept in memory.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub struct RateLimiter<K> {
    limit: usize,
    window: Duration,
    recent: LazyLock<Mutex<HashMap<K, VecDeque<Instant>>>>,
}

impl<K: Hash + Eq> RateLimiter<K> {
    /// At most `limit` calls per caller in any `window`.
    pub const fn new(limit: usize, window: Duration) -> Self {
        Self { limit, window, recent: LazyLock::new(Default::default) }
    }

    /// Count a call by `caller`; false when it already made too many.
    pub fn allow(&self, caller: K) -> bool {
        self.allow_at(caller, Instant::now())
    }

    fn allow_at(&self, caller: K, now: Instant) -> bool {
        let old = |t: &Instant| now.duration_since(*t) >= self.window;
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        // Forgetting everybody's old calls is only worth it once there are many callers.
        if recent.len() > 1000 {
            recent.retain(|_, times| times.back().is_some_and(|t| !old(t)));
        }
        let times = recent.entry(caller).or_default();
        while times.front().is_some_and(old) {
            times.pop_front();
        }
        if times.len() >= self.limit {
            return false;
        }
        times.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_limited_per_caller_and_window() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        let t = Instant::now();
        assert!(limiter.allow_at("a", t) && limiter.allow_at("a", t));
        assert!(!limiter.allow_at("a", t + Duration::from_secs(59)));
        assert!(limiter.allow_at("b", t));
        assert!(limiter.allow_at("a", t + Duration::from_secs(60)));
    }
}
