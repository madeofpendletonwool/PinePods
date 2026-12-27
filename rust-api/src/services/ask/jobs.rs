//! Things made from an episode's transcript once and then kept: which are being made, how far they
//! are, and why the last try failed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{lock, Failure, Stage};

/// How long a failure is reported before it can simply be asked for again.
const KEEP_FAILED: Duration = Duration::from_secs(600);

/// Episode, and the user it's private to.
pub type JobKey = (i32, Option<i32>);

struct Job {
    /// Of the transcript.
    version: String,
    progress: f64,
    stage: Stage,
    failed: Option<(Failure, Instant)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JobState {
    Running { progress: f64, stage: Stage },
    Failed(Failure),
}

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<JobKey, Job>>);

impl Jobs {
    pub fn running(&self) -> usize {
        lock(&self.0).values().filter(|j| j.failed.is_none()).count()
    }

    pub fn state(&self, key: JobKey, version: &str) -> Option<JobState> {
        let jobs = lock(&self.0);
        let job = jobs.get(&key).filter(|j| j.version == version)?;
        match job.failed {
            None => Some(JobState::Running { progress: job.progress, stage: job.stage }),
            Some((failure, at)) => (at.elapsed() < KEEP_FAILED).then_some(JobState::Failed(failure)),
        }
    }

    pub fn is_running(&self, key: JobKey, version: &str) -> bool {
        matches!(self.state(key, version), Some(JobState::Running { .. }))
    }

    /// Take a job on; false when it's already running.
    pub fn claim(&self, key: JobKey, version: &str) -> bool {
        let mut jobs = lock(&self.0);
        jobs.retain(|_, j| j.failed.is_none_or(|(_, at)| at.elapsed() < KEEP_FAILED));
        if jobs.get(&key).is_some_and(|j| j.failed.is_none() && j.version == version) {
            return false;
        }
        jobs.insert(key, Job { version: version.to_string(), progress: 0.0, stage: Stage::Waiting, failed: None });
        true
    }

    /// Whether the job is still about this transcript: a newer one's may have taken its place.
    pub fn wanted(&self, key: JobKey, version: &str) -> bool {
        lock(&self.0).get(&key).is_some_and(|j| j.version == version)
    }

    pub fn update(&self, key: JobKey, version: &str, progress: Option<f64>, stage: Stage) {
        if let Some(job) = lock(&self.0).get_mut(&key).filter(|j| j.version == version) {
            job.progress = progress.unwrap_or(job.progress);
            job.stage = stage;
        }
    }

    pub fn finish(&self, key: JobKey, version: &str, result: Result<(), Failure>) {
        let mut jobs = lock(&self.0);
        let Some(job) = jobs.get_mut(&key).filter(|j| j.version == version) else { return };
        match result {
            Ok(()) => {
                jobs.remove(&key);
            }
            Err(failure) => job.failed = Some((failure, Instant::now())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_transcript_takes_the_place_of_an_older_ones_job() {
        let jobs = Jobs::default();
        let key = (1, None);
        assert!(jobs.claim(key, "a"));
        assert!(!jobs.claim(key, "a"));
        assert!(jobs.claim(key, "b"));
        assert!(!jobs.wanted(key, "a"));
        jobs.finish(key, "a", Ok(()));
        assert!(jobs.is_running(key, "b"));
        jobs.finish(key, "b", Err(Failure::Timeout));
        assert_eq!(jobs.state(key, "b"), Some(JobState::Failed(Failure::Timeout)));
        assert_eq!(jobs.running(), 0);
        assert!(jobs.claim(key, "b"), "can be tried again");
    }
}
