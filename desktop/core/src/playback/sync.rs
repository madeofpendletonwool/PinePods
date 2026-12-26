//! When to tell the server about listening progress.
//!
//! Kept free of I/O and clocks so the policy can be tested directly: the controller
//! feeds it elapsed time and playback events, and it answers with what to send.

use std::time::Duration;

/// How often to save the position while playing. Web saves every 30 s; a desktop
/// client is more likely to be killed abruptly, so save twice as often.
pub const POSITION_INTERVAL: Duration = Duration::from_secs(15);

/// A position to report, with the time played since the last report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Save {
    /// Seconds into the episode.
    pub position: f64,
    /// Seconds of playback since the previous save (wall time, whatever the speed).
    pub listened: f64,
}

#[derive(Debug, Default)]
pub struct ProgressTracker {
    since_save: Duration,
    listened: Duration,
    /// Last position sent, so pausing right after a periodic save doesn't send it twice.
    last_saved: Option<f64>,
}

impl ProgressTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call regularly while audio is actually playing, with the wall time since the
    /// previous call.
    pub fn on_playing(&mut self, elapsed: Duration, position: Duration) -> Option<Save> {
        self.since_save += elapsed;
        self.listened += elapsed;
        if self.since_save >= POSITION_INTERVAL {
            return self.save(position);
        }
        None
    }

    /// Pause, seek, stop, switching episodes or quitting: save now rather than waiting
    /// for the next interval.
    pub fn on_checkpoint(&mut self, position: Duration) -> Option<Save> {
        self.save(position)
    }

    /// A new episode started. Unreported played time belongs to the old one and was
    /// saved with it at the checkpoint before the switch.
    pub fn reset_episode(&mut self) {
        self.since_save = Duration::ZERO;
        self.listened = Duration::ZERO;
        self.last_saved = None;
    }

    fn save(&mut self, position: Duration) -> Option<Save> {
        self.since_save = Duration::ZERO;
        let secs = position.as_secs_f64().floor();
        let listened = self.listened.as_secs_f64().floor();
        if self.last_saved == Some(secs) && listened < 1.0 {
            return None;
        }
        self.last_saved = Some(secs);
        // Whole seconds go; the fraction waits for the next save.
        self.listened -= Duration::from_secs_f64(listened);
        Some(Save {
            position: secs,
            listened,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn saves_position_every_interval_while_playing() {
        let mut t = ProgressTracker::new();
        let saved: Vec<f64> = (1..=40)
            .filter_map(|i| t.on_playing(secs(1), secs(100 + i)))
            .map(|s| s.position)
            .collect();
        assert_eq!(saved, vec![115.0, 130.0]);
    }

    #[test]
    fn each_save_carries_the_time_played_since_the_last() {
        let mut t = ProgressTracker::new();
        let listened: f64 = (0..150)
            .filter_map(|i| t.on_playing(secs(1), secs(i)))
            .map(|s| s.listened)
            .sum();
        assert_eq!(listened, 150.0);
        // Nothing played since the last save.
        assert_eq!(t.on_checkpoint(secs(149)), None);
    }

    #[test]
    fn fractions_of_a_second_carry_to_the_next_save() {
        let mut t = ProgressTracker::new();
        t.on_playing(Duration::from_millis(2_500), secs(2));
        assert_eq!(t.on_checkpoint(secs(2)).unwrap().listened, 2.0);
        t.on_playing(Duration::from_millis(600), secs(3));
        assert_eq!(t.on_checkpoint(secs(3)).unwrap().listened, 1.0);
    }

    #[test]
    fn checkpoint_saves_immediately_and_restarts_the_interval() {
        let mut t = ProgressTracker::new();
        t.on_playing(secs(10), secs(10));
        assert_eq!(
            t.on_checkpoint(secs(12)),
            Some(Save {
                position: 12.0,
                listened: 10.0
            })
        );
        // 10 more seconds is still inside the fresh interval.
        assert!(t.on_playing(secs(10), secs(22)).is_none());
    }

    #[test]
    fn checkpoint_skips_a_position_that_was_just_saved() {
        let mut t = ProgressTracker::new();
        t.on_playing(POSITION_INTERVAL, secs(300));
        assert_eq!(t.on_checkpoint(Duration::from_millis(300_400)), None);
        assert_eq!(t.on_checkpoint(secs(301)).map(|s| s.position), Some(301.0));
    }

    #[test]
    fn new_episode_saves_even_at_the_same_second() {
        let mut t = ProgressTracker::new();
        t.on_checkpoint(secs(0));
        t.reset_episode();
        assert_eq!(t.on_checkpoint(secs(0)).map(|s| s.position), Some(0.0));
    }
}
