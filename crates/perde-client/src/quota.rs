//! How much of its monthly quota the server has used (docs/adr/0020). The server counts;
//! nothing is estimated here.

use crate::tunnel::Tunnel;
use perde_core::USAGE_HOST;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often it is asked, in seconds.
const ASK_EVERY: u64 = 60;
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
const LONGEST_ANSWER: usize = 1_024;
/// Shares of the quota, in percent, at which the user is told.
const LIMITS: [u64; 3] = [80, 95, 100];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// "2027-01".
    pub month: String,
    pub used: u64,
    /// None when the server does not know its contract.
    pub quota: Option<u64>,
}

impl Usage {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        let month = value["month"].as_str()?;
        let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
        let (year, number) = month.split_once('-')?;
        (year.len() == 4 && number.len() == 2 && digits(year) && digits(number)).then_some(())?;
        Some(Self {
            month: month.to_owned(),
            used: value["used"].as_u64()?,
            quota: value["quota"].as_u64().filter(|quota| *quota > 0),
        })
    }

    /// Whole percent that are really reached; None without a quota.
    fn percent(&self) -> Option<u64> {
        let share = u128::from(self.used) * 100 / u128::from(self.quota?);
        Some(u64::try_from(share).unwrap_or(u64::MAX))
    }

    /// The highest limit that is reached.
    fn limit(&self) -> Option<u64> {
        let percent = self.percent()?;
        LIMITS.into_iter().rev().find(|limit| percent >= *limit)
    }
}

/// The last answer, and what the user has been told.
#[derive(Debug, Default)]
pub struct Quota {
    latest: Arc<Mutex<Option<Usage>>>,
    asked: Option<u64>,
    told: Option<(String, u64)>,
}

impl Quota {
    /// Ask again when it is time; the answer comes later. An older server does not know
    /// the question, and then nothing is shown.
    pub fn ask(&mut self, now: u64, tunnel: &Arc<Tunnel>, runtime: &tokio::runtime::Handle) {
        if self
            .asked
            .is_some_and(|at| now.saturating_sub(at) < ASK_EVERY && now >= at)
        {
            return;
        }
        self.asked = Some(now);
        let (tunnel, latest) = (Arc::clone(tunnel), Arc::clone(&self.latest));
        runtime.spawn(async move {
            if let Ok(Some(usage)) = tokio::time::timeout(ANSWER_WITHIN, fetch(&tunnel)).await {
                *latest.lock().expect("usage") = Some(usage);
            }
        });
    }

    /// A new connection may lead to another server.
    pub fn forget(&mut self) {
        self.asked = None;
        self.latest = Arc::default();
    }

    /// For the screen: month, used bytes, bytes of the quota.
    #[must_use]
    pub fn message(&self) -> Value {
        match &*self.latest.lock().expect("usage") {
            Some(usage) => json!([usage.month, usage.used, usage.quota]),
            None => Value::Null,
        }
    }

    /// The percentage to tell the user now: once for each limit and month.
    pub fn warning(&mut self) -> Option<u64> {
        let usage = self.latest.lock().expect("usage").clone()?;
        let limit = usage.limit()?;
        let told = self
            .told
            .as_ref()
            .is_some_and(|(month, told)| *month == usage.month && *told >= limit);
        if told {
            return None;
        }
        self.told = Some((usage.month.clone(), limit));
        usage.percent()
    }
}

async fn fetch(tunnel: &Tunnel) -> Option<Usage> {
    let mut stream = tunnel.open_early(USAGE_HOST, 1).await.ok()?;
    let mut answer = Vec::new();
    while let Some(part) = stream.recv().await {
        answer.extend(part);
        if answer.len() > LONGEST_ANSWER {
            break;
        }
    }
    stream.close().await;
    Usage::parse(&answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(month: &str, used: u64) -> Usage {
        Usage {
            month: month.to_owned(),
            used,
            quota: Some(1_000),
        }
    }

    #[test]
    fn answers_are_read_and_odd_ones_dropped() {
        let read = |text: &str| Usage::parse(text.as_bytes());
        let good = read(r#"{"month":"2027-01","used":40,"quota":1000}"#);
        assert_eq!(good, Some(usage("2027-01", 40)));
        let open = read(r#"{"month":"2027-01","used":40,"quota":null}"#).unwrap();
        assert_eq!(
            (open.quota, open.percent(), open.limit()),
            (None, None, None)
        );
        for odd in [
            "",
            "{}",
            r#"{"month":"<b>-01","used":4,"quota":1}"#,
            r#"{"month":"2027-1","used":4,"quota":1}"#,
            r#"{"month":"2027-01","used":-4,"quota":1}"#,
        ] {
            assert_eq!(read(odd), None, "{odd}");
        }
        let none = read(r#"{"month":"2027-01","used":4,"quota":0}"#).unwrap();
        assert_eq!(none.percent(), None);
    }

    #[test]
    fn each_limit_is_told_once_a_month() {
        let mut quota = Quota::default();
        let mut see = |month: &str, used: u64| {
            *quota.latest.lock().unwrap() = Some(usage(month, used));
            quota.warning()
        };
        assert_eq!(see("2027-01", 799), None);
        assert_eq!(see("2027-01", 804), Some(80));
        assert_eq!(see("2027-01", 900), None);
        assert_eq!(see("2027-01", 971), Some(97));
        assert_eq!(see("2027-01", 1_200), Some(120));
        assert_eq!(see("2027-01", 1_300), None);
        assert_eq!(see("2027-02", 10), None);
        assert_eq!(see("2027-02", 800), Some(80));
    }
}
