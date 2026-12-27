//! Background monitoring scheduler.
//!
//! The scheduling *policy* lives here (pure, tested); the desktop layer owns
//! the actual timer thread so the UI thread is never blocked.
//!
//! Policy implemented here:
//! * configurable polling interval (clamped to sane bounds),
//! * single-flight collection — a run never overlaps the previous one, so
//!   there are never duplicate collectors,
//! * event-driven triggers (file watcher) are debounced so a burst of file
//!   writes causes one collection, not hundreds.

use crate::settings::{MAX_REFRESH_SECS, MIN_REFRESH_SECS};
use chrono::{DateTime, Duration, Utc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Guards against overlapping collection runs.
#[derive(Clone, Default)]
pub struct SingleFlight {
    running: Arc<AtomicBool>,
}

impl SingleFlight {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a run, or returns `None` while another one is busy. The run ends
    /// when the returned guard is dropped, even if the code in between crashes.
    pub fn try_start(&self) -> Option<Running> {
        self.running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            .then(|| Running(self.running.clone()))
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

/// A collection in progress; see [`SingleFlight::try_start`].
pub struct Running(Arc<AtomicBool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone)]
pub struct Schedule {
    interval_secs: u64,
    last_run_at: Option<DateTime<Utc>>,
}

impl Schedule {
    pub fn new(interval_secs: u64) -> Self {
        Schedule { interval_secs: clamp_interval(interval_secs), last_run_at: None }
    }

    pub fn set_interval(&mut self, interval_secs: u64) {
        self.interval_secs = clamp_interval(interval_secs);
    }

    pub fn record_run(&mut self, finished_at: DateTime<Utc>) {
        self.last_run_at = Some(finished_at);
    }

    pub fn next_run_at(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        self.last_run_at.map_or(now, |last| (last + Duration::seconds(self.interval_secs as i64)).max(now))
    }

    /// True when a scheduled run is due.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.next_run_at(now) <= now
    }
}

pub fn clamp_interval(secs: u64) -> u64 {
    secs.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS)
}

/// Debounce helper for file-system events.
#[derive(Debug)]
pub struct Debouncer {
    window_ms: i64,
    last_event_ms: i64,
    pending: bool,
}

impl Debouncer {
    pub fn new(window_ms: i64) -> Self {
        Debouncer { window_ms: window_ms.clamp(250, 60_000), last_event_ms: 0, pending: false }
    }

    /// Registers an event; returns true when the caller should schedule a run.
    pub fn notify_event(&mut self, now_ms: i64) -> bool {
        if !self.pending {
            self.pending = true;
            self.last_event_ms = now_ms;
            return true;
        }
        self.last_event_ms = now_ms;
        false
    }

    /// Returns true when a pending event has gone quiet long enough.
    pub fn should_flush(&mut self, now_ms: i64) -> bool {
        if self.pending && now_ms - self.last_event_ms >= self.window_ms {
            self.pending = false;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap()
    }

    #[test]
    fn interval_is_clamped() {
        let mut s = Schedule::new(1);
        assert_eq!(s.interval_secs, MIN_REFRESH_SECS);
        s.set_interval(999_999);
        assert_eq!(s.interval_secs, MAX_REFRESH_SECS);
    }

    #[test]
    fn first_run_is_immediately_due() {
        let s = Schedule::new(120);
        assert!(s.is_due(now()));
    }

    #[test]
    fn next_run_is_one_interval_after_last_run() {
        let mut s = Schedule::new(120);
        s.record_run(now());
        assert!(!s.is_due(now() + Duration::seconds(60)));
        assert!(s.is_due(now() + Duration::seconds(121)));
    }

    #[test]
    fn single_flight_prevents_overlapping_runs() {
        let sf = SingleFlight::new();
        let running = sf.try_start().unwrap();
        assert!(sf.try_start().is_none(), "a second collector cannot start while one runs");
        assert!(sf.is_running());
        drop(running);
        assert!(!sf.is_running());

        let shared = sf.clone();
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _running = shared.try_start().unwrap();
            panic!("test crash");
        }));
        assert!(crashed.is_err());
        assert!(sf.try_start().is_some(), "a crash does not block later runs");
    }

    #[test]
    fn debouncer_collapses_event_bursts() {
        let mut d = Debouncer::new(2000);
        assert!(d.notify_event(1000), "first event schedules a flush");
        for t in 1001..1200 {
            assert!(!d.notify_event(t), "further events inside the window are absorbed");
        }
        assert!(!d.should_flush(2000));
        assert!(d.should_flush(3201));
        assert!(!d.should_flush(9000), "nothing pending after a flush");
    }
}
