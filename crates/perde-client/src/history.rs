//! What the screen shows besides the state: speed, totals, blocked trackers and when
//! Perde protected. Only counts and times are kept, never a name or an address.

use crate::model::ConnectionState;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Length of one slot in seconds.
pub const SLOT: u64 = 1800;
/// Slots kept: the last eight days, so that seven whole days can be shown.
const SLOTS: usize = 8 * 48;
/// Speeds kept: one a second, one more than the screen shows so that it can glide.
const SAMPLES: usize = 62;
const EVENTS: usize = 40;
/// A longer pause between two ticks means that the computer slept.
const PAUSE: u64 = 5;

/// Half an hour of Perde's life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slot {
    /// Start, in slots since 1970.
    pub at: u64,
    pub down: u64,
    pub up: u64,
    pub blocked: u64,
    /// Seconds protected, seconds the user had it switched off.
    pub on: u64,
    pub off: u64,
    /// Lost connections.
    pub lost: u64,
}

/// Something worth a line in the list of events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    On,
    Off,
    Lost,
    Back,
    Updated,
}

impl Kind {
    const ALL: [(Self, &'static str); 5] = [
        (Self::On, "on"),
        (Self::Off, "off"),
        (Self::Lost, "lost"),
        (Self::Back, "back"),
        (Self::Updated, "updated"),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("", |(_, name)| name)
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find_map(|(kind, text)| (*text == name).then_some(*kind))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Seconds since 1970.
    pub at: u64,
    pub kind: Kind,
    /// Seconds without a connection for `Back`, empty otherwise; the version for `Updated`.
    pub note: String,
}

/// Running totals of the present connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub down: u64,
    pub up: u64,
    pub blocked: u64,
}

#[derive(Debug, Default)]
pub struct History {
    slots: VecDeque<Slot>,
    events: VecDeque<Event>,
    samples: VecDeque<(u64, u64)>,
    version: String,
    /// Bytes not yet part of a speed.
    pending: (u64, u64),
    /// Totals at the last tick, and which connection they belong to.
    seen: Totals,
    link: u64,
    ticked: Option<u64>,
    state: ConnectionState,
    wanted: bool,
    /// Since when it protects without a break, or is without a connection.
    since: Option<u64>,
    lost_at: Option<u64>,
}

impl History {
    /// Take one look, about once a second. `link` changes with every connection.
    pub fn tick(
        &mut self,
        now: u64,
        state: ConnectionState,
        wanted: bool,
        link: u64,
        totals: Totals,
    ) {
        if link != self.link {
            self.link = link;
            self.seen = Totals::default();
        }
        let grown = Totals {
            down: totals.down.saturating_sub(self.seen.down),
            up: totals.up.saturating_sub(self.seen.up),
            blocked: totals.blocked.saturating_sub(self.seen.blocked),
        };
        self.seen = totals;
        let passed = self.ticked.map_or(0, |last| now.saturating_sub(last));
        self.ticked = Some(now);
        let slept = passed > PAUSE;
        let seconds = if slept { 0 } else { passed };
        let connected = state == ConnectionState::Connected;
        self.note_changes(now, connected, wanted, slept);

        let slot = self.slot(now);
        slot.down += grown.down;
        slot.up += grown.up;
        slot.blocked += grown.blocked;
        if connected {
            slot.on += seconds;
        } else if !wanted {
            slot.off += seconds;
        }
        self.pending.0 += grown.down;
        self.pending.1 += grown.up;
        // A look between two seconds only adds to the next speed.
        if passed > 0 || self.samples.is_empty() {
            let (down, up) = std::mem::take(&mut self.pending);
            let seconds = passed.max(1);
            self.samples.push_back((down / seconds, up / seconds));
            if self.samples.len() > SAMPLES {
                self.samples.pop_front();
            }
        }
        self.state = state;
        self.wanted = wanted;
    }

    fn note_changes(&mut self, now: u64, connected: bool, wanted: bool, slept: bool) {
        let was = self.state == ConnectionState::Connected;
        if connected && !was {
            self.since = Some(now);
            match self.lost_at.take() {
                Some(at) => self.add(now, Kind::Back, now.saturating_sub(at).to_string()),
                None => self.add(now, Kind::On, String::new()),
            }
        } else if was && !connected {
            self.since = None;
            if wanted && !slept {
                self.lost_at = Some(now);
                self.slot(now).lost += 1;
                self.add(now, Kind::Lost, String::new());
            }
        }
        if self.wanted && !wanted {
            self.lost_at = None;
            self.add(now, Kind::Off, String::new());
        }
    }

    fn add(&mut self, at: u64, kind: Kind, note: String) {
        self.events.push_back(Event { at, kind, note });
        if self.events.len() > EVENTS {
            self.events.pop_front();
        }
    }

    /// The slot of this moment. A clock that was set back keeps the newest one.
    fn slot(&mut self, now: u64) -> &mut Slot {
        let at = now / SLOT;
        if self.slots.back().is_none_or(|slot| slot.at < at) {
            self.slots.push_back(Slot {
                at,
                ..Slot::default()
            });
            while self.slots.len() > SLOTS
                || self
                    .slots
                    .front()
                    .is_some_and(|slot| slot.at + (SLOTS as u64) <= at)
            {
                self.slots.pop_front();
            }
        }
        self.slots.back_mut().expect("just added")
    }

    /// True from the loss of a connection until it is back.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost_at.is_some()
    }

    /// What changes every second.
    #[must_use]
    pub fn live(&self) -> Value {
        let (down, up) = self.samples.back().copied().unwrap_or_default();
        json!({
            "speed": [down, up],
            "since": self.since,
            "slot": self.slots.back().map(slot_json),
        })
    }

    /// Everything, for a screen that has just opened.
    #[must_use]
    pub fn all(&self) -> Value {
        json!({
            "speeds": self.samples.iter().map(|(down, up)| json!([down, up])).collect::<Vec<_>>(),
            "slots": self.slots.iter().map(slot_json).collect::<Vec<_>>(),
            "events": self.events.iter().rev().map(event_json).collect::<Vec<_>>(),
        })
    }

    /// Number of events and the newest slot: the screen needs everything again when
    /// they change.
    #[must_use]
    pub fn mark(&self) -> (u64, u64) {
        (
            self.events.back().map_or(0, |event| event.at) + self.events.len() as u64,
            self.slots.back().map_or(0, |slot| slot.at),
        )
    }

    #[must_use]
    pub fn to_text(&self) -> String {
        json!({
            "version": self.version,
            "slots": self.slots.iter().map(slot_json).collect::<Vec<_>>(),
            "events": self.events.iter().map(event_json).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// Read a stored history; whatever is damaged is left out.
    #[must_use]
    pub fn from_text(text: &str, version: &str, now: u64) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or_default();
        let list = |name: &str| value[name].as_array().cloned().unwrap_or_default();
        let mut slots: Vec<Slot> = list("slots").iter().filter_map(parse_slot).collect();
        // A time in the future would hide everything that comes after it.
        slots.retain(|slot| slot.at <= now / SLOT && slot.at + SLOTS as u64 > now / SLOT);
        slots.sort_by_key(|slot| slot.at);
        slots.dedup_by_key(|slot| slot.at);
        let mut history = Self {
            slots: slots.into(),
            events: list("events").iter().filter_map(parse_event).collect(),
            version: version.to_owned(),
            ..Self::default()
        };
        history.events.retain(|event| event.at <= now);
        if value["version"].as_str().is_some_and(|old| old != version) {
            history.add(now, Kind::Updated, version.to_owned());
        }
        while history.events.len() > EVENTS {
            history.events.pop_front();
        }
        history
    }
}

fn slot_json(slot: &Slot) -> Value {
    json!([
        slot.at,
        slot.down,
        slot.up,
        slot.blocked,
        slot.on,
        slot.off,
        slot.lost
    ])
}

fn parse_slot(value: &Value) -> Option<Slot> {
    let numbers: Vec<u64> = value
        .as_array()?
        .iter()
        .map(Value::as_u64)
        .collect::<Option<_>>()?;
    let [at, down, up, blocked, on, off, lost] = numbers[..] else {
        return None;
    };
    Some(Slot {
        at,
        down,
        up,
        blocked,
        on,
        off,
        lost,
    })
}

fn event_json(event: &Event) -> Value {
    json!([event.at, event.kind.name(), event.note])
}

fn parse_event(value: &Value) -> Option<Event> {
    Some(Event {
        at: value[0].as_u64()?,
        kind: Kind::parse(value[1].as_str()?)?,
        note: value[2].as_str()?.chars().take(32).collect(),
    })
}

/// Where the history is kept: beside the program, where only administrators write.
#[must_use]
pub fn path() -> PathBuf {
    crate::watchdog::state_dir().join("history.json")
}

#[must_use]
pub fn load(path: &Path, version: &str, now: u64) -> History {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    History::from_text(&text, version, now)
}

/// A history that cannot be written is lost at the next start and harms nothing else.
pub fn save(path: &Path, history: &History) {
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = crate::config::write_whole(path, &history.to_text());
}

/// Seconds since 1970.
#[must_use]
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConnectionState::{Connected, Connecting, Disconnected, Error};

    const START: u64 = 1_000_000 * SLOT;

    fn totals(down: u64, up: u64, blocked: u64) -> Totals {
        Totals { down, up, blocked }
    }

    fn kinds(history: &History) -> Vec<Kind> {
        history.events.iter().map(|event| event.kind).collect()
    }

    #[test]
    fn bytes_are_counted_once_and_start_again_with_every_connection() {
        let mut history = History::default();
        history.tick(START, Connected, true, 1, totals(1000, 100, 1));
        history.tick(START + 1, Connected, true, 1, totals(5000, 300, 1));
        history.tick(START + 1, Connected, true, 1, totals(5100, 300, 1));
        history.tick(START + 2, Connected, true, 2, totals(700, 50, 2));
        let slot = history.slots[0];
        assert_eq!((slot.down, slot.up, slot.blocked), (5800, 350, 3));
        assert_eq!(slot.on, 2);
        assert_eq!(history.samples, [(1000, 100), (4000, 200), (800, 50)]);
    }

    #[test]
    fn a_lost_connection_and_its_return_are_told_with_the_time_between() {
        let mut history = History::default();
        history.tick(START, Connecting, true, 0, Totals::default());
        history.tick(START + 1, Connected, true, 1, Totals::default());
        history.tick(START + 2, Error, true, 1, Totals::default());
        history.tick(START + 4, Connecting, true, 0, Totals::default());
        history.tick(START + 5, Connected, true, 2, Totals::default());
        history.tick(START + 6, Disconnected, false, 0, Totals::default());
        assert_eq!(
            kinds(&history),
            [Kind::On, Kind::Lost, Kind::Back, Kind::Off]
        );
        assert_eq!(history.events[2].note, "3");
        assert_eq!(history.slots[0].lost, 1);
        assert_eq!(history.since, None);
    }

    #[test]
    fn sleep_counts_neither_as_protection_nor_as_a_lost_connection() {
        let mut history = History::default();
        history.tick(START, Connected, true, 1, Totals::default());
        history.tick(START + 1000, Error, true, 1, Totals::default());
        assert_eq!((history.slots[0].on, history.slots[0].lost), (0, 0));
        assert_eq!(kinds(&history), [Kind::On]);
    }

    #[test]
    fn what_is_stored_comes_back_and_old_or_damaged_parts_do_not() {
        let mut history = History::from_text("", "1.0.0", START);
        history.tick(START, Connected, true, 1, totals(10, 20, 3));
        let text = history.to_text();
        let same = History::from_text(&text, "1.0.0", START + 1);
        assert_eq!(same.slots, history.slots);
        assert_eq!(same.events, history.events);
        let newer = History::from_text(&text, "1.0.1", START + 1);
        assert_eq!(kinds(&newer), [Kind::On, Kind::Updated]);
        assert_eq!(newer.events[1].note, "1.0.1");
        let later = START + 9 * 86_400;
        assert!(
            History::from_text(&text, "1.0.0", later).slots.is_empty(),
            "older than the screen shows"
        );
        assert!(
            History::from_text(&text, "1.0.0", START - SLOT)
                .slots
                .is_empty(),
            "from the future"
        );
        for broken in ["{", "[]", r#"{"slots":[[1,2],"x"],"events":[[1,"no",""]]}"#] {
            let empty = History::from_text(broken, "1.0.0", START);
            assert!(
                empty.slots.is_empty() && empty.events.is_empty(),
                "{broken}"
            );
        }
    }

    #[test]
    fn the_history_stays_small() {
        let mut history = History::default();
        for step in 0..1000 {
            let state = if step % 2 == 0 { Connected } else { Error };
            history.tick(
                START + step * SLOT,
                state,
                true,
                step,
                totals(u64::MAX / 2000, 0, 0),
            );
        }
        assert_eq!(history.slots.len(), SLOTS);
        assert_eq!(history.samples.len(), SAMPLES);
        assert!(history.events.len() <= EVENTS);
        assert!(history.to_text().len() < 64 * 1024);
    }

    #[test]
    fn a_clock_that_is_set_back_loses_nothing() {
        let mut history = History::default();
        history.tick(START + SLOT, Connected, true, 1, totals(5, 0, 0));
        history.tick(START, Connected, true, 1, totals(9, 0, 0));
        assert_eq!(history.slots.len(), 1);
        assert_eq!(history.slots[0].down, 9);
    }
}
