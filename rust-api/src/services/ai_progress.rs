//! Live progress of one AI job: which stage it is in, how far along, and how long is left.
//! The job writes to an [`AiProgress`]; whoever started it reads [`AiProgress::snapshot`].

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Time a stage has to run before its speed says anything about the time left.
const MIN_SAMPLE: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct AiProgress(Arc<Mutex<State>>);

struct State {
    step: &'static str,
    stage: String,
    fraction: f64,
    /// When and at which fraction the current run of progress began.
    since: (Instant, f64),
    finish_at: Option<Instant>,
}

impl Default for AiProgress {
    fn default() -> Self {
        AiProgress(Arc::new(Mutex::new(State {
            step: "",
            stage: "Starting".to_string(),
            fraction: 0.0,
            since: (Instant::now(), 0.0),
            finish_at: None,
        })))
    }
}

impl AiProgress {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Prefix for every following stage, for jobs made of several ("Step 1 of 2: ").
    pub fn step(&self, step: &'static str) {
        self.state().step = step;
    }

    /// Enter a stage, starting again from 0%. Does nothing when already in it.
    pub fn stage(&self, stage: &str) {
        let mut s = self.state();
        if s.stage != stage {
            s.stage = stage.to_string();
            s.fraction = 0.0;
            s.since = (Instant::now(), 0.0);
            s.finish_at = None;
        }
    }

    /// Report how much of the current stage is done (0.0–1.0).
    pub fn fraction(&self, fraction: f64) {
        self.fraction_at(fraction, Instant::now());
    }

    fn fraction_at(&self, fraction: f64, now: Instant) {
        let mut s = self.state();
        if fraction < s.fraction {
            // A model download moved on to its next file.
            s.since = (now, fraction);
            s.finish_at = None;
        }
        s.fraction = fraction;
        let (start, from) = s.since;
        let elapsed = now.duration_since(start);
        if elapsed >= MIN_SAMPLE && fraction > from {
            s.finish_at = Some(now + elapsed.mul_f64((1.0 - fraction).max(0.0) / (fraction - from)));
        }
    }

    /// Percentage (0 when the stage has none) and text to show for the job right now.
    pub fn snapshot(&self) -> (f64, String) {
        self.snapshot_at(Instant::now())
    }

    fn snapshot_at(&self, now: Instant) -> (f64, String) {
        let s = self.state();
        let mut text = format!("{}{}…", s.step, s.stage);
        let left = s.finish_at.map(|end| end.saturating_duration_since(now)).unwrap_or_default();
        if !left.is_zero() {
            text = format!("{} {}", text, time_left(left));
        }
        ((s.fraction * 100.0).round(), text)
    }
}

fn time_left(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, 0 | 1) => "less than a minute left".to_string(),
        (0, m) => format!("about {} min left", m),
        (h, 0) => format!("about {} h left", h),
        (h, m) => format!("about {} h {} min left", h, m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn stages_start_without_a_percentage() {
        let p = AiProgress::default();
        assert_eq!(p.snapshot(), (0.0, "Starting…".to_string()));
        p.stage("Transcribing");
        p.fraction(0.5);
        p.stage("Transcribing");
        assert_eq!(p.snapshot(), (50.0, "Transcribing…".to_string()), "re-entering a stage keeps its progress");
        p.step("Step 2 of 2: ");
        p.stage("Detecting ads");
        assert_eq!(p.snapshot(), (0.0, "Step 2 of 2: Detecting ads…".to_string()));
    }

    #[test]
    fn time_left_follows_the_speed_so_far_and_counts_down() {
        let p = AiProgress::default();
        p.stage("Transcribing");
        let start = p.state().since.0;
        p.fraction_at(0.01, start + secs(5));
        assert_eq!(p.snapshot_at(start + secs(5)).1, "Transcribing…", "too early to tell");
        p.fraction_at(0.25, start + secs(120));
        assert_eq!(p.snapshot_at(start + secs(120)).1, "Transcribing… about 6 min left");
        assert_eq!(p.snapshot_at(start + secs(300)).1, "Transcribing… about 3 min left");
        assert_eq!(p.snapshot_at(start + secs(900)).1, "Transcribing…", "an estimate that ran out is dropped");
    }

    #[test]
    fn progress_that_starts_over_restarts_the_estimate() {
        let p = AiProgress::default();
        p.stage("Pulling model");
        let start = p.state().since.0;
        p.fraction_at(1.0, start + secs(20));
        p.fraction_at(0.0, start + secs(21));
        p.fraction_at(0.5, start + secs(141));
        assert_eq!(p.snapshot_at(start + secs(141)), (50.0, "Pulling model… about 2 min left".to_string()));
    }

    #[test]
    fn time_left_wording() {
        assert_eq!(time_left(secs(20)), "less than a minute left");
        assert_eq!(time_left(secs(61)), "about 2 min left");
        assert_eq!(time_left(secs(3600)), "about 1 h left");
        assert_eq!(time_left(secs(4800)), "about 1 h 20 min left");
    }
}
