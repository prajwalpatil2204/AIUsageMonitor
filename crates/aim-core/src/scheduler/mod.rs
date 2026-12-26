//! Background monitoring scheduler.
//!
//! The scheduling *policy* lives here (pure, tested); the desktop layer owns
//! the actual timer thread so the UI thread is never blocked.
//!
//! Policy implemented here:
//! * configurable polling interval (clamped to sane bounds),
//! * single-flight collection — a run never overlaps the previous one, so
//!   there are never duplicate collectors,
//! * exponential backoff after repeated failures, capped, and reset on success,
//! * event-driven triggers (file watcher) are debounced so a burst of file
//!   writes causes one collection, not hundreds.

use crate::settings::{MAX_REFRESH_SECS, MIN_REFRESH_SECS};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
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

    /// Returns `true` when this caller acquired the right to run.
    pub fn try_acquire(&self) -> bool {
        self.running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn release(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleState {
    pub interval_secs: u64,
    pub consecutive_failures: u32,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<String>,
    pub last_duration_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Schedule {
    pub interval_secs: u64,
    pub consecutive_failures: u32,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_duration_ms: Option<i64>,
    pub max_backoff_secs: u64,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            interval_secs: crate::settings::DEFAULT_REFRESH_SECS,
            consecutive_failures: 0,
            last_run_at: None,
            last_duration_ms: None,
            max_backoff_secs: 30 * 60,
        }
    }
}

impl Schedule {
    pub fn new(interval_secs: u64) -> Self {
        Schedule { interval_secs: clamp_interval(interval_secs), ..Default::default() }
    }

    pub fn set_interval(&mut self, interval_secs: u64) {
        self.interval_secs = clamp_interval(interval_secs);
    }

    /// Records the outcome of a run and updates backoff state.
    pub fn record_run(&mut self, finished_at: DateTime<Utc>, duration_ms: i64, failures: u32) {
        self.last_run_at = Some(finished_at);
        self.last_duration_ms = Some(duration_ms);
        if failures == 0 {
            self.consecutive_failures = 0;
        } else {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1).min(10);
        }
    }

    /// Effective delay before the next run, including backoff after failures.
    pub fn effective_delay_secs(&self) -> u64 {
        let base = self.interval_secs;
        if self.consecutive_failures == 0 {
            return base;
        }
        let factor = 2u64.saturating_pow(self.consecutive_failures.min(6));
        base.saturating_mul(factor).min(self.max_backoff_secs).max(base)
    }

    pub fn next_run_at(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        let anchor = self.last_run_at.unwrap_or(now);
        let candidate = anchor + Duration::seconds(self.effective_delay_secs() as i64);
        if candidate < now { now } else { candidate }
    }

    pub fn state(&self, now: DateTime<Utc>) -> ScheduleState {
        ScheduleState {
            interval_secs: self.interval_secs,
            consecutive_failures: self.consecutive_failures,
            last_run_at: self.last_run_at.map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true)),
            next_run_at: Some(self.next_run_at(now).to_rfc3339_opts(SecondsFormat::Secs, true)),
            last_duration_ms: self.last_duration_ms,
        }
    }

    /// True when a scheduled run is due.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        match self.last_run_at {
            None => true,
            Some(_) => self.next_run_at(now) <= now,
        }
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

/// Which provider a changed path belongs to, used to trigger a targeted
/// collection instead of a full sweep.
pub fn provider_for_path(path: &str) -> Option<&'static str> {
    let lower = path.to_lowercase();
    if lower.contains(".claude") || lower.contains("\\claude") || lower.contains("/claude") {
        return Some(crate::types::ProviderId::CLAUDE);
    }
    if lower.contains(".codex") || lower.contains("/codex/") || lower.contains("\\codex\\") {
        return Some(crate::types::ProviderId::OPENAI_CODEX);
    }
    if lower.contains("opencode") {
        return Some(crate::types::ProviderId::OPENCODE);
    }
    None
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
        s.record_run(now(), 40, 0);
        assert!(!s.is_due(now() + Duration::seconds(60)));
        assert!(s.is_due(now() + Duration::seconds(121)));
    }

    #[test]
    fn failures_back_off_exponentially_and_success_resets() {
        let mut s = Schedule::new(60);
        s.record_run(now(), 10, 1);
        assert_eq!(s.effective_delay_secs(), 120);
        s.record_run(now(), 10, 1);
        assert_eq!(s.effective_delay_secs(), 240);
        s.record_run(now(), 10, 1);
        assert_eq!(s.effective_delay_secs(), 480);
        // backoff is capped
        for _ in 0..20 {
            s.record_run(now(), 10, 1);
        }
        assert!(s.effective_delay_secs() <= s.max_backoff_secs);
        // success resets
        s.record_run(now(), 10, 0);
        assert_eq!(s.consecutive_failures, 0);
        assert_eq!(s.effective_delay_secs(), 60);
    }

    #[test]
    fn single_flight_prevents_overlapping_runs() {
        let sf = SingleFlight::new();
        assert!(sf.try_acquire());
        assert!(!sf.try_acquire(), "a second collector cannot start while one runs");
        assert!(sf.is_running());
        sf.release();
        assert!(sf.try_acquire());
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

    #[test]
    fn path_mapping_targets_the_right_provider() {
        assert_eq!(provider_for_path("/home/dev/.claude/projects/x/y.jsonl"), Some("anthropic"));
        assert_eq!(provider_for_path("C:\\Users\\dev\\.codex\\sessions\\a.jsonl"), Some("openai-codex"));
        assert_eq!(provider_for_path("C:\\Users\\dev\\.local\\share\\opencode\\opencode.db-wal"), Some("opencode"));
        assert_eq!(provider_for_path("/tmp/unrelated.txt"), None);
    }

    #[test]
    fn state_serialises_for_the_ui() {
        let mut s = Schedule::new(300);
        s.record_run(now(), 25, 0);
        let state = s.state(now());
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains("\"intervalSecs\":300"));
        assert!(json.contains("nextRunAt"));
    }
}
