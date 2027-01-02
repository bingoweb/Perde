//! Which program talks to which place in the world (docs/adr/0018). Runs only while the
//! page that shows it is open, and keeps what it learns in memory until it is closed.
//!
//! A database says where an address is, and is often wrong about large services, which
//! answer from many places under one address. The time that the target took to answer
//! the relay cannot lie: a place farther away than that allows is not shown.

use crate::bridge::DnsCache;
use crate::programs::{Ends, Programs};
use crate::sides::{Inside, Link, site};
use perde_core::origin::{Origin, Place, distance_km};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, mpsc};

/// Connections added up, and lines in one message.
const MAX_KNOWN: usize = 1_024;
const MAX_LISTED: usize = 120;
/// The database places a city or a whole country; near its edge it may still be right.
const TOLERANCE_KM: f64 = 50.0;

/// What is added up under one line: a program, a site and its address.
type Key = (Option<String>, Option<String>, IpAddr);

#[derive(Debug, Default, Clone, Copy)]
struct Sum {
    open: u32,
    down: u64,
    up: u64,
}

/// Where a target can be.
#[derive(Debug, Clone, PartialEq)]
enum Whereabouts {
    At(Place),
    /// The claimed place cannot be right; so many km around the relay can.
    Near(u32),
    Unknown,
}

impl Whereabouts {
    fn of(origin: Option<&Origin>, relay: Option<(f64, f64)>) -> Self {
        let Some(origin) = origin else {
            return Self::Unknown;
        };
        let reach = origin.reach_km();
        match &origin.place {
            Some(place) if relay.is_none_or(|relay| fits(place, relay, reach)) => {
                Self::At(place.clone())
            }
            // Half the earth away is everywhere.
            _ if relay.is_some() && reach < 5_000.0 => Self::Near(round_up(reach)),
            _ => Self::Unknown,
        }
    }

    fn fields(&self) -> Value {
        match self {
            Self::At(place) => json!([
                String::from_utf8_lossy(&place.country),
                place.city,
                place.lat,
                place.lon
            ]),
            Self::Near(km) => json!(km),
            Self::Unknown => Value::Null,
        }
    }
}

fn fits(place: &Place, relay: (f64, f64), reach_km: f64) -> bool {
    distance_km(relay, (place.lat, place.lon)) <= reach_km + TOLERANCE_KM
}

/// The next number that is easy to read.
fn round_up(km: f64) -> u32 {
    let step = if km > 1_000.0 { 500.0 } else { 50.0 };
    ((km / step).ceil().max(1.0) * step) as u32
}

/// Finds the program of every connection on a thread of its own: Windows is asked at
/// once, because a short connection is soon forgotten, and never in the way of traffic.
fn start_naming(
    mut names: impl FnMut(&[Ends]) -> Vec<Option<String>> + Send + 'static,
) -> mpsc::Sender<Arc<Link>> {
    let (found, links) = mpsc::channel::<Arc<Link>>();
    let _ = std::thread::Builder::new()
        .name("programs".to_owned())
        .spawn(move || {
            while let Ok(first) = links.recv() {
                // What came meanwhile is answered by the same look at the table.
                let links: Vec<_> = std::iter::once(first).chain(links.try_iter()).collect();
                let ends: Vec<_> = links.iter().map(|link| (link.port, link.ip)).collect();
                for (link, name) in links.iter().zip(names(&ends)) {
                    let _ = link.program.set(name);
                }
            }
        });
    found
}

/// An open map. Ends when dropped.
pub struct Map {
    inside: Arc<Inside>,
    relay: Option<(f64, f64)>,
    sums: HashMap<Key, Sum>,
    /// The fastest answer of each address, with its place.
    origins: HashMap<IpAddr, Origin>,
}

impl Map {
    /// `places` are those of the configuration; without the place of the relay there is
    /// nothing to measure against, and the database is believed.
    #[must_use]
    pub fn open(inside: &Arc<Inside>, places: &Value) -> Self {
        let mut programs = Programs::default();
        Self::with(inside, places, move |ends| programs.names(ends))
    }

    fn with(
        inside: &Arc<Inside>,
        places: &Value,
        names: impl FnMut(&[Ends]) -> Vec<Option<String>> + Send + 'static,
    ) -> Self {
        inside.watch(true);
        inside.name_with(Some(start_naming(names)));
        let relay = |name| places["server"][name].as_f64();
        Self {
            inside: Arc::clone(inside),
            relay: relay("lat").zip(relay("lon")),
            sums: HashMap::new(),
            origins: HashMap::new(),
        }
    }

    /// Everything since the map was opened.
    #[must_use]
    pub fn message(&mut self, cache: &Mutex<DnsCache>) -> String {
        for sum in self.sums.values_mut() {
            sum.open = 0;
        }
        let (links, open) = self.inside.links();
        let unnamed: HashSet<_> = links
            .iter()
            .filter(|link| link.name.get().is_none())
            .map(|link| link.ip)
            .collect();
        let asked = if unnamed.is_empty() {
            HashMap::new()
        } else {
            cache.lock().expect("dns cache").sites_of(&unnamed)
        };
        for (at, link) in links.into_iter().enumerate() {
            let is_open = at < open;
            let Some(program) = link.program.get() else {
                // Windows is being asked; its bytes wait in the connection.
                if !is_open {
                    self.inside.look_again(link);
                }
                continue;
            };
            if let Some(origin) = link.origin.get() {
                self.learn(link.ip, origin);
            }
            let (down, up) = link.take();
            let site = link.name.get().map(|name| site(name).to_owned());
            let site = site.or_else(|| asked.get(&link.ip).cloned());
            // Not one word yet: it shows up when it says or hears something.
            if down + up == 0 && (site.is_none() || !is_open) {
                continue;
            }
            let sum = self
                .sums
                .entry((program.clone(), site, link.ip))
                .or_default();
            sum.open += u32::from(is_open);
            sum.down += down;
            sum.up += up;
        }
        self.forget();
        self.lines().to_string()
    }

    fn learn(&mut self, ip: IpAddr, origin: &Origin) {
        let known = self.origins.entry(ip).or_insert_with(|| origin.clone());
        known.answered = known.answered.min(origin.answered);
        if known.place.is_none() {
            known.place.clone_from(&origin.place);
        }
    }

    /// A day on this page must not fill the memory: the smallest of what has ended goes.
    fn forget(&mut self) {
        if self.sums.len() <= MAX_KNOWN {
            return;
        }
        let mut ended: Vec<_> = self
            .sums
            .iter()
            .filter(|(_, sum)| sum.open == 0)
            .map(|(key, sum)| (sum.down + sum.up, key.clone()))
            .collect();
        ended.sort_unstable();
        ended.truncate(self.sums.len() - MAX_KNOWN / 2);
        for (_, key) in ended {
            self.sums.remove(&key);
        }
        let used: HashSet<_> = self.sums.keys().map(|(.., ip)| *ip).collect();
        self.origins.retain(|ip, _| used.contains(ip));
    }

    /// Addresses of one site in one place are one line.
    fn lines(&self) -> Value {
        let mut lines = HashMap::<_, (Sum, Value)>::new();
        for ((program, site, ip), sum) in &self.sums {
            let place = Whereabouts::of(self.origins.get(ip), self.relay).fields();
            // Near the relay is one place, however fast each address answered.
            let spot = if place.is_number() {
                "near".to_owned()
            } else {
                place.to_string()
            };
            let (total, shown) = lines
                .entry((program, site, spot))
                .or_insert_with(|| (Sum::default(), place.clone()));
            total.open += sum.open;
            total.down += sum.down;
            total.up += sum.up;
            if place.as_u64() > shown.as_u64() {
                *shown = place;
            }
        }
        let mut lines: Vec<_> = lines.into_iter().collect();
        lines.sort_unstable_by(|(a, (x, _)), (b, (y, _))| {
            let rank = |sum: &Sum| Reverse((sum.open > 0, sum.down + sum.up));
            rank(x).cmp(&rank(y)).then_with(|| a.cmp(b))
        });
        let more = lines.len().saturating_sub(MAX_LISTED);
        let lines: Vec<_> = lines
            .iter()
            .take(MAX_LISTED)
            .map(|((program, site, _), (sum, place))| {
                json!([program, site, place, sum.open, sum.down, sum.up])
            })
            .collect();
        json!({ "t": "map", "lines": lines, "more": more })
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        self.inside.name_with(None);
        self.inside.watch(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const GERMANY: (f64, f64) = (51.22, 6.78);

    fn origin(ms: u64, country: &str, lat: f64, lon: f64) -> Origin {
        Origin {
            answered: Duration::from_millis(ms),
            place: Some(Place {
                country: country.as_bytes().try_into().unwrap(),
                lat,
                lon,
                city: "Yer".to_owned(),
            }),
        }
    }

    #[test]
    fn a_place_too_far_for_its_answer_is_not_believed() {
        let see = |origin: &Origin| Whereabouts::of(Some(origin), Some(GERMANY));
        let california = (37.4, -122.1);
        let fast = origin(3, "US", california.0, california.1);
        assert_eq!(see(&fast), Whereabouts::Near(300));
        let slow = origin(150, "US", california.0, california.1);
        assert_eq!(see(&slow), Whereabouts::At(slow.place.clone().unwrap()));
        // In the same town the answer takes no time at all.
        let here = origin(0, "DE", 51.3, 6.9);
        assert!(matches!(see(&here), Whereabouts::At(_)));
        // Without a place of the relay nothing can be measured.
        assert!(matches!(
            Whereabouts::of(Some(&fast), None),
            Whereabouts::At(_)
        ));
        let nowhere = Origin {
            place: None,
            ..fast
        };
        assert_eq!(see(&nowhere), Whereabouts::Near(300));
        let late = Origin {
            answered: Duration::from_millis(300),
            place: None,
        };
        assert_eq!(see(&late), Whereabouts::Unknown);
        assert_eq!(Whereabouts::of(None, Some(GERMANY)), Whereabouts::Unknown);
    }

    fn settle(link: &crate::sides::Follow) {
        for _ in 0..500 {
            if link.link().program.get().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no program");
    }

    fn open(inside: &Arc<Inside>) -> Map {
        let places = json!({"server": {"lat": GERMANY.0, "lon": GERMANY.1}});
        Map::with(inside, &places, |ends| {
            let name = |port: u16| (port != 9).then(|| format!("p{port}"));
            ends.iter().map(|(port, _)| name(*port)).collect()
        })
    }

    fn lines(map: &mut Map) -> Value {
        let cache = Mutex::new(DnsCache::new());
        serde_json::from_str::<Value>(&map.message(&cache)).unwrap()["lines"].take()
    }

    fn request(name: &str) -> Vec<u8> {
        format!("GET / HTTP/1.1\r\nHost: {name}\r\n\r\n").into_bytes()
    }

    #[test]
    fn programs_sites_and_places_come_together() {
        let inside = Arc::<Inside>::default();
        // Open before the map was.
        let mut early = inside.follow([1, 1, 1, 1].into(), 1);
        early.sent(&request("www.example.com"));
        early.reached(Some(origin(150, "US", 37.4, -122.1)));
        early.received(9_000);
        let mut map = open(&inside);
        settle(&early);
        assert_eq!(
            lines(&mut map),
            json!([["p1", "example.com", ["US", "Yer", 37.4, -122.1], 1, 0, 0]])
        );
        early.received(100);
        {
            // Another address of the same site in the same place, and soon over.
            let mut second = inside.follow([1, 1, 1, 2].into(), 1);
            second.sent(&request("img.example.com"));
            second.reached(Some(origin(160, "US", 37.4, -122.1)));
            second.received(50);
            settle(&second);
        }
        let unknown = inside.follow([2, 2, 2, 2].into(), 9);
        unknown.received(7);
        settle(&unknown);
        let sent = request("img.example.com").len();
        assert_eq!(
            lines(&mut map),
            json!([
                [
                    "p1",
                    "example.com",
                    ["US", "Yer", 37.4, -122.1],
                    1,
                    150,
                    sent
                ],
                [null, null, null, 1, 7, 0]
            ])
        );
        // A faster answer from the same address shows that it is not there at all.
        let mut third = inside.follow([1, 1, 1, 1].into(), 1);
        third.sent(&request("example.com"));
        third.reached(Some(origin(2, "US", 37.4, -122.1)));
        settle(&third);
        let seen = lines(&mut map);
        assert_eq!(seen[0][2], json!(200));
        assert_eq!(seen[0][3], json!(2));
        drop(map);
        assert!(early.link().program.get().is_some());
        let later = inside.follow([3, 3, 3, 3].into(), 5);
        std::thread::sleep(Duration::from_millis(30));
        assert!(later.link().program.get().is_none(), "nobody asks any more");
    }

    #[test]
    fn a_long_look_stays_small() {
        let inside = Arc::<Inside>::default();
        let mut map = open(&inside);
        for at in 0..3_000u32 {
            let ip = IpAddr::from((0x0100_0000 + at).to_be_bytes());
            map.learn(ip, &origin(20, "DE", 50.0, 8.0));
            let key = (None, Some(format!("s{at}.com")), ip);
            let sum = Sum {
                open: u32::from(at == 0),
                down: at.into(),
                up: 0,
            };
            map.sums.insert(key, sum);
        }
        map.forget();
        assert!(map.sums.len() <= MAX_KNOWN && map.origins.len() == map.sums.len());
        let value = map.lines();
        assert_eq!(value["lines"].as_array().unwrap().len(), MAX_LISTED);
        assert_eq!(value["lines"][0][1], "s0.com", "what is open stays");
        assert_eq!(value["lines"][1][1], "s2999.com");
    }
}
