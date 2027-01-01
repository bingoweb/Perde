//! Keeps the amount of data on the way small.
//!
//! Without a limit a large transfer fills every buffer between client and relay,
//! and each small request then waits seconds behind it. The receiver reports how
//! much has arrived; the sender keeps only as much on the way as the connection
//! needs to stay busy, judged by how long the reports take.

use crate::frame::{Frame, FrameKind};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const START_WINDOW: u64 = 512 * 1024;
const MIN_WINDOW: u64 = 128 * 1024;
const MAX_WINDOW: u64 = 16 * 1024 * 1024;
/// Growth per round trip once the limit of the connection has been found.
const STEP: u64 = 64 * 1024;
/// Waiting time a transfer may add to the round trip on a steady line.
const ALLOWED_DELAY: Duration = Duration::from_millis(40);
/// Upper bound of what an unsteady line may add to that.
const MAX_JITTER_ALLOWANCE: Duration = Duration::from_millis(400);
/// How long a measured round trip counts as the best one.
const EPOCH: Duration = Duration::from_secs(10);
/// Bytes after which the receiver reports.
const REPORT_EVERY: u64 = 32 * 1024;

/// Sender side. Until the first report arrives nothing is limited, because an
/// older peer never sends one.
#[derive(Debug)]
pub struct Sender {
    limited: bool,
    sent: u64,
    arrived: u64,
    window: u64,
    probing: bool,
    /// End of each frame on the way and when it was sent.
    marks: VecDeque<(u64, Instant)>,
    best: Duration,
    best_in_epoch: Duration,
    epoch: Option<Instant>,
    /// Average difference between neighbouring round trips. A queue changes them
    /// slowly, an unsteady line (Wi-Fi) from one to the next.
    jitter: Duration,
    last_trip: Option<Duration>,
    /// The shortest round trip since `round` decides about a reduction: one late
    /// report is no queue.
    round: Option<Instant>,
    best_in_round: Duration,
}

impl Default for Sender {
    fn default() -> Self {
        Self {
            limited: false,
            sent: 0,
            arrived: 0,
            window: START_WINDOW,
            probing: true,
            marks: VecDeque::new(),
            best: Duration::MAX,
            best_in_epoch: Duration::MAX,
            epoch: None,
            jitter: Duration::ZERO,
            last_trip: None,
            round: None,
            best_in_round: Duration::MAX,
        }
    }
}

impl Sender {
    #[must_use]
    pub fn may_send(&self) -> bool {
        !self.limited || self.sent - self.arrived < self.window
    }

    pub fn sent(&mut self, bytes: usize, now: Instant) {
        self.sent += bytes as u64;
        if self.limited && bytes > 0 {
            self.marks.push_back((self.sent, now));
        }
    }

    /// Take the receiver's report: all data bytes that have arrived so far.
    pub fn reported(&mut self, total: u64, now: Instant) {
        self.limited = true;
        if total <= self.arrived || total > self.sent {
            return;
        }
        let busy = self.sent - self.arrived >= self.window / 2;
        let bytes = total - self.arrived;
        self.arrived = total;
        let mut sent_at = None;
        while let Some((end, at)) = self.marks.front()
            && *end <= total
        {
            sent_at = Some(*at);
            self.marks.pop_front();
        }
        let Some(sent_at) = sent_at else {
            return;
        };
        let trip = now.saturating_duration_since(sent_at);
        let epoch = *self.epoch.get_or_insert(now);
        if now.saturating_duration_since(epoch) >= EPOCH {
            // The route may have changed. Empty the way once to measure it afresh.
            self.epoch = Some(now);
            self.best = self.best_in_epoch;
            self.best_in_epoch = Duration::MAX;
            if busy {
                self.window = (self.window / 2).max(MIN_WINDOW);
                self.probing = true;
                self.round = Some(now + trip);
                self.best_in_round = Duration::MAX;
            }
        }
        self.best = self.best.min(trip);
        self.best_in_epoch = self.best_in_epoch.min(trip);
        if let Some(last) = self.last_trip.replace(trip) {
            self.jitter = (self.jitter * 15 + trip.abs_diff(last)) / 16;
        }
        let allowed = self.best + ALLOWED_DELAY + (self.jitter * 4).min(MAX_JITTER_ALLOWANCE);
        self.best_in_round = self.best_in_round.min(trip);
        if now >= *self.round.get_or_insert(now + trip) {
            if self.best_in_round > allowed {
                self.window = (self.window / 5 * 4).max(MIN_WINDOW);
                self.probing = false;
            }
            // The effect of a change shows one round trip later.
            self.round = Some(now + trip);
            self.best_in_round = Duration::MAX;
        }
        if busy && trip <= allowed {
            let growth = if self.probing {
                bytes
            } else {
                STEP * bytes / self.window
            };
            self.window = (self.window + growth).min(MAX_WINDOW);
        }
    }
}

/// Receiver side.
#[derive(Debug, Default)]
pub struct Receiver {
    arrived: u64,
    reported: u64,
}

impl Receiver {
    /// Count arrived data; returns the total to report when a report is due.
    pub fn arrived(&mut self, bytes: usize) -> Option<u64> {
        self.arrived += bytes as u64;
        if self.arrived - self.reported < REPORT_EVERY {
            return None;
        }
        self.reported = self.arrived;
        Some(self.arrived)
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.arrived
    }
}

/// The frame that carries a report.
#[must_use]
pub fn report(total: u64) -> Frame {
    Frame::new(FrameKind::Report, 0, total.to_be_bytes().to_vec())
}

/// Read the payload of a report.
#[must_use]
pub fn parse_report(payload: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(payload.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 32 * 1024;

    /// A connection of `rate` bytes per second and round trip `trip` for `seconds`.
    /// Returns the delivered bytes per second and the longest wait after warming up.
    fn transfer(
        sender: &mut Sender,
        start: Instant,
        rate: f64,
        trip: u64,
        seconds: u64,
        jitter: u64,
    ) -> (f64, Duration) {
        let mut receiver = Receiver {
            arrived: sender.arrived,
            reported: sender.arrived,
        };
        let trip = Duration::from_millis(trip);
        let mut noise = 1u64;
        let mut delivered = start;
        let mut reports = VecDeque::<(Instant, u64)>::new();
        let (mut now, mut free) = (start, start);
        let (before, mut longest) = (sender.sent, Duration::ZERO);
        let end = start + Duration::from_secs(seconds);
        while now < end {
            while sender.may_send() {
                sender.sent(FRAME, now);
                let wait = free.saturating_duration_since(now);
                if now > start + Duration::from_secs(2) {
                    longest = longest.max(wait);
                }
                free = free.max(now) + Duration::from_secs_f64(FRAME as f64 / rate);
                if let Some(report) = receiver.arrived(FRAME) {
                    noise = noise
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let late = Duration::from_millis((noise >> 33) % (jitter + 1));
                    // Order is kept, so one late piece holds up those behind it.
                    delivered = delivered.max(free + trip + late);
                    reports.push_back((delivered, report));
                }
            }
            let (at, total) = reports.pop_front().expect("a report is on its way");
            now = at;
            sender.reported(total, now);
        }
        ((sender.sent - before) as f64 / seconds as f64, longest)
    }

    fn limited() -> Sender {
        let mut sender = Sender::default();
        sender.reported(0, Instant::now());
        sender
    }

    #[test]
    fn a_transfer_keeps_its_speed_without_a_long_queue() {
        for (rate, trip) in [(1.6e6, 70), (7e6, 70), (30e6, 70), (7e6, 20)] {
            let (speed, longest) = transfer(&mut limited(), Instant::now(), rate, trip, 40, 0);
            assert!(speed > rate * 0.85, "{rate} {trip}: {speed}");
            assert!(
                longest < Duration::from_millis(320),
                "{rate} {trip}: {longest:?}"
            );
        }
    }

    #[test]
    fn an_unsteady_line_keeps_its_speed() {
        for jitter in [20, 40, 80, 120] {
            let (speed, _) = transfer(&mut limited(), Instant::now(), 7e6, 70, 40, jitter);
            assert!(speed > 7e6 * 0.75, "{jitter}: {speed}");
        }
    }

    #[test]
    fn a_longer_route_does_not_slow_the_transfer_for_good() {
        let mut sender = limited();
        let start = Instant::now();
        transfer(&mut sender, start, 7e6, 40, 15, 0);
        let later = start + Duration::from_secs(60);
        sender.marks.clear();
        sender.arrived = sender.sent;
        transfer(&mut sender, later, 7e6, 180, 30, 0);
        let last = later + Duration::from_secs(60);
        sender.marks.clear();
        sender.arrived = sender.sent;
        let (speed, _) = transfer(&mut sender, last, 7e6, 180, 20, 0);
        assert!(speed > 7e6 * 0.8, "{speed}");
    }

    #[test]
    fn a_peer_that_never_reports_is_not_limited() {
        let mut sender = Sender::default();
        for _ in 0..10_000 {
            assert!(sender.may_send());
            sender.sent(FRAME, Instant::now());
        }
        assert!(sender.marks.is_empty());
    }

    #[test]
    fn impossible_reports_are_ignored() {
        let mut sender = limited();
        sender.sent(FRAME, Instant::now());
        sender.reported(u64::MAX, Instant::now());
        assert_eq!(sender.arrived, 0);
        assert_eq!(parse_report(b"short"), None);
    }
}
