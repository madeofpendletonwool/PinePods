//! Turns looks at a device into listening progress, the way the apps' own players report it:
//! every half minute, and whenever the position stops following the clock.

const REPORT_EVERY: f64 = 30.0;
/// The position moving this far from where the clock puts it is a seek.
const SEEK: f64 = 3.0;
/// After a gap this long the position tells how much was played, not the clock.
const GAP: f64 = 10.0;

/// Something to record.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Report {
    pub position: f64,
    /// Seconds played since the last report.
    pub listened: f64,
    pub speed_saved: f64,
    pub silence_skipped: f64,
    pub ads_skipped: f64,
}

#[derive(Debug, Clone)]
pub struct Tracker {
    position: f64,
    playing: bool,
    at: f64,
    reported_at: f64,
    since: Report,
}

impl Tracker {
    /// `at` is in unix seconds, like every time here.
    pub fn new(position: f64, playing: bool, at: f64) -> Self {
        Self { position, playing, at, reported_at: at, since: Report::default() }
    }

    /// The device is at `position`. Returns what to record, if it's time to.
    pub fn observe(&mut self, now: f64, position: f64, playing: bool, speed: f64) -> Option<Report> {
        let elapsed = (now - self.at).max(0.0);
        let mut expected = self.position;
        if self.playing {
            let played = if elapsed > GAP { elapsed.min((position - self.position).max(0.0) / speed) } else { elapsed };
            self.since.listened += played;
            self.since.speed_saved += played * (speed - 1.0);
            expected += elapsed * speed;
        }
        let moved = (position - expected).abs() > SEEK;
        let paused = self.playing && !playing;
        (self.position, self.playing, self.at) = (position, playing, now);
        (moved || paused || (playing && now - self.reported_at >= REPORT_EVERY)).then(|| self.report())
    }

    /// The device waits for data: that time isn't listening.
    pub fn waited(&mut self, now: f64) {
        self.at = now;
    }

    /// A part was jumped over.
    pub fn skipped(&mut self, to: f64, ad: bool) {
        let seconds = (to - self.position).max(0.0);
        if ad {
            self.since.ads_skipped += seconds;
        } else {
            self.since.silence_skipped += seconds;
        }
        self.position = to;
    }

    /// Everything not reported yet.
    pub fn report(&mut self) -> Report {
        self.reported_at = self.at;
        Report { position: self.position, ..std::mem::take(&mut self.since) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_is_reported_every_half_minute() {
        let mut t = Tracker::new(100.0, true, 0.0);
        let reports: Vec<Report> = (1..=60).filter_map(|s| t.observe(s as f64, 100.0 + s as f64 * 1.5, true, 1.5)).collect();
        assert_eq!(reports.len(), 2);
        assert_eq!((reports[0].position, reports[0].listened, reports[0].speed_saved), (145.0, 30.0, 15.0));
        assert_eq!(reports[1].listened, 30.0);
    }

    #[test]
    fn waiting_for_data_is_not_listening() {
        let mut t = Tracker::new(100.0, true, 0.0);
        assert_eq!(t.observe(5.0, 105.0, true, 1.0), None);
        (6..=13).for_each(|s| t.waited(f64::from(s)));
        assert_eq!(t.observe(14.0, 106.0, true, 1.0), None, "not a seek either");
        assert_eq!(t.report().listened, 6.0);
    }

    #[test]
    fn pauses_and_seeks_are_reported_at_once_and_pauses_add_nothing() {
        let mut t = Tracker::new(0.0, true, 0.0);
        assert_eq!(t.observe(1.0, 1.0, true, 1.0), None);
        assert_eq!(t.observe(2.0, 2.0, false, 1.0).unwrap().listened, 2.0);
        assert_eq!(t.observe(60.0, 2.0, false, 1.0), None);
        assert_eq!(t.observe(61.0, 500.0, false, 1.0).unwrap(), Report { position: 500.0, ..Default::default() });
    }

    #[test]
    fn skipped_parts_are_saved_time_not_listening() {
        let mut t = Tracker::new(10.0, true, 0.0);
        t.observe(1.0, 11.0, true, 1.0);
        t.skipped(71.0, true);
        assert_eq!(t.observe(2.0, 72.0, true, 1.0), None, "not a seek by the user");
        let r = t.report();
        assert_eq!((r.listened, r.ads_skipped, r.position), (2.0, 60.0, 72.0));
    }

    #[test]
    fn a_gap_counts_what_was_played_not_what_went_by() {
        // The server was away for five minutes, the device stopped after one.
        let mut t = Tracker::new(100.0, true, 0.0);
        assert_eq!(t.observe(300.0, 160.0, false, 1.0).unwrap().listened, 60.0);
    }
}
