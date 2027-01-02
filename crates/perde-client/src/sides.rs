//! What leaves this computer, as the provider sees it, next to what really happened
//! (docs/adr/0017). Runs only while the page that shows it is open. Nothing of it is
//! written anywhere.
//!
//! The outside is measured, not claimed: packets are copied where they enter and leave
//! the network card, and a name counts as seen when it can be read in one of them.

use crate::bridge::DnsCache;
use crate::capture::Tap;
use perde_core::origin::Origin;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};

/// Different addresses and names kept between two looks.
const MAX_KINDS: usize = 256;
/// Sites told apart in one message, and addresses listed in it.
const MAX_LISTED: usize = 12;
/// Bytes of a packet that are shown as they are.
const SAMPLE: usize = 24;
/// Most of a greeting that is kept while its name is not complete.
const MAX_GREETING: usize = 8_192;
/// The name that stands outside when the real one is encrypted (ECH).
const COVER_NAME: &str = "cloudflare-ech.com";

// ---- Names in the clear

/// What the first bytes of a connection say about its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Greeting {
    /// Not complete yet.
    More,
    Name(String),
    /// There is no name in it.
    Nameless,
}

/// A host name as it may stand in a greeting; anything else is not shown.
fn host_name(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let fits = (1..=253).contains(&text.len())
        && text.contains('.')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    fits.then(|| text.trim_end_matches('.').to_ascii_lowercase())
}

/// Takes pieces off the front of a message.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    /// A number of `bytes` bytes, and as many bytes as it says.
    fn block(&mut self, bytes: usize) -> Option<&'a [u8]> {
        let len = self
            .take(bytes)?
            .iter()
            .fold(0, |len, b| len << 8 | usize::from(*b));
        self.take(len)
    }
}

/// The body of a ClientHello, put together from its TLS records.
fn client_hello(bytes: &[u8]) -> Result<Vec<u8>, Greeting> {
    let mut records = Reader(bytes);
    let mut hello = Vec::new();
    loop {
        match records.take(3) {
            Some([0x16, 3, _]) => {}
            Some(_) => return Err(Greeting::Nameless),
            None => return Err(Greeting::More),
        }
        hello.extend_from_slice(records.block(2).ok_or(Greeting::More)?);
        if let Some((kind, rest)) = hello.split_first() {
            if *kind != 1 {
                return Err(Greeting::Nameless);
            }
            if let Some(body) = Reader(rest).block(3) {
                return Ok(body.to_vec());
            }
        }
    }
}

fn server_name(hello: &[u8]) -> Option<String> {
    let mut reader = Reader(hello);
    reader.take(2 + 32)?; // version, random
    reader.block(1)?; // session id
    reader.block(2)?; // cipher suites
    reader.block(1)?; // compression
    let mut extensions = Reader(reader.block(2)?);
    while let Some(kind) = extensions.take(2) {
        let body = extensions.block(2)?;
        if kind == [0, 0] {
            let mut list = Reader(Reader(body).block(2)?);
            return (list.take(1)? == [0])
                .then(|| list.block(2))
                .flatten()
                .and_then(host_name);
        }
    }
    None
}

/// The name in the first bytes that a program sends: TLS or plain HTTP.
#[must_use]
pub fn greeting(bytes: &[u8]) -> Greeting {
    if bytes.is_empty() {
        return Greeting::More;
    }
    if bytes[0] == 0x16 {
        return match client_hello(bytes) {
            Ok(hello) => server_name(&hello).map_or(Greeting::Nameless, Greeting::Name),
            Err(other) => other,
        };
    }
    if !bytes[0].is_ascii_uppercase() {
        return Greeting::Nameless;
    }
    let end = bytes.windows(4).position(|part| part == b"\r\n\r\n");
    let head = &bytes[..end.unwrap_or(bytes.len())];
    for line in head.split(|b| *b == b'\n').skip(1) {
        // The last line may still be cut off; it counts only when its end is there.
        let Some(value) = line.strip_suffix(b"\r").or(end.map(|_| line)) else {
            continue;
        };
        if let Some((name, value)) = value.split_at_checked(5)
            && name.eq_ignore_ascii_case(b"host:")
        {
            let host = value.trim_ascii();
            let host = host.split(|b| *b == b':').next().unwrap_or(host);
            return host_name(host).map_or(Greeting::Nameless, Greeting::Name);
        }
    }
    if end.is_some() {
        Greeting::Nameless
    } else {
        Greeting::More
    }
}

/// The name asked for in a DNS query; None for an answer.
fn asked_name(query: &[u8]) -> Option<String> {
    (query.get(2)? & 0x80 == 0)
        .then(|| question_name(query))
        .flatten()
}

/// The name that a DNS message is about.
#[must_use]
pub fn question_name(message: &[u8]) -> Option<String> {
    if message.len() < 12 || message[4..6] != [0, 1] {
        return None;
    }
    let mut reader = Reader(&message[12..]);
    let mut name = Vec::new();
    loop {
        match reader.block(1)? {
            [] => break,
            label => {
                name.extend_from_slice(label);
                name.push(b'.');
            }
        }
    }
    host_name(&name)
}

/// The site a name belongs to: `i.ytimg.com` is `ytimg.com`, `www.meb.gov.tr` is
/// `meb.gov.tr`. Good for reading, not for decisions.
#[must_use]
pub fn site(name: &str) -> &str {
    const SECOND: [&str; 16] = [
        "ac", "av", "bel", "co", "com", "dr", "edu", "gen", "gob", "gov", "k12", "net", "org",
        "pol", "tv", "web",
    ];
    let mut dots = name.rmatch_indices('.').map(|(at, _)| at);
    let (Some(last), Some(before)) = (dots.next(), dots.next()) else {
        return name;
    };
    let country = name.len() - last - 1 == 2;
    if country && SECOND.contains(&&name[before + 1..last]) {
        return dots.next().map_or(name, |at| &name[at + 1..]);
    }
    &name[before + 1..]
}

// ---- The outside

/// Addresses that the provider never sees: this computer and the home network.
fn stays_home(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip == Ipv4Addr::UNSPECIFIED
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_multicast()
                || ip.is_unicast_link_local()
                || ip.is_unique_local()
                || ip == Ipv6Addr::UNSPECIFIED
        }
    }
}

/// One packet at the network card.
#[derive(Debug, PartialEq, Eq)]
struct Packet<'a> {
    source: IpAddr,
    target: IpAddr,
    size: usize,
    /// 6 or 17, with the target port and what the packet carries.
    transport: Option<(u8, u16, &'a [u8])>,
}

fn parse(bytes: &[u8]) -> Option<Packet<'_>> {
    let (source, target, protocol, start, size): (IpAddr, IpAddr, _, _, _) =
        match bytes.first()? >> 4 {
            4 => {
                let header = bytes.first_chunk::<20>()?;
                let address = |at: usize| <[u8; 4]>::try_from(&header[at..at + 4]).ok();
                (
                    address(12)?.into(),
                    address(16)?.into(),
                    header[9],
                    usize::from(header[0] & 15) * 4,
                    usize::from(u16::from_be_bytes([header[2], header[3]])),
                )
            }
            6 => {
                let header = bytes.first_chunk::<40>()?;
                let address = |at: usize| <[u8; 16]>::try_from(&header[at..at + 16]).ok();
                (
                    address(8)?.into(),
                    address(24)?.into(),
                    header[6],
                    40,
                    40 + usize::from(u16::from_be_bytes([header[4], header[5]])),
                )
            }
            _ => return None,
        };
    let body = bytes.get(start..).unwrap_or_default();
    let transport = body.first_chunk::<8>().and_then(|head| {
        let port = u16::from_be_bytes([head[2], head[3]]);
        let data = match protocol {
            6 => usize::from(body.get(12)? >> 4) * 4,
            17 => 8,
            _ => return None,
        };
        Some((protocol, port, body.get(data..)?))
    });
    Some(Packet {
        source,
        target,
        // Windows leaves the length open when it hands the card more than one packet.
        size: if size > start { size } else { bytes.len() },
        transport,
    })
}

#[derive(Debug, Default)]
struct Outside {
    down: u64,
    up: u64,
    packets: u64,
    peers: HashMap<IpAddr, u64>,
    names: BTreeSet<String>,
    sample: Vec<u8>,
}

impl Outside {
    fn note(&mut self, bytes: &[u8], outgoing: bool) {
        let Some(packet) = parse(bytes) else { return };
        if outgoing
            && let Some((protocol, port, data)) = packet.transport
            && self.names.len() < MAX_KINDS
        {
            let name = match (protocol, port) {
                // Asked of the router, it goes on to the provider as it is.
                (17, 53) => asked_name(data),
                (6, 80 | 443) => match greeting(data) {
                    Greeting::Name(name) => Some(name),
                    _ => None,
                },
                _ => None,
            };
            self.names.extend(name.filter(|name| name != COVER_NAME));
        }
        let peer = if outgoing {
            packet.target
        } else {
            packet.source
        };
        if stays_home(peer) || packet.source == packet.target {
            return;
        }
        let size = packet.size as u64;
        *(if outgoing {
            &mut self.up
        } else {
            &mut self.down
        }) += size;
        // The card cuts what Windows hands it in one piece into packets of this size.
        self.packets += size.div_ceil(1_500);
        if self.peers.len() < MAX_KINDS || self.peers.contains_key(&peer) {
            *self.peers.entry(peer).or_default() += size;
        }
        if let Some((_, _, data)) = packet.transport
            && data.len() >= SAMPLE
        {
            self.sample.clear();
            self.sample.extend_from_slice(&data[..SAMPLE]);
        }
    }

    /// `tunnel` is the address of the relay, if there is a connection to it.
    fn message(&self, tunnel: Option<IpAddr>) -> Value {
        let mut peers: Vec<_> = self.peers.iter().collect();
        peers.sort_unstable_by_key(|(ip, bytes)| (std::cmp::Reverse(**bytes), **ip));
        let listed: Vec<_> = peers
            .iter()
            .take(MAX_LISTED)
            .map(|(ip, bytes)| json!([ip.to_string(), bytes, Some(**ip) == tunnel]))
            .collect();
        let sample: String = self.sample.iter().map(|b| format!("{b:02x}")).collect();
        json!({
            "down": self.down,
            "up": self.up,
            "packets": self.packets,
            "peers": listed,
            "names": self.names.iter().take(MAX_LISTED).collect::<Vec<_>>(),
            "sample": sample,
        })
    }
}

// ---- The inside

/// One connection of a program through the tunnel.
#[derive(Debug)]
pub struct Link {
    pub(crate) ip: IpAddr,
    /// The port on the side of the program.
    pub(crate) port: u16,
    pub(crate) name: OnceLock<String>,
    /// Asked for only while the map is open; None inside when Windows cannot tell.
    pub(crate) program: OnceLock<Option<String>>,
    pub(crate) origin: OnceLock<Origin>,
    down: AtomicU64,
    up: AtomicU64,
}

impl Link {
    /// Bytes down and up since the last call.
    pub(crate) fn take(&self) -> (u64, u64) {
        let take = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
        (take(&self.down), take(&self.up))
    }
}

/// The connections that the bridge carries. Kept in memory only, and forgotten with
/// the connection.
#[derive(Debug, Default)]
pub struct Inside {
    links: Mutex<HashMap<u64, Arc<Link>>>,
    next: AtomicU64,
    /// Ended since the last look; filled only while someone looks.
    ended: Mutex<Vec<Arc<Link>>>,
    watched: AtomicBool,
    /// Who finds out the program of a connection, while the map is open.
    naming: Mutex<Option<mpsc::Sender<Arc<Link>>>>,
}

/// Follows one connection for as long as it lasts.
pub struct Follow {
    inside: Arc<Inside>,
    id: u64,
    link: Arc<Link>,
    /// First bytes of the program, until its greeting is understood.
    greeting: Option<Vec<u8>>,
}

impl Inside {
    #[must_use]
    pub fn follow(self: &Arc<Self>, ip: IpAddr, port: u16) -> Follow {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let link = Arc::new(Link {
            ip,
            port,
            name: OnceLock::new(),
            program: OnceLock::new(),
            origin: OnceLock::new(),
            down: AtomicU64::new(0),
            up: AtomicU64::new(0),
        });
        self.links
            .lock()
            .expect("links")
            .insert(id, Arc::clone(&link));
        if let Some(naming) = &*self.naming.lock().expect("naming") {
            let _ = naming.send(Arc::clone(&link));
        }
        Follow {
            inside: Arc::clone(self),
            id,
            link,
            greeting: Some(Vec::new()),
        }
    }

    /// Start or end looking. What moved before does not count.
    pub(crate) fn watch(&self, on: bool) {
        self.watched.store(on, Ordering::Relaxed);
        self.ended.lock().expect("ended").clear();
        for link in self.links.lock().expect("links").values() {
            link.take();
        }
    }

    /// From now on tell `naming` of every connection, beginning with those that are open.
    pub(crate) fn name_with(&self, naming: Option<mpsc::Sender<Arc<Link>>>) {
        // Set first: one that comes in between is told of twice, not missed.
        self.naming.lock().expect("naming").clone_from(&naming);
        let Some(naming) = naming else { return };
        for link in self.links.lock().expect("links").values() {
            let _ = naming.send(Arc::clone(link));
        }
    }

    /// Every connection since the last call; so many at the front are still open.
    pub(crate) fn links(&self) -> (Vec<Arc<Link>>, usize) {
        let mut links: Vec<_> = {
            let links = self.links.lock().expect("links");
            links.values().cloned().collect()
        };
        let open = links.len();
        links.append(&mut self.ended.lock().expect("ended"));
        (links, open)
    }

    /// Give back an ended connection that cannot be counted yet.
    pub(crate) fn look_again(&self, link: Arc<Link>) {
        let mut ended = self.ended.lock().expect("ended");
        if ended.len() < MAX_KINDS {
            ended.push(link);
        }
    }

    /// Bytes of each site since the last look; the name is missing where neither the
    /// program nor its DNS questions tell it for certain.
    fn message(&self, cache: &Mutex<DnsCache>) -> Value {
        let (links, open) = self.links();
        let moved: Vec<_> = links
            .iter()
            .map(|link| {
                let (down, up) = link.take();
                (link, down, up)
            })
            .filter(|(_, down, up)| down + up > 0)
            .collect();
        let unnamed: HashSet<_> = moved
            .iter()
            .filter(|(link, ..)| link.name.get().is_none())
            .map(|(link, ..)| link.ip)
            .collect();
        let asked = if unnamed.is_empty() {
            HashMap::new()
        } else {
            cache.lock().expect("dns cache").sites_of(&unnamed)
        };
        let mut sites = HashMap::<Option<&str>, (u64, u64)>::new();
        for (link, down, up) in &moved {
            let name = link.name.get().map(|name| site(name));
            let name = name.or_else(|| asked.get(&link.ip).map(String::as_str));
            let sum = sites.entry(name).or_default();
            sum.0 += down;
            sum.1 += up;
        }
        let mut sites: Vec<_> = sites.into_iter().collect();
        sites.sort_unstable_by_key(|(name, (down, up))| (std::cmp::Reverse(down + up), *name));
        let rest = sites.split_off(sites.len().min(MAX_LISTED));
        let rest = rest
            .iter()
            .fold((0, 0), |sum, (_, (down, up))| (sum.0 + down, sum.1 + up));
        json!({
            "open": open,
            "sites": sites.iter().map(|(name, (down, up))| json!([name, down, up])).collect::<Vec<_>>(),
            "rest": [rest.0, rest.1],
        })
    }
}

impl Follow {
    /// The relay has reached the target.
    pub fn reached(&self, origin: Option<Origin>) {
        if let Some(origin) = origin {
            let _ = self.link.origin.set(origin);
        }
    }

    #[cfg(test)]
    pub(crate) fn link(&self) -> &Link {
        &self.link
    }

    /// The program sent something.
    pub fn sent(&mut self, bytes: &[u8]) {
        self.link
            .up
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        let Some(kept) = &mut self.greeting else {
            return;
        };
        kept.extend_from_slice(bytes);
        match greeting(kept) {
            Greeting::More if kept.len() < MAX_GREETING => return,
            Greeting::Name(name) if name != COVER_NAME => {
                let _ = self.link.name.set(name);
            }
            _ => {}
        }
        self.greeting = None;
    }

    pub fn received(&self, bytes: usize) {
        self.link.down.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        if let Ok(mut links) = self.inside.links.lock() {
            links.remove(&self.id);
        }
        if self.inside.watched.load(Ordering::Relaxed)
            && let Ok(mut ended) = self.inside.ended.lock()
            && ended.len() < MAX_KINDS
        {
            ended.push(Arc::clone(&self.link));
        }
    }
}

// ---- Both together

/// An open look at both sides. Ends when dropped.
pub struct Look {
    inside: Arc<Inside>,
    outside: Arc<Mutex<Outside>>,
    /// None where the network card cannot be listened to.
    taps: Option<Taps>,
}

impl Look {
    #[must_use]
    pub fn open(inside: &Arc<Inside>) -> Self {
        let mut look = Self::inside_only(inside);
        look.taps = Taps::open(&look.outside);
        look
    }

    fn inside_only(inside: &Arc<Inside>) -> Self {
        inside.watch(true);
        Self {
            inside: Arc::clone(inside),
            outside: Arc::default(),
            taps: None,
        }
    }

    /// What happened since the last call.
    #[must_use]
    pub fn message(&self, tunnel: Option<IpAddr>, cache: &Mutex<DnsCache>) -> String {
        let outside = std::mem::take(&mut *self.outside.lock().expect("outside"));
        json!({
            "t": "sides",
            "seen": self.taps.as_ref().map(|_| outside.message(tunnel)),
            "real": self.inside.message(cache),
        })
        .to_string()
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        self.inside.watch(false);
    }
}

/// The two places to listen at. Perde turns packets around in between, so what comes
/// in is copied before it does that and what goes out after it.
struct Taps {
    _incoming: Tap,
    _outgoing: Tap,
}

impl Taps {
    fn open(outside: &Arc<Mutex<Outside>>) -> Option<Self> {
        let tap = |outgoing| {
            let outside = Arc::clone(outside);
            Tap::open(outgoing, move |packet| {
                outside.lock().expect("outside").note(packet, outgoing);
            })
            .ok()
        };
        Some(Self {
            _incoming: tap(false)?,
            _outgoing: tap(true)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(bytes: usize, body: &[u8]) -> Vec<u8> {
        let len = (body.len() as u32).to_be_bytes();
        [&len[4 - bytes..], body].concat()
    }

    fn hello(name: Option<&str>) -> Vec<u8> {
        let mut extensions = [[0, 43].as_slice(), &block(2, &[2, 3, 4])].concat();
        if let Some(name) = name {
            let entry = [[0].as_slice(), &block(2, name.as_bytes())].concat();
            extensions.extend([0, 0]);
            extensions.extend(block(2, &block(2, &entry)));
        }
        let body = [
            [3, 3].as_slice(),
            &[9; 32],
            &block(1, &[1; 32]),
            &block(2, &[0x13, 1]),
            &block(1, &[0]),
            &block(2, &extensions),
        ]
        .concat();
        [[1].as_slice(), &block(3, &body)].concat()
    }

    fn records(hello: &[u8], size: usize) -> Vec<u8> {
        hello
            .chunks(size)
            .flat_map(|part| [[0x16, 3, 1].as_slice(), &block(2, part)].concat())
            .collect()
    }

    fn name(text: &str) -> Greeting {
        Greeting::Name(text.to_owned())
    }

    #[test]
    fn the_name_of_a_tls_greeting_is_read_in_one_piece_or_many() {
        let message = hello(Some("www.Example.com"));
        for size in [5_000, 40, 7] {
            let bytes = records(&message, size);
            assert_eq!(greeting(&bytes), name("www.example.com"), "{size}");
            for cut in 0..bytes.len() {
                assert_eq!(greeting(&bytes[..cut]), Greeting::More, "{cut} of {size}");
            }
        }
        assert_eq!(greeting(&records(&hello(None), 900)), Greeting::Nameless);
    }

    #[test]
    fn broken_greetings_give_no_name() {
        let message = hello(Some("example.com"));
        for at in 0..message.len() {
            let mut changed = message.clone();
            changed[at] = 0xFF;
            // Whatever it says: no panic, and never a name that is not one.
            if let Greeting::Name(name) = greeting(&records(&changed, 5_000)) {
                assert!(host_name(name.as_bytes()).is_some());
            }
        }
        for odd in ["<b>.com", "a b.com", "localhost", "", "ğ.com"] {
            assert_eq!(host_name(odd.as_bytes()), None, "{odd}");
        }
        assert_eq!(greeting(&[0x17, 3, 3, 0, 9]), Greeting::Nameless);
    }

    #[test]
    fn the_name_of_a_plain_request_is_read() {
        let text = b"GET /a HTTP/1.1\r\nAccept: */*\r\nhost: Example.com:80\r\n\r\n";
        assert_eq!(greeting(text), name("example.com"));
        assert_eq!(greeting(&text[..40]), Greeting::More);
        assert_eq!(greeting(b"GET / HTTP/1.0\r\n\r\n"), Greeting::Nameless);
    }

    fn question(name: &str) -> Vec<u8> {
        let mut query = vec![0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            query.extend(block(1, label.as_bytes()));
        }
        query.extend([0, 0, 1, 0, 1]);
        query
    }

    #[test]
    fn the_name_of_a_question_is_read() {
        let query = question("www.meb.gov.tr");
        assert_eq!(asked_name(&query).as_deref(), Some("www.meb.gov.tr"));
        for cut in 0..query.len() - 5 {
            assert_eq!(asked_name(&query[..cut]), None);
        }
        let mut answer = query;
        answer[2] |= 0x80;
        assert_eq!(asked_name(&answer), None);
    }

    #[test]
    fn names_are_shortened_to_their_site() {
        for (name, expected) in [
            ("i.ytimg.com", "ytimg.com"),
            ("www.meb.gov.tr", "meb.gov.tr"),
            ("a.b.trendyol.com.tr", "trendyol.com.tr"),
            ("com.tr", "com.tr"),
            ("www.t3.tr", "t3.tr"),
            ("x.co", "x.co"),
            ("example.com", "example.com"),
        ] {
            assert_eq!(site(name), expected);
        }
    }

    fn packet(protocol: u8, source: [u8; 4], target: [u8; 4], port: u16, data: &[u8]) -> Vec<u8> {
        let head = if protocol == 6 { 20 } else { 8 };
        let mut packet = vec![0; 20 + head];
        packet[0] = 0x45;
        packet[2..4].copy_from_slice(&((20 + head + data.len()) as u16).to_be_bytes());
        packet[9] = protocol;
        packet[12..16].copy_from_slice(&source);
        packet[16..20].copy_from_slice(&target);
        packet[22..24].copy_from_slice(&port.to_be_bytes());
        if protocol == 6 {
            packet[32] = 0x50;
        }
        packet.extend_from_slice(data);
        packet
    }

    const HOME: [u8; 4] = [192, 168, 1, 50];
    const RELAY: [u8; 4] = [104, 21, 3, 4];

    #[test]
    fn a_tunnel_shows_one_address_and_no_name() {
        let mut outside = Outside::default();
        outside.note(&packet(6, HOME, RELAY, 443, &[0x17; 100]), true);
        outside.note(&packet(6, RELAY, HOME, 50_000, &[0xA5; 4_000]), false);
        // Turned around inside the computer, and the neighbour's printer.
        outside.note(&packet(6, HOME, HOME, 18_080, &[1; 50]), true);
        outside.note(&packet(17, HOME, [224, 0, 0, 251], 5_353, &[1; 50]), true);
        let message = outside.message(Some(RELAY.into()));
        assert_eq!(message["up"], 140);
        assert_eq!(message["down"], 4_040);
        assert_eq!(message["packets"], 4);
        assert_eq!(message["peers"], json!([["104.21.3.4", 4_180, true]]));
        assert_eq!(message["names"], json!([]));
        assert_eq!(message["sample"], "a5".repeat(SAMPLE));
    }

    #[test]
    fn without_protection_names_and_addresses_are_seen() {
        let mut outside = Outside::default();
        let asks = question("www.example.com");
        outside.note(&packet(17, HOME, [192, 168, 1, 1], 53, &asks), true);
        let greets = records(&hello(Some("example.com")), 5_000);
        outside.note(&packet(6, HOME, [93, 184, 216, 34], 443, &greets), true);
        let covered = records(&hello(Some(COVER_NAME)), 5_000);
        outside.note(&packet(6, HOME, RELAY, 443, &covered), true);
        let message = outside.message(None);
        assert_eq!(message["names"], json!(["example.com", "www.example.com"]));
        assert_eq!(message["peers"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn short_and_odd_packets_are_harmless() {
        let whole = packet(6, HOME, RELAY, 443, &records(&hello(Some("a.com")), 90));
        for cut in 0..whole.len() {
            Outside::default().note(&whole[..cut], true);
        }
        let mut six = vec![0x60; 60];
        six[6] = 6;
        Outside::default().note(&six, false);
    }

    #[test]
    fn bytes_are_counted_by_site_while_someone_looks() {
        let inside = Arc::<Inside>::default();
        let cache = Mutex::new(DnsCache::new());
        let mut early = inside.follow([1, 2, 3, 4].into(), 1);
        early.sent(&records(&hello(Some("www.example.com")), 5_000));
        early.received(9_000);
        let look = Look::inside_only(&inside);
        early.received(500);
        {
            let mut short = inside.follow([5, 6, 7, 8].into(), 2);
            short.sent(b"GET / HTTP/1.1\r\nHost: img.example.com\r\n\r\n");
            short.received(100);
            let unknown = inside.follow([9, 9, 9, 9].into(), 3);
            unknown.received(7);
        }
        let value: Value = serde_json::from_str(&look.message(None, &cache)).unwrap();
        assert_eq!(value["real"]["open"], 1);
        assert_eq!(
            value["real"]["sites"],
            json!([["example.com", 600, 41], [null, 7, 0]])
        );
        assert_eq!(value["seen"], Value::Null);
        let value: Value = serde_json::from_str(&look.message(None, &cache)).unwrap();
        assert_eq!(value["real"]["sites"], json!([]));
        drop(look);
        drop(early);
        assert!(inside.links.lock().unwrap().is_empty());
        assert!(inside.ended.lock().unwrap().is_empty());
    }
}
