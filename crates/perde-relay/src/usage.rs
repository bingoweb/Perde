//! What the machine has moved this month, for its monthly quota (docs/adr/0020). The
//! kernel counts every byte of the network card, in and out, whoever sent it; here only
//! the month is kept, so a restart or a reboot loses nothing worth mentioning.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PATH: &str = "/var/lib/perde/usage.json";
const LOOK_EVERY: Duration = Duration::from_secs(20);

/// As it is kept in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// "2027-01", in UTC.
    month: String,
    bytes: u64,
    /// The counter of the card when it was last read, and the boot it belongs to.
    counter: u64,
    boot: String,
}

impl Kept {
    fn add(&mut self, month: &str, boot: &str, counter: u64) {
        let grown = if self.boot == boot && counter >= self.counter {
            counter - self.counter
        } else if self.boot.is_empty() {
            // The very first look: what came before belongs to nobody knows which month.
            0
        } else {
            // The card counts from zero again after a boot.
            counter
        };
        if self.month != month {
            month.clone_into(&mut self.month);
            self.bytes = 0;
        }
        self.bytes += grown;
        self.counter = counter;
        boot.clone_into(&mut self.boot);
    }
}

#[derive(Debug)]
pub struct Usage {
    path: PathBuf,
    /// Bytes a month; None where nobody has said it.
    quota: Option<u64>,
    kept: Mutex<Option<Kept>>,
}

impl Usage {
    /// `quota_gb` in the units of the contract: a gigabyte has 10^9 bytes.
    #[must_use]
    pub fn new(path: PathBuf, quota_gb: Option<u64>) -> Self {
        Self {
            path,
            quota: quota_gb.and_then(|gb| gb.checked_mul(1_000_000_000)),
            kept: Mutex::default(),
        }
    }

    fn look(&self) {
        let read = |path: &str| std::fs::read_to_string(path).ok();
        let Some(counter) = read("/proc/net/route")
            .and_then(|table| default_card(&table))
            .and_then(|card| {
                let count = |way: &str| -> Option<u64> {
                    read(&format!("/sys/class/net/{card}/statistics/{way}_bytes"))?
                        .trim()
                        .parse()
                        .ok()
                };
                Some(count("rx")? + count("tx")?)
            })
        else {
            return;
        };
        let boot = read("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        self.count(&month(SystemTime::now()), boot.trim(), counter);
    }

    fn count(&self, month: &str, boot: &str, counter: u64) {
        let mut kept = self.kept.lock().expect("usage");
        let now = kept.get_or_insert_with(|| {
            std::fs::read_to_string(&self.path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        });
        let before = now.clone();
        now.add(month, boot, counter);
        if *now == before {
            return;
        }
        // Renamed into place: a crash leaves the old file, not half of a new one.
        let part = self.path.with_extension("part");
        let saved = serde_json::to_string(now)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&part, text))
            .and_then(|()| std::fs::rename(&part, &self.path));
        drop(kept);
        if let Err(err) = saved {
            eprintln!("perde-relay: the usage cannot be kept: {err}");
        }
    }

    /// Count for as long as the relay runs.
    pub async fn keep(self: Arc<Self>) {
        loop {
            let usage = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || usage.look()).await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }

    /// For the client; None before the first look.
    #[must_use]
    pub fn answer(&self) -> Option<Vec<u8>> {
        let kept = self.kept.lock().expect("usage");
        let kept = kept.as_ref()?;
        let answer = serde_json::json!({
            "month": kept.month,
            "used": kept.bytes,
            "quota": self.quota,
        });
        Some(answer.to_string().into_bytes())
    }
}

/// The card that leads to the internet: the one of the route to everywhere.
fn default_card(table: &str) -> Option<String> {
    table.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let card = fields.next()?;
        (fields.next()? == "00000000").then(|| card.to_owned())
    })
}

/// Year and month of a moment in UTC (the civil calendar counted from 1 March).
fn month(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let from_march = (5 * day + 2) / 153;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = year + era * 400 + u64::from(month <= 2);
    format!("{year}-{month:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_are_those_of_the_calendar() {
        for (seconds, expected) in [
            (0, "1970-01"),
            (951_782_399, "2000-02"),
            (951_868_800, "2000-03"),
            (1_798_761_599, "2026-12"),
            (1_798_761_600, "2027-01"),
            (1_835_395_200, "2028-02"),
            (1_835_481_600, "2028-03"),
        ] {
            let now = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(month(now), expected, "{seconds}");
        }
    }

    #[test]
    fn the_card_of_the_default_route_is_found() {
        let table = "Iface\tDestination\tGateway\n\
                     docker0\t000011AC\t00000000\n\
                     eth0\t00000000\t01DDC6B3\n";
        assert_eq!(default_card(table).as_deref(), Some("eth0"));
        assert_eq!(default_card("Iface\tDestination\n"), None);
    }

    #[test]
    fn a_month_is_added_up_over_restarts_and_boots() {
        let dir = std::env::temp_dir().join(format!("perde-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.json");
        let used = |usage: &Usage| {
            let answer: serde_json::Value =
                serde_json::from_slice(&usage.answer().unwrap()).unwrap();
            assert_eq!(answer["quota"], 16_000_000_000_000u64);
            answer["used"].as_u64().unwrap()
        };
        let start = || Usage::new(path.clone(), Some(16_000));

        let usage = start();
        assert_eq!(usage.answer(), None);
        usage.count("2027-01", "a", 5_000);
        assert_eq!(used(&usage), 0, "nobody knows when that was");
        usage.count("2027-01", "a", 5_700);
        assert_eq!(used(&usage), 700);

        // The relay was away for a moment; the card went on counting.
        let usage = start();
        usage.count("2027-01", "a", 6_000);
        assert_eq!(used(&usage), 1_000);

        let usage = start();
        usage.count("2027-01", "b", 40);
        assert_eq!(used(&usage), 1_040, "after a boot");

        usage.count("2027-02", "b", 100);
        assert_eq!(used(&usage), 60, "a new month");

        std::fs::write(&path, "{broken").unwrap();
        let usage = start();
        usage.count("2027-02", "b", 200);
        assert_eq!(used(&usage), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
