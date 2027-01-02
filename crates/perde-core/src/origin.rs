//! Where a target answered from: the payload of an OpenOk frame (docs/adr/0018).
//!
//! The relay measures how long the target took to answer and looks its address up in a
//! database of its own. The time is the stronger of the two: no answer travels faster
//! than light in glass, so a place too far away for its answer cannot be the right one.
//!
//! ```text
//! answer time in µs (4) | country (2) | latitude × 100 (2) | longitude × 100 (2) | city
//! ```
//!
//! Everything after the time is missing when the address is unknown. A relay up to
//! 0.1.25 sends nothing, and a client up to that version does not look.

use std::time::Duration;

/// Longest city name that is sent, in bytes.
const MAX_CITY: usize = 60;
/// Way of light in glass there and back, in km per millisecond of answer time.
const KM_PER_MS: f64 = 100.0;
const EARTH_KM: f64 = 6_371.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// ISO 3166-1 alpha-2.
    pub country: [u8; 2],
    pub lat: f64,
    pub lon: f64,
    pub city: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Origin {
    pub answered: Duration,
    pub place: Option<Place>,
}

impl Origin {
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let time = u32::try_from(self.answered.as_micros()).unwrap_or(u32::MAX);
        let mut bytes = time.to_be_bytes().to_vec();
        if let Some(place) = &self.place {
            bytes.extend(place.country);
            for degrees in [place.lat, place.lon] {
                bytes.extend(((degrees * 100.0).round() as i16).to_be_bytes());
            }
            let end = place.city.floor_char_boundary(MAX_CITY);
            bytes.extend(&place.city.as_bytes()[..end]);
        }
        bytes
    }

    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (time, rest) = bytes.split_first_chunk::<4>()?;
        Some(Self {
            answered: Duration::from_micros(u32::from_be_bytes(*time).into()),
            place: place(rest),
        })
    }

    /// The farthest the target can be from the relay.
    #[must_use]
    pub fn reach_km(&self) -> f64 {
        self.answered.as_secs_f64() * 1_000.0 * KM_PER_MS
    }
}

fn place(bytes: &[u8]) -> Option<Place> {
    let (head, city) = bytes.split_first_chunk::<6>()?;
    let [a, b, lat @ .., _, _] = *head;
    let degrees = |bytes: [u8; 2]| f64::from(i16::from_be_bytes(bytes)) / 100.0;
    let (lat, lon) = (degrees(lat), degrees([head[4], head[5]]));
    let fits = a.is_ascii_uppercase()
        && b.is_ascii_uppercase()
        && lat.abs() <= 90.0
        && lon.abs() <= 180.0
        && city.len() <= MAX_CITY;
    let city = std::str::from_utf8(city).ok().filter(|_| fits)?;
    Some(Place {
        country: [a, b],
        lat,
        lon,
        city: city.chars().filter(|c| !c.is_control()).collect(),
    })
}

/// Distance over the ground between two places given as latitude and longitude.
#[must_use]
pub fn distance_km(from: (f64, f64), to: (f64, f64)) -> f64 {
    let (lat1, lat2) = (from.0.to_radians(), to.0.to_radians());
    let half = |degrees: f64| (degrees.to_radians() / 2.0).sin().powi(2);
    let a = half(to.0 - from.0) + lat1.cos() * lat2.cos() * half(to.1 - from.1);
    2.0 * EARTH_KM * a.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(city: &str) -> Origin {
        Origin {
            answered: Duration::from_micros(1_234),
            place: Some(Place {
                country: *b"DE",
                lat: 50.11,
                lon: -8.68,
                city: city.to_owned(),
            }),
        }
    }

    #[test]
    fn an_origin_survives_the_way() {
        let full = origin("Frankfurt");
        assert_eq!(Origin::from_bytes(&full.to_bytes()), Some(full));
        let unknown = Origin {
            answered: Duration::from_millis(80),
            place: None,
        };
        assert_eq!(Origin::from_bytes(&unknown.to_bytes()), Some(unknown));
        assert_eq!(Origin::from_bytes(&[]), None, "an older relay");
    }

    #[test]
    fn a_long_name_is_cut_between_letters() {
        let bytes = origin(&"ğ".repeat(40)).to_bytes();
        let place = Origin::from_bytes(&bytes).unwrap().place.unwrap();
        assert_eq!(place.city, "ğ".repeat(30));
    }

    #[test]
    fn impossible_places_are_dropped_and_the_time_kept() {
        let good = origin("X").to_bytes();
        for (at, value) in [(4, b'd'), (6, 0x7F), (8, 0x7F), (10, 0xFF)] {
            let mut bytes = good.clone();
            bytes[at] = value;
            let read = Origin::from_bytes(&bytes).unwrap();
            assert_eq!(read.place, None, "{at}");
            assert_eq!(read.answered, Duration::from_micros(1_234));
        }
        for cut in 5..10 {
            assert_eq!(Origin::from_bytes(&good[..cut]).unwrap().place, None);
        }
    }

    #[test]
    fn distances_and_reach_are_right() {
        let (dusseldorf, ankara) = ((51.22, 6.78), (39.93, 32.86));
        let km = distance_km(dusseldorf, ankara);
        assert!((2_330.0..2_430.0).contains(&km), "{km}");
        assert!(distance_km(ankara, ankara) < 0.001);
        let far = distance_km((0.0, 0.0), (0.0, 180.0));
        assert!((20_000.0..20_030.0).contains(&far));
        // Two milliseconds from Germany cannot be California.
        let fast = Origin {
            answered: Duration::from_millis(2),
            place: None,
        };
        assert!(fast.reach_km() < distance_km(dusseldorf, (37.4, -122.1)));
    }
}
