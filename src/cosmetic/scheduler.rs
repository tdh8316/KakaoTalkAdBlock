//! Timing for one worker. The bounded channel holds events during each scan.

use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(20);
const MIN_INTERVAL: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_secs(1);

pub(crate) struct Scheduler {
    earliest: Instant,
    due: Instant,
}

impl Scheduler {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            earliest: now,
            due: now,
        }
    }

    pub(crate) fn notify(&mut self, now: Instant) {
        // An event can bring a poll forward, but never postpone a pending scan.
        self.due = self.due.min((now + SETTLE).max(self.earliest));
    }

    pub(crate) fn remaining(&self, now: Instant) -> Duration {
        self.due.saturating_duration_since(now)
    }

    /// Pass the scan's start time, before draining events queued during the scan.
    pub(crate) fn scanned(&mut self, now: Instant) {
        self.earliest = now + MIN_INTERVAL;
        self.due = now + POLL;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_is_immediate_and_missing_events_recover_on_the_poll() {
        let start = Instant::now();
        let mut schedule = Scheduler::new(start);
        schedule.notify(start);
        assert_eq!(schedule.remaining(start), Duration::ZERO);
        schedule.scanned(start);
        assert_eq!(schedule.remaining(start), Duration::from_secs(1));
        assert_eq!(
            schedule.remaining(start + Duration::from_secs(1)),
            Duration::ZERO
        );
        assert_eq!(
            schedule.remaining(start + Duration::from_secs(2)),
            Duration::ZERO
        );
    }

    #[test]
    fn sustained_events_cannot_delay_the_first_deadline() {
        let start = Instant::now();
        let mut schedule = Scheduler::new(start);
        schedule.scanned(start);
        for ms in 300..=325 {
            let now = start + Duration::from_millis(ms);
            schedule.notify(now);
            assert_eq!(
                schedule.remaining(now),
                Duration::from_millis(320_u64.saturating_sub(ms))
            );
        }
    }

    #[test]
    fn late_event_does_not_displace_the_periodic_scan() {
        let start = Instant::now();
        let mut schedule = Scheduler::new(start);
        schedule.scanned(start);
        let now = start + Duration::from_millis(995);
        schedule.notify(now);
        assert_eq!(schedule.remaining(now), Duration::from_millis(5));
    }

    #[test]
    fn events_drained_after_a_scan_trigger_another_scan_at_the_rate_limit() {
        let start = Instant::now();
        let mut schedule = Scheduler::new(start);
        schedule.scanned(start);
        let completed = start + Duration::from_millis(35);
        schedule.notify(completed);
        assert_eq!(schedule.remaining(completed), Duration::from_millis(65));
        let next = start + Duration::from_millis(100);
        assert_eq!(schedule.remaining(next), Duration::ZERO);
        schedule.scanned(next);
        assert_eq!(schedule.remaining(next), Duration::from_secs(1));
    }
}
