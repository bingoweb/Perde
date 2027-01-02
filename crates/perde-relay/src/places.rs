//! Where addresses are: a copy of the free DB-IP city database, renewed once a month by
//! deploy/perde-places.timer. The relay runs without it just the same.

use maxminddb::Reader;
use perde_core::origin::Place;
use serde::Deserialize;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

pub const DEFAULT_PATH: &str = "/var/lib/perde/places.mmdb";
/// How often the file is looked at; it is read only when it is another one.
const LOOK_EVERY: Duration = Duration::from_mins(1);

/// What Perde uses of an entry.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Entry<'a> {
    #[serde(borrow)]
    country: Country<'a>,
    #[serde(borrow)]
    city: City<'a>,
    location: Location,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Country<'a> {
    iso_code: &'a str,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct City<'a> {
    #[serde(borrow)]
    names: Names<'a>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Names<'a> {
    en: &'a str,
}

#[derive(Debug, Default, Deserialize)]
struct Location {
    latitude: Option<f64>,
    longitude: Option<f64>,
}

impl Entry<'_> {
    fn place(&self) -> Option<Place> {
        Some(Place {
            country: self.country.iso_code.as_bytes().try_into().ok()?,
            lat: self.location.latitude?,
            lon: self.location.longitude?,
            // "Frankfurt am Main (Innenstadt I)": the part of the city says too much.
            city: self
                .city
                .names
                .en
                .split(" (")
                .next()
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

/// The database in use, and the age of the file it came from.
type Loaded = (SystemTime, Reader<Vec<u8>>);

#[derive(Debug)]
pub struct Places {
    path: PathBuf,
    loaded: RwLock<Option<Arc<Loaded>>>,
}

impl Places {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            loaded: RwLock::default(),
        }
    }

    /// Read the file if it is not the one in use. A broken file changes nothing.
    fn refresh(&self) {
        let Ok(age) = std::fs::metadata(&self.path).and_then(|file| file.modified()) else {
            return;
        };
        let current = self.loaded.read().expect("places").clone();
        if current.is_some_and(|loaded| loaded.0 == age) {
            return;
        }
        match std::fs::read(&self.path).map(Reader::from_source) {
            Ok(Ok(reader)) => {
                *self.loaded.write().expect("places") = Some(Arc::new((age, reader)));
            }
            Ok(Err(err)) => eprintln!("perde-relay: places are unreadable: {err}"),
            Err(err) => eprintln!("perde-relay: places cannot be read: {err}"),
        }
    }

    /// Keep up with the file for as long as the relay runs.
    pub async fn keep(self: Arc<Self>) {
        loop {
            let places = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || places.refresh()).await;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }

    #[must_use]
    pub fn find(&self, ip: IpAddr) -> Option<Place> {
        let loaded = self.loaded.read().expect("places").clone()?;
        let found = loaded.1.lookup(ip).ok()?;
        found.decode::<Entry<'_>>().ok()??.place()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database with one entry for all addresses, as its format describes it.
    fn database(city: &str) -> Vec<u8> {
        let text = |s: &str| [&[0x40 | s.len() as u8], s.as_bytes()].concat();
        let map = |pairs: &[(&str, Vec<u8>)]| {
            let mut bytes = vec![0xE0 | pairs.len() as u8];
            for (key, value) in pairs {
                bytes.extend(text(key));
                bytes.extend(value);
            }
            bytes
        };
        let double = |value: f64| [&[0x68], value.to_be_bytes().as_slice()].concat();
        let number = |value: u8| vec![0xA1, value];
        let long = |value: u8| vec![0xC1, value];
        let entry = map(&[
            ("city", map(&[("names", map(&[("en", text(city))]))])),
            ("country", map(&[("iso_code", text("DE"))])),
            (
                "location",
                map(&[("latitude", double(50.11)), ("longitude", double(8.68))]),
            ),
        ]);
        // One node; both of its records lead to the entry (1 node + 16 bytes apart).
        let mut bytes = vec![0, 0, 17, 0, 0, 17];
        bytes.extend([0; 16]);
        bytes.extend(entry);
        bytes.extend(b"\xab\xcd\xefMaxMind.com");
        bytes.extend(map(&[
            ("node_count", long(1)),
            ("record_size", number(24)),
            ("ip_version", number(4)),
            ("database_type", text("Test-City")),
            ("languages", vec![0x01, 0x04, 0x42, b'e', b'n']),
            ("binary_format_major_version", number(2)),
            ("binary_format_minor_version", number(0)),
            ("build_epoch", vec![0x01, 0x02, 1]),
            ("description", map(&[("en", text("x"))])),
        ]));
        bytes
    }

    #[test]
    fn an_address_is_found_and_a_new_file_taken() {
        let dir = std::env::temp_dir().join(format!("perde-places-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("places.mmdb");
        let places = Places::new(path.clone());
        let ip = "192.0.2.1".parse().unwrap();
        places.refresh();
        assert_eq!(places.find(ip), None, "no file yet");

        let write = |bytes: &[u8], age: u64| {
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(age))
                .unwrap();
            places.refresh();
        };
        write(&database("Frankfurt am Main (City)"), 1_000);
        let place = places.find(ip).expect("found");
        assert_eq!((&place.country, place.lat, place.lon), (b"DE", 50.11, 8.68));
        assert_eq!(place.city, "Frankfurt am Main");

        write(b"half a file", 2_000);
        assert!(places.find(ip).is_some(), "the old one stays in use");
        write(&database("Bonn"), 3_000);
        assert_eq!(places.find(ip).unwrap().city, "Bonn");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Run by hand against the real file: `PERDE_PLACES=… cargo test -- --ignored`.
    #[test]
    #[ignore = "needs the real database"]
    fn the_real_database_answers() {
        let places = Places::new(std::env::var("PERDE_PLACES").expect("PERDE_PLACES").into());
        places.refresh();
        for ip in ["8.8.8.8", "193.140.0.1", "2a00:1450:4001:82a::2004"] {
            println!("{ip} {:?}", places.find(ip.parse().unwrap()));
        }
        assert!(places.find("193.140.0.1".parse().unwrap()).is_some());
    }
}
