//! Live traffic health counters for the capture + bridge pipeline.
//!
//! The window shows "Connected" only when data is really moving: a capture
//! worker that dies, or a persistent send/injection failure, marks the pipeline
//! failed and the app turns that into an error state with the kill switch.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Consecutive forwarding errors that mark the pipeline as failed.
pub const MAX_CONSECUTIVE_ERRORS: u64 = 16;
/// Dropped DNS packets (full queue) that mark the pipeline as failed.
pub const MAX_DROPPED_DNS: u64 = 500;

/// Shared counters written by capture and bridge threads.
#[derive(Debug, Default)]
pub struct TrafficHealth {
    tcp_ok: AtomicU64,
    tcp_errors: AtomicU64,
    dns_ok: AtomicU64,
    dns_errors: AtomicU64,
    dropped_dns: AtomicU64,
    blocked: AtomicU64,
    consecutive_errors: AtomicU64,
    last_ok_unix_ms: AtomicU64,
    failed: AtomicBool,
    reason: Mutex<Option<String>>,
}

/// Read-only view for the UI and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthSnapshot {
    pub tcp_ok: u64,
    pub tcp_errors: u64,
    pub dns_ok: u64,
    pub dns_errors: u64,
    pub dropped_dns: u64,
    pub last_ok_unix_ms: u64,
    pub failure_reason: Option<String>,
}

impl TrafficHealth {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn now_unix_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64)
    }

    fn mark_ok(&self) {
        self.consecutive_errors.store(0, Ordering::Relaxed);
        self.last_ok_unix_ms
            .store(Self::now_unix_ms(), Ordering::Relaxed);
    }

    fn mark_error(&self) {
        let count = self.consecutive_errors.fetch_add(1, Ordering::Relaxed) + 1;
        if count >= MAX_CONSECUTIVE_ERRORS {
            self.fail("traffic forwarding keeps failing");
        }
    }

    /// One forwarded/injected packet or bridged TCP chunk succeeded.
    pub fn record_tcp_ok(&self) {
        self.tcp_ok.fetch_add(1, Ordering::Relaxed);
        self.mark_ok();
    }

    /// A packet send, injection or tunnel open failed.
    pub fn record_tcp_error(&self) {
        self.tcp_errors.fetch_add(1, Ordering::Relaxed);
        self.mark_error();
    }

    /// One DNS query was answered.
    pub fn record_dns_ok(&self) {
        self.dns_ok.fetch_add(1, Ordering::Relaxed);
        self.mark_ok();
    }

    /// The relay refused the name of a known tracker.
    pub fn record_blocked(&self) {
        self.blocked.fetch_add(1, Ordering::Relaxed);
    }

    #[must_use]
    pub fn blocked(&self) -> u64 {
        self.blocked.load(Ordering::Relaxed)
    }

    /// One DNS query failed upstream.
    pub fn record_dns_error(&self) {
        self.dns_errors.fetch_add(1, Ordering::Relaxed);
        self.mark_error();
    }

    /// A DNS packet could not be queued or delivered.
    pub fn record_dropped_dns(&self) {
        let dropped = self.dropped_dns.fetch_add(1, Ordering::Relaxed) + 1;
        if dropped >= MAX_DROPPED_DNS {
            self.fail("DNS queue keeps overflowing");
        }
    }

    /// A capture worker stopped or a permanent error happened.
    pub fn fail(&self, reason: &str) {
        if !self.failed.swap(true, Ordering::Relaxed)
            && let Ok(mut slot) = self.reason.lock()
            && slot.is_none()
        {
            *slot = Some(reason.to_owned());
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> HealthSnapshot {
        HealthSnapshot {
            tcp_ok: self.tcp_ok.load(Ordering::Relaxed),
            tcp_errors: self.tcp_errors.load(Ordering::Relaxed),
            dns_ok: self.dns_ok.load(Ordering::Relaxed),
            dns_errors: self.dns_errors.load(Ordering::Relaxed),
            dropped_dns: self.dropped_dns.load(Ordering::Relaxed),
            last_ok_unix_ms: self.last_ok_unix_ms.load(Ordering::Relaxed),
            failure_reason: self.reason.lock().ok().and_then(|slot| slot.clone()),
        }
    }

    #[must_use]
    pub fn is_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_and_last_activity_are_recorded() {
        let health = TrafficHealth::new();
        health.record_tcp_ok();
        health.record_tcp_ok();
        health.record_dns_ok();
        let snap = health.snapshot();
        assert_eq!(snap.tcp_ok, 2);
        assert_eq!(snap.dns_ok, 1);
        assert!(snap.last_ok_unix_ms > 0);
        assert_eq!(snap.failure_reason, None);
        assert!(!health.is_failed());
    }

    #[test]
    fn consecutive_errors_mark_the_pipeline_failed_until_a_success() {
        let health = TrafficHealth::new();
        for _ in 0..MAX_CONSECUTIVE_ERRORS - 1 {
            health.record_tcp_error();
        }
        assert!(!health.is_failed());
        health.record_tcp_ok();
        health.record_tcp_error();
        assert!(!health.is_failed());
        for _ in 0..MAX_CONSECUTIVE_ERRORS - 1 {
            health.record_tcp_error();
        }
        assert!(health.is_failed());
        assert!(health.snapshot().failure_reason.is_some());
        assert_eq!(health.snapshot().tcp_errors, 2 * MAX_CONSECUTIVE_ERRORS - 1);
    }

    #[test]
    fn dropped_dns_marks_the_pipeline_failed() {
        let health = TrafficHealth::new();
        for _ in 0..MAX_DROPPED_DNS - 1 {
            health.record_dropped_dns();
        }
        assert!(!health.is_failed());
        health.record_dropped_dns();
        assert!(health.is_failed());
    }

    #[test]
    fn first_failure_reason_is_kept() {
        let health = TrafficHealth::new();
        health.fail("capture worker stopped");
        health.fail("later error");
        assert_eq!(
            health.snapshot().failure_reason.as_deref(),
            Some("capture worker stopped")
        );
    }
}
