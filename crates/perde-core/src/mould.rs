//! Pours the traffic into a mould (docs/adr/0019), so that its amount and timing say
//! little about the site behind it.
//!
//! Small exchanges travel in cells of one size. Anything larger starts a wave: for a
//! few seconds the same number of bytes leaves every 20 ms, data first and filling
//! after it. Only at the fixed ends of its parts may a wave end or become faster, so
//! pages differ in a handful of ways instead of thousands. The relay leads; the client
//! follows with a twelfth of the amount.

use crate::frame::{Frame, FrameKind, HEADER_LEN};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const TICK: Duration = Duration::from_millis(20);
/// Bytes of one tick at each level: 2.5 and 8 MB/s.
const LEVELS: [usize; 2] = [50_000, 160_000];
/// Above the levels: a long transfer, which nothing can hide, runs freely.
const FREE: u8 = LEVELS.len() as u8 + 1;
/// Ticks of the parts of a wave: 4, 4 and then always 8 seconds.
const PARTS: [u32; 3] = [200, 200, 400];
/// The client's share of the relay's amount.
const UP_SHARE: usize = 12;
/// This much within half a second starts a wave, and three times as much keeps it.
const START: usize = 5_000;
const SPAN: Duration = Duration::from_millis(500);
const DOWN_CELL: usize = 4_096;
const UP_CELL: usize = 1_024;
/// What the client may hold back; a real upload leaves at once.
const MAX_HELD_UP: usize = 65_536;
/// What may wait here before no more is taken from the streams.
const ENOUGH: usize = 256 * 1_024;
/// Largest piece of filling.
const MAX_FILLING: usize = 32_768;
/// Header and tag around a payload.
const AROUND: usize = HEADER_LEN + 16;
/// The smallest frame on the way: `AROUND` and the header of its message.
const SMALLEST: usize = AROUND + 2;
const MASK: usize = 4;
/// First payload byte of a Pad frame that says something.
const SWITCH: u8 = 0xA8;
const LEVEL: u8 = 0xA7;

/// Asks the relay to shape, or to stop it. A relay up to 0.1.27 ignores it.
#[must_use]
pub fn switch(on: bool) -> Frame {
    Frame::new(FrameKind::Pad, 0, vec![SWITCH, on.into()])
}

/// The relay's answer to it, which names the level.
#[must_use]
pub fn level(level: u8) -> Frame {
    Frame::new(FrameKind::Pad, 0, vec![LEVEL, level])
}

/// What a Pad frame may say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    Switch(bool),
    /// The relay shapes, and is at this level now.
    Level(u8),
}

#[must_use]
pub fn word(pad: &Frame) -> Option<Word> {
    match pad.payload[..] {
        [SWITCH, on] => Some(Word::Switch(on == 1)),
        [LEVEL, level] if level <= FREE => Some(Word::Level(level)),
        _ => None,
    }
}

/// Bytes of a frame that count for the flow: data, and what fills its place.
#[must_use]
pub fn flow_len(frame: &Frame) -> usize {
    match frame.kind {
        FrameKind::Data => frame.payload.len(),
        FrameKind::Pad if word(frame).is_none() => frame.payload.len(),
        _ => 0,
    }
}

/// Exactly what a frame takes on the way, in a WebSocket message of its own. The client
/// masks each of its messages with four more bytes; `mask` is that.
fn size(frame: &Frame, mask: usize) -> usize {
    let len = AROUND + frame.payload.len() + frame.padding.len();
    len + mask + if len < 126 { 2 } else { 4 }
}

/// Filling that takes exactly `bytes`. A rest too small for a frame goes into the padding
/// of the last one: a total that is off by some bytes would tell how many frames it had.
fn fill(out: &mut Vec<Frame>, mut bytes: usize, mask: usize) {
    while bytes >= SMALLEST + mask {
        let mut pad = Frame::new(FrameKind::Pad, 0, Vec::new());
        let len = (bytes - SMALLEST - mask).min(MAX_FILLING);
        pad.payload = vec![0; len];
        if size(&pad, mask) > bytes {
            pad.payload.truncate(len - (size(&pad, mask) - bytes));
        }
        bytes -= size(&pad, mask);
        out.push(pad);
    }
    if bytes == 0 {
        return;
    }
    // Where the header of a message grows, a byte more takes three.
    let grows = |frame: &Frame| {
        let len = AROUND + frame.payload.len() + frame.padding.len();
        len < 126 && len + bytes >= 126
    };
    let at = out.iter().rposition(|frame| !grows(frame));
    if let Some(at) = at {
        out[at].padding.extend(vec![0; bytes]);
    } else if let Some(last) = out.last_mut() {
        last.padding.extend(vec![0; bytes.saturating_sub(2)]);
    }
}

#[derive(Debug)]
struct Wave {
    part: usize,
    left: u32,
    /// Ticks of this part that data has filled.
    full: u32,
}

/// One direction of a connection.
#[derive(Debug)]
pub struct Mould {
    leads: bool,
    level: u8,
    wave: Option<Wave>,
    next: Option<Instant>,
    /// Sizes of what came lately.
    recent: VecDeque<(Instant, usize)>,
    urgent: VecDeque<Frame>,
    bulk: VecDeque<Frame>,
    held: usize,
    told: bool,
    /// Bytes that left while the way was full; the next tick is smaller by them.
    ahead: usize,
}

impl Mould {
    /// For the relay, which decides about the waves.
    #[must_use]
    pub fn leading() -> Self {
        Self::new(true)
    }

    /// For the client, which does as `follow` says.
    #[must_use]
    pub fn following() -> Self {
        Self::new(false)
    }

    fn new(leads: bool) -> Self {
        Self {
            leads,
            level: 0,
            wave: None,
            next: None,
            recent: VecDeque::new(),
            urgent: VecDeque::new(),
            bulk: VecDeque::new(),
            held: 0,
            told: true,
            ahead: 0,
        }
    }

    /// The relay has changed its level.
    pub fn follow(&mut self, level: u8, now: Instant) {
        self.level = level;
        self.next = self.holds().then(|| self.next.unwrap_or(now));
    }

    fn is_held(&self) -> bool {
        (1..FREE).contains(&self.level)
    }

    fn is_empty(&self) -> bool {
        self.urgent.is_empty() && self.bulk.is_empty()
    }

    /// True while frames wait for a tick instead of leaving at once.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.is_held() || !self.is_empty()
    }

    /// False while enough waits here; then nothing more is taken from the streams.
    #[must_use]
    pub fn has_room(&self) -> bool {
        self.held < ENOUGH
    }

    /// When `tick` has to be called next.
    #[must_use]
    pub fn next_tick(&self) -> Option<Instant> {
        self.next
    }

    fn lately(&mut self, now: Instant) -> usize {
        while let Some((at, _)) = self.recent.front()
            && now.saturating_duration_since(*at) >= SPAN
        {
            self.recent.pop_front();
        }
        self.recent.iter().map(|(_, size)| size).sum()
    }

    /// Takes a frame; gives back what has to leave at once.
    pub fn offer(&mut self, frame: Frame, urgent: bool, now: Instant) -> Vec<Frame> {
        let size = self.size(&frame);
        let mut out = Vec::new();
        if self.leads {
            self.recent.push_back((now, size));
            if self.level == 0 && self.lately(now) >= START {
                self.level = 1;
                self.told = false;
                self.wave = Some(Wave {
                    part: 0,
                    left: PARTS[0],
                    full: 0,
                });
                self.next = Some(now);
            }
        }
        if self.holds() {
            self.held += size;
            if urgent {
                self.urgent.push_back(frame);
            } else {
                self.bulk.push_back(frame);
            }
            return out;
        }
        self.tell(&mut out);
        out.push(frame);
        if self.level == 0 {
            let cell = if self.leads { DOWN_CELL } else { UP_CELL };
            let used: usize = out.iter().map(|frame| self.size(frame)).sum();
            let mask = if self.leads { 0 } else { MASK };
            fill(&mut out, used.next_multiple_of(cell) - used, mask);
        }
        out
    }

    fn size(&self, frame: &Frame) -> usize {
        size(frame, if self.leads { 0 } else { MASK })
    }

    fn tell(&mut self, out: &mut Vec<Frame>) {
        if !std::mem::replace(&mut self.told, true) {
            out.push(level(self.level));
        }
    }

    /// What leaves with this tick. `may_send` is false while the way is full: then only
    /// what is urgent goes.
    pub fn tick(&mut self, may_send: bool, now: Instant) -> Vec<Frame> {
        let Some(due) = self.next else {
            return Vec::new();
        };
        // After a stop (a slow line, a sleeping computer) nothing is made up for.
        let next = due + TICK;
        self.next = Some(if next + TICK * 5 < now {
            now + TICK
        } else {
            next
        });

        let mut out = Vec::new();
        self.tell(&mut out);
        if !may_send {
            // The line decides here, not the page: the tick is not lost but comes later.
            self.take(&mut out, 0, false);
            self.ahead += out.iter().map(|frame| self.size(frame)).sum::<usize>();
            return out;
        }
        let free = !self.is_held() || (!self.leads && self.held > MAX_HELD_UP);
        let budget = if free {
            usize::MAX
        } else {
            let share = if self.leads { 1 } else { UP_SHARE };
            LEVELS[usize::from(self.level) - 1] / share
        };
        let budget = budget - std::mem::take(&mut self.ahead).min(budget);
        let left = self.take(&mut out, budget, true);
        if let Some(wave) = &mut self.wave
            && !self.bulk.is_empty()
        {
            wave.full += 1;
        }
        if !free {
            fill(&mut out, left, if self.leads { 0 } else { MASK });
        }
        if self.leads {
            self.advance(now);
        }
        if !self.is_held() {
            // The change is told with the tick that makes it: nobody may call again.
            self.tell(&mut out);
            if self.is_empty() && self.wave.is_none() {
                self.next = None;
            }
        }
        out
    }

    /// Moves waiting frames to `out`; gives back what is left of the budget.
    fn take(&mut self, out: &mut Vec<Frame>, budget: usize, may_send: bool) -> usize {
        let mut left = budget.saturating_sub(out.iter().map(|frame| self.size(frame)).sum());
        while let Some(frame) = self.urgent.pop_front() {
            let size = self.size(&frame);
            self.held -= size;
            left = left.saturating_sub(size);
            out.push(frame);
        }
        let mask = if self.leads { 0 } else { MASK };
        while may_send && let Some(frame) = self.bulk.front_mut() {
            let size = size(frame, mask);
            if size <= left {
                out.extend(self.bulk.pop_front());
                self.held -= size;
                left -= size;
                continue;
            }
            // Data may be cut anywhere; the rest stays in front.
            let room = left.saturating_sub(AROUND + 4 + mask + frame.padding.len());
            if frame.kind == FrameKind::Data && room > 0 {
                let rest = frame.payload.split_off(room);
                let mut head = Frame::new(frame.kind, frame.stream_id, rest);
                std::mem::swap(&mut head.payload, &mut frame.payload);
                head.padding = std::mem::take(&mut frame.padding);
                self.held = self.held - size + self::size(frame, mask);
                left -= self::size(&head, mask);
                out.push(head);
            }
            break;
        }
        left
    }

    /// The end of a part is the only moment at which something may change.
    fn advance(&mut self, now: Instant) {
        let quiet = self.is_empty() && self.lately(now) < 3 * START;
        let Some(wave) = &mut self.wave else {
            return;
        };
        wave.left -= 1;
        if wave.left > 0 {
            return;
        }
        let busy = wave.full * 2 > PARTS[wave.part.min(PARTS.len() - 1)];
        wave.part += 1;
        wave.left = PARTS[wave.part.min(PARTS.len() - 1)];
        wave.full = 0;
        let before = self.level;
        if quiet {
            self.level = 0;
            self.wave = None;
        // Never at the first end: hardly a page is longer than two parts.
        } else if busy && usize::from(self.level) < wave.part {
            self.level = (self.level + 1).min(FREE);
        }
        if self.level != before {
            self.told = false;
        }
    }

    /// Stop shaping: everything that waits.
    pub fn empty(self) -> impl Iterator<Item = Frame> {
        self.urgent.into_iter().chain(self.bulk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(len: usize, first: u8) -> Frame {
        let payload = (0..len).map(|i| (i as u8).wrapping_add(first)).collect();
        Frame::new(FrameKind::Data, 7, payload)
    }

    fn total(frames: &[Frame], mask: usize) -> usize {
        frames.iter().map(|frame| size(frame, mask)).sum()
    }

    /// Runs the ticks that are due until `until`; gives back what each one sent.
    fn run(mould: &mut Mould, now: &mut Instant, until: Instant) -> Vec<Vec<Frame>> {
        let mut ticks = Vec::new();
        while let Some(next) = mould.next_tick()
            && next < until
        {
            *now = next;
            ticks.push(mould.tick(true, next));
        }
        ticks
    }

    #[test]
    fn every_tick_of_a_wave_is_equal_to_the_byte() {
        // Lengths around the one at which the header of a message grows.
        for len in (0..40).chain(90..135).chain([4_000, 32_768]) {
            let start = Instant::now();
            let mut now = start;
            let mut mould = Mould::leading();
            assert!(mould.offer(data(6_000, 0), false, now).is_empty());
            for at in 0..30 {
                let mut frame = data(len, at);
                frame.padding = vec![0; usize::from(at)];
                mould.offer(frame, len < 200 && at % 3 == 0, now);
            }
            let ticks = run(&mut mould, &mut now, start + Duration::from_secs(3));
            assert_eq!(ticks.len(), 150);
            for tick in &ticks {
                assert_eq!(total(tick, 0), LEVELS[0], "{len}");
                for frame in tick {
                    assert_eq!(
                        size(frame, 0),
                        frame.encode().unwrap().len() + 16 + header(frame)
                    );
                }
            }
        }
    }

    /// Of a WebSocket message, as RFC 6455 says.
    fn header(frame: &Frame) -> usize {
        match frame.encode().unwrap().len() + 16 {
            0..126 => 2,
            126..65_536 => 4,
            _ => 10,
        }
    }

    #[test]
    fn data_arrives_whole_and_in_order() {
        let start = Instant::now();
        let mut now = start;
        let mut mould = Mould::leading();
        let sent: Vec<_> = (0..40).map(|at| data(30_000, at)).collect();
        let mut out: Vec<_> = sent
            .iter()
            .flat_map(|frame| mould.offer(frame.clone(), false, now))
            .collect();
        assert!(!mould.has_room() && mould.holds());
        out.extend(run(&mut mould, &mut now, start + Duration::from_secs(20)).concat());
        let bytes = |frames: &[Frame]| -> Vec<u8> {
            let data = frames.iter().filter(|frame| frame.kind == FrameKind::Data);
            data.flat_map(|frame| frame.payload.clone()).collect()
        };
        assert_eq!(bytes(&out), bytes(&sent));
        assert!(mould.held == 0 && !mould.holds() && mould.next_tick().is_none());
        let words: Vec<_> = out.iter().filter_map(word).collect();
        assert_eq!(words, [Word::Level(1), Word::Level(0)]);
    }

    #[test]
    fn small_exchanges_take_cells() {
        let now = Instant::now();
        for len in 0..1_500 {
            let down = Mould::leading().offer(data(len, 0), true, now);
            assert_eq!(total(&down, 0) % DOWN_CELL, 0, "{len}");
            let up = Mould::following().offer(data(len, 0), true, now);
            assert_eq!(total(&up, MASK) % UP_CELL, 0, "{len}");
            assert_eq!(up[0].payload, data(len, 0).payload);
        }
    }

    #[test]
    fn a_wave_ends_or_grows_only_between_its_parts() {
        let start = Instant::now();
        let (mut now, mut mould) = (start, Mould::leading());
        let mut levels = Vec::new();
        mould.offer(data(6_000, 0), false, now);
        // A transfer that never lets the queue run dry, for 20 seconds.
        while now < start + Duration::from_secs(20) {
            while mould.has_room() && mould.holds() {
                mould.offer(data(32_768, 0), false, now);
            }
            if !mould.holds() {
                mould.offer(data(32_768, 0), false, now);
            }
            let Some(next) = mould.next_tick() else { break };
            now = next;
            for frame in mould.tick(true, now) {
                if let Some(Word::Level(level)) = word(&frame) {
                    levels.push((level, now.duration_since(start).as_millis()));
                }
            }
        }
        assert_eq!(levels, [(1, 0), (2, 8_000), (FREE, 15_980)]);
    }

    #[test]
    fn the_client_follows_and_lets_an_upload_go() {
        let start = Instant::now();
        let (mut now, mut mould) = (start, Mould::following());
        mould.follow(1, now);
        mould.offer(data(900, 0), true, now);
        let ticks = run(&mut mould, &mut now, start + Duration::from_secs(1));
        assert!(
            ticks
                .iter()
                .all(|tick| total(tick, MASK) == LEVELS[0] / UP_SHARE)
        );
        for at in 0..8 {
            mould.offer(data(32_768, at), false, now);
        }
        let next = mould.next_tick().unwrap();
        assert!(total(&mould.tick(true, next), MASK) > 200_000);
        mould.follow(0, next);
        assert!(!mould.holds());
    }

    #[test]
    fn a_full_way_gets_only_what_is_urgent() {
        let now = Instant::now();
        let mut mould = Mould::leading();
        mould.offer(data(9_000, 0), false, now);
        let dns = Frame::new(FrameKind::DnsResponse, 3, vec![1; 90]);
        mould.offer(dns.clone(), true, now);
        let out = mould.tick(false, now);
        assert_eq!(out[1..], [dns]);
        let next = mould.tick(true, now + TICK);
        assert_eq!(total(&out, 0) + total(&next, 0), LEVELS[0]);
        // After a long stop nothing is made up for.
        let late = now + Duration::from_secs(60);
        mould.tick(true, late);
        assert!(mould.next_tick().unwrap() > late);
        assert_eq!(mould.empty().count(), 0);
    }

    #[test]
    fn words_are_understood_and_filling_is_none() {
        assert_eq!(word(&switch(true)), Some(Word::Switch(true)));
        assert_eq!(word(&switch(false)), Some(Word::Switch(false)));
        assert_eq!(word(&level(2)), Some(Word::Level(2)));
        assert_eq!(word(&level(9)), None);
        for len in 0..5 {
            let pad = Frame::new(FrameKind::Pad, 0, vec![0; len]);
            assert_eq!((word(&pad), flow_len(&pad)), (None, len));
        }
        assert_eq!(flow_len(&switch(true)), 0);
    }
}
