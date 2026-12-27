//! Which new episodes of a podcast auto-queue leaves out of the queue.

use crate::error::AppError;
use serde::{Deserialize, Serialize};

pub const MAX_PHRASES: usize = 50;
pub const MAX_PHRASE_CHARS: usize = 100;

/// Per-podcast limits on what auto-queue adds. An empty filter lets every episode through.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, utoipa::ToSchema)]
pub struct AutoQueueFilter {
    /// Leave out episodes whose title contains any of these (any case).
    #[serde(default)]
    pub skip_phrases: Vec<String>,
    /// Shortest episode, in minutes.
    pub min_minutes: Option<i32>,
    /// Longest episode, in minutes.
    pub max_minutes: Option<i32>,
}

impl AutoQueueFilter {
    /// Zeros and blank phrases mean no limit; Err for values that can't be right.
    pub fn normalized(self) -> Result<Self, AppError> {
        let minutes = |m: Option<i32>| match m {
            Some(m) if m < 0 => Err(AppError::bad_request("Episode lengths can't be negative")),
            Some(0) | None => Ok(None),
            Some(m) => Ok(Some(m)),
        };
        let (min_minutes, max_minutes) = (minutes(self.min_minutes)?, minutes(self.max_minutes)?);
        if min_minutes.zip(max_minutes).is_some_and(|(min, max)| min > max) {
            return Err(AppError::bad_request("The shortest length is longer than the longest"));
        }

        let mut skip_phrases: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // The apps edit phrases one per line.
        for phrase in self.skip_phrases.iter().flat_map(|p| p.lines()).map(str::trim).filter(|p| !p.is_empty()) {
            if phrase.chars().count() > MAX_PHRASE_CHARS {
                return Err(AppError::bad_request(format!("A phrase can have {MAX_PHRASE_CHARS} characters at most")));
            }
            if seen.insert(phrase.to_lowercase()) {
                skip_phrases.push(phrase.to_string());
            }
            if skip_phrases.len() > MAX_PHRASES {
                return Err(AppError::bad_request(format!("A podcast can have {MAX_PHRASES} phrases at most")));
            }
        }
        Ok(Self { skip_phrases, min_minutes, max_minutes })
    }

    /// Whether auto-queue may add an episode. One of unknown length (0) passes the length limits.
    pub fn allows(&self, title: &str, seconds: i32) -> bool {
        let title = title.to_lowercase();
        if self.skip_phrases.iter().any(|p| title.contains(&p.to_lowercase())) {
            return false;
        }
        let seconds = i64::from(seconds);
        seconds <= 0
            || (self.min_minutes.is_none_or(|m| seconds >= i64::from(m) * 60)
                && self.max_minutes.is_none_or(|m| seconds <= i64::from(m) * 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(phrases: &[&str], min: Option<i32>, max: Option<i32>) -> AutoQueueFilter {
        AutoQueueFilter {
            skip_phrases: phrases.iter().map(|p| p.to_string()).collect(),
            min_minutes: min,
            max_minutes: max,
        }
    }

    #[test]
    fn an_empty_filter_allows_everything() {
        let none = AutoQueueFilter::default();
        assert!(none.allows("Best of 2026", 5) && none.allows("", 0));
    }

    #[test]
    fn any_phrase_in_the_title_is_enough() {
        let f = filter(&["best of", "Rediffusion", "ÉTÉ"], None, None);
        assert!(!f.allows("The BEST OF December", 600));
        assert!(!f.allows("[REDIFFUSION] Le journal", 600));
        assert!(!f.allows("Un été à Paris", 600));
        assert!(!f.allows("The best offer", 600), "phrases match inside words too");
        assert!(f.allows("Le journal", 600));
    }

    #[test]
    fn lengths_are_inclusive_and_unknown_ones_pass() {
        let f = filter(&[], Some(10), Some(60));
        assert!(!f.allows("a", 599) && f.allows("a", 600) && f.allows("a", 3600) && !f.allows("a", 3601));
        assert!(f.allows("a", 0));
        assert!(!filter(&["a"], Some(10), None).allows("a", 0), "phrases still apply");
        assert!(!filter(&[], Some(i32::MAX), None).allows("a", i32::MAX));
    }

    #[test]
    fn values_are_cleaned_up_and_checked() {
        let f = filter(&["  best of ", "", "BEST OF", "rerun\nreplay"], Some(0), None).normalized().unwrap();
        assert_eq!(f, filter(&["best of", "rerun", "replay"], None, None));
        assert!(filter(&[], Some(-1), None).normalized().is_err());
        assert!(filter(&[], Some(20), Some(10)).normalized().is_err());
        assert!(filter(&["é".repeat(100).as_str()], None, None).normalized().is_ok());
        assert!(filter(&["é".repeat(101).as_str()], None, None).normalized().is_err());
        let many: Vec<String> = (0..=MAX_PHRASES).map(|i| format!("p{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(filter(&refs, None, None).normalized().is_err());
        assert!(filter(&refs[1..], None, None).normalized().is_ok());
    }
}
