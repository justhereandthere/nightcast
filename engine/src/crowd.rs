//! The visitors of one night. Each has an address of its own and speaks TCP
//! and HTTP for itself, in the time of the copy it visits: its patience, its
//! retries and its pauses pass as the copy's clock does, so that a visitor
//! who waits ten seconds waits ten of the copy's.
//!
//! Nothing here reads a clock or a socket. What arrives is handed in, what
//! is to be sent is written to [`Out`], and [`Crowd::next`] says when the
//! crowd next has something to do.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use crate::lapse::ticks;

/// How long somebody waits for an answer before giving up.
pub const PATIENCE: Duration = Duration::from_secs(20);
/// How long a finished visitor waits for the server to hang up too.
const LINGER: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_millis(1000);
/// How often the watchman looks whether the server still answers.
pub const ROUNDS: Duration = Duration::from_secs(30);

const SEGMENT: usize = 1398; // a card of 1450 bytes, less 40 of headers and 12 spare
const WINDOW: u16 = 0xffff; // times 2^7
const SCALE: u8 = 7;

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

/// The addresses of visitors: 198.18.0.0/15, set aside for tests by RFC 2544
/// and routed nowhere, so that no answer of a copy can reach a real person.
const VISITORS: u32 = 0xc612_0100;
const WATCHMAN: u32 = 0xc612_0002;
/// Where the probe sends what it sees.
pub const LISTENER: u32 = 0xc612_0001;
const ROOM_FOR: u32 = 0x0001_fd00;

/// The address a visitor comes from.
pub fn address(who: u32) -> Ipv4Addr {
    Ipv4Addr::from(VISITORS + who % ROOM_FOR)
}

/// One visit of a night.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Visit {
    /// Milliseconds after the night began.
    pub at: u32,
    pub who: u32,
    /// Which of the plan's pages.
    pub page: u32,
}

/// What one night has in store.
#[derive(Debug, Default)]
pub struct Plan {
    /// In the order they come.
    pub visits: Vec<Visit>,
    pub pages: Arc<Vec<String>>,
    /// The page the watchman asks for.
    pub check: String,
    pub host: String,
}

/// Where the copy is on its network, and who stands between it and the crowd.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub card: [u8; 6],
    pub gate: [u8; 6],
    pub address: Ipv4Addr,
    pub port: u16,
}

/// Frames to be put on the card.
#[derive(Default)]
pub struct Out {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Out {
    pub fn frames(&self) -> impl Iterator<Item = &[u8]> {
        self.ends.iter().scan(0, |from, end| {
            let frame = &self.bytes[*from..*end];
            *from = *end;
            Some(frame)
        })
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
    }

    fn frame(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        write(&mut self.bytes);
        self.ends.push(self.bytes.len());
    }
}

/// What a visitor got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// An answer, with this status.
    Status(u16),
    /// Nobody listens.
    Refused,
    /// The connection was broken off.
    Broken,
    /// No answer, or not all of one, in twenty seconds.
    Silence,
}

impl Heard {
    pub fn good(self) -> bool {
        matches!(self, Self::Status(status) if status < 500)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Reply {
    /// The copy's counter when the visitor knocked.
    pub began: u64,
    /// Ticks until the last byte of the answer.
    pub took: u64,
    pub heard: Heard,
    pub bytes: u64,
    /// None for the watchman's.
    pub visit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// It knocked.
    Knocks,
    /// It asked, and listens.
    Listens,
    /// It has its answer and hung up; the server has yet to.
    Leaves,
}

struct Connection {
    visit: Option<u32>,
    state: State,
    began: u64,
    /// The first byte of ours not yet acknowledged, and the next to send.
    unheard: u32,
    ours: u32,
    /// The next byte of the server's.
    theirs: u32,
    asked: bool,
    http: Http,
    retry: Option<u64>,
    tries: u32,
    /// When its patience ends.
    until: u64,
    /// The turn it stands under in `turns`: any other is stale.
    turn: u64,
}

/// Everybody who visits one copy.
pub struct Crowd {
    plan: Arc<Plan>,
    place: Place,
    khz: u64,
    /// The copy's counter when the night began.
    began: u64,
    coming: usize,
    rounds: Option<u64>,
    port: u16,
    connections: HashMap<(u32, u16), Connection>,
    turns: BinaryHeap<Reverse<(u64, u32, u16)>>,
    pub replies: Vec<Reply>,
    /// What the probe said.
    pub letters: Vec<Vec<u8>>,
    /// Connections the server opened, or tried to, to somewhere outside.
    pub outward: u64,
    asks: u16,
}

impl Crowd {
    pub fn new(plan: Arc<Plan>, place: Place, khz: u64, began: u64) -> Self {
        let rounds = (!plan.check.is_empty()).then_some(began);
        Self {
            plan,
            place,
            khz,
            began,
            coming: 0,
            rounds,
            port: 20000,
            connections: HashMap::new(),
            turns: BinaryHeap::new(),
            replies: Vec::new(),
            letters: Vec::new(),
            outward: 0,
            asks: 0,
        }
    }

    /// Joins the night where it is by now: who was to come before has been there.
    pub fn join(&mut self, now: u64) {
        self.coming = self.plan.visits.partition_point(|visit| self.began + u64::from(visit.at) * self.khz < now);
        self.rounds = self.rounds.map(|first| first.max(now));
    }

    fn ticks(&self, span: Duration) -> u64 {
        ticks(self.khz, span)
    }

    fn comes(&self, at: usize) -> Option<u64> {
        let visit = self.plan.visits.get(at)?;
        Some(self.began + u64::from(visit.at) * self.khz)
    }

    #[cfg(test)]
    fn here(&self) -> usize {
        self.connections.len()
    }

    /// When the crowd next has something to do, if ever.
    pub fn next(&mut self) -> Option<u64> {
        while let Some(Reverse((when, who, port))) = self.turns.peek() {
            if self.connections.get(&(*who, *port)).is_some_and(|one| one.turn == *when) {
                break;
            }
            self.turns.pop();
        }
        let turn = self.turns.peek().map(|Reverse((when, ..))| *when);
        [turn, self.comes(self.coming), self.rounds].into_iter().flatten().min()
    }

    /// Does what is due by `now`.
    pub fn due(&mut self, now: u64, out: &mut Out) {
        while let Some(when) = self.comes(self.coming)
            && when <= now
        {
            let visit = self.plan.visits[self.coming];
            let who = u32::from(address(visit.who));
            self.knock(who, Some(self.coming as u32), now, out);
            self.coming += 1;
        }
        if let Some(when) = self.rounds
            && when <= now
        {
            self.knock(WATCHMAN, None, now, out);
            self.rounds = Some(when.max(now.saturating_sub(self.ticks(ROUNDS))) + self.ticks(ROUNDS));
        }
        while let Some(Reverse((when, who, port))) = self.turns.peek().copied()
            && when <= now
        {
            self.turns.pop();
            if self.connections.get(&(who, port)).is_some_and(|one| one.turn == when) {
                self.turn(who, port, now, out);
            }
        }
    }

    /// Ends the visits still under way, unanswered: the server is gone.
    pub fn leave(&mut self) {
        for (_, one) in self.connections.drain() {
            if one.state != State::Leaves {
                self.replies.push(Reply {
                    began: one.began,
                    took: 0,
                    heard: Heard::Broken,
                    bytes: 0,
                    visit: one.visit,
                });
            }
        }
    }

    fn knock(&mut self, who: u32, visit: Option<u32>, now: u64, out: &mut Out) {
        let port = loop {
            self.port = if self.port == 60999 { 20000 } else { self.port + 1 };
            if !self.connections.contains_key(&(who, self.port)) {
                break self.port;
            }
        };
        let first = (now as u32).wrapping_mul(0x9e37_79b1) ^ who;
        let mut one = Connection {
            visit,
            state: State::Knocks,
            began: now,
            unheard: first,
            ours: first.wrapping_add(1),
            theirs: 0,
            asked: false,
            http: Http::default(),
            retry: None,
            tries: 0,
            until: now + self.ticks(PATIENCE),
            turn: 0,
        };
        self.segment(out, who, port, &one, SYN, first, &[]);
        one.retry = Some(now + self.ticks(FIRST_RETRY));
        self.settle(who, port, one);
    }

    /// Keeps a connection, with its next turn.
    fn settle(&mut self, who: u32, port: u16, mut one: Connection) {
        let turn = one.retry.map_or(one.until, |retry| retry.min(one.until));
        if turn != one.turn {
            one.turn = turn;
            self.turns.push(Reverse((turn, who, port)));
        }
        self.connections.insert((who, port), one);
    }

    fn question(&self, one: &Connection) -> Vec<u8> {
        let (page, who) = match one.visit {
            Some(visit) => {
                let visit = self.plan.visits[visit as usize];
                (self.plan.pages[visit.page as usize].as_str(), Some(visit.who))
            }
            None => (self.plan.check.as_str(), None),
        };
        let host = &self.plan.host;
        let mut said = format!(
            "GET {page} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: nightcast\r\nAccept: */*\r\nConnection: close\r\n"
        );
        if let Some(who) = who {
            said.push_str(&format!("X-Forwarded-For: {}\r\n", address(who)));
        }
        said.push_str("\r\n");
        said.into_bytes()
    }

    /// A connection's turn came: somebody tries again, or has waited enough.
    fn turn(&mut self, who: u32, port: u16, now: u64, out: &mut Out) {
        let Some(mut one) = self.connections.remove(&(who, port)) else { return };
        if now >= one.until {
            if one.state != State::Leaves {
                self.replies.push(Reply {
                    began: one.began,
                    took: now - one.began,
                    heard: Heard::Silence,
                    bytes: one.http.body,
                    visit: one.visit,
                });
            }
            self.segment(out, who, port, &one, RST | ACK, one.ours, &[]);
            return;
        }
        one.tries += 1;
        match one.state {
            State::Knocks => self.segment(out, who, port, &one, SYN, one.unheard, &[]),
            State::Listens => {
                let question = self.question(&one);
                let left = one.ours.wrapping_sub(one.unheard) as usize;
                let from = question.len().saturating_sub(left);
                self.say(out, who, port, &one, one.unheard, &question[from..]);
            }
            State::Leaves => self.segment(out, who, port, &one, FIN | ACK, one.unheard, &[]),
        }
        one.retry = Some(now + (self.ticks(FIRST_RETRY) << one.tries.min(4)));
        self.settle(who, port, one);
    }

    /// Sends what a visitor says, in as many pieces as it takes.
    fn say(&self, out: &mut Out, who: u32, port: u16, one: &Connection, from: u32, words: &[u8]) {
        let mut from = from;
        for piece in words.chunks(SEGMENT) {
            self.segment(out, who, port, one, PSH | ACK, from, piece);
            from = from.wrapping_add(piece.len() as u32);
        }
    }

    /// What the copy sent.
    pub fn hears(&mut self, frame: &[u8], now: u64, out: &mut Out) {
        let Some((kind, packet)) = frame.get(12..14).zip(frame.get(14..)) else { return };
        match kind {
            [0x08, 0x00] => self.packet(packet, now, out),
            [0x08, 0x06] => self.who_has(packet, out),
            _ => {}
        }
    }

    /// The copy asks for the hardware address of its gate: answered here, so
    /// that the answer is counted and never leapt over.
    fn who_has(&self, asked: &[u8], out: &mut Out) {
        if asked.len() < 28 || asked[..8] != [0, 1, 8, 0, 6, 4, 0, 1] || asked[14..18] == asked[24..28] {
            return;
        }
        out.frame(|frame| {
            frame.extend_from_slice(&self.place.card);
            frame.extend_from_slice(&self.place.gate);
            frame.extend_from_slice(&[0x08, 0x06, 0, 1, 8, 0, 6, 4, 0, 2]);
            frame.extend_from_slice(&self.place.gate);
            frame.extend_from_slice(&asked[24..28]);
            frame.extend_from_slice(&asked[8..18]);
        });
    }

    fn packet(&mut self, packet: &[u8], now: u64, out: &mut Out) {
        let Some(header) = packet.first().map(|first| usize::from(first & 15) * 4) else { return };
        if packet.len() < header.max(20) + 8 {
            return;
        }
        // A packet the card made larger than its own count holds: taken as long as it came.
        let long = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
        let long = if long < header { packet.len() } else { long.min(packet.len()) };
        let to = u32::from_be_bytes([packet[16], packet[17], packet[18], packet[19]]);
        let words = &packet[header..long];
        match packet[9] {
            17 if to == LISTENER => self.letters.extend(words.get(8..).map(<[u8]>::to_vec)),
            6 if words.len() >= 20 => {
                if to & 0xfffe_0000 == VISITORS & 0xfffe_0000 {
                    self.tcp(to, words, now, out);
                } else if words[13] & (SYN | ACK) == SYN {
                    self.outward += 1;
                }
            }
            _ => {}
        }
    }

    fn tcp(&mut self, who: u32, words: &[u8], now: u64, out: &mut Out) {
        let port = u16::from_be_bytes([words[2], words[3]]);
        let their = u32::from_be_bytes([words[4], words[5], words[6], words[7]]);
        let acknowledged = u32::from_be_bytes([words[8], words[9], words[10], words[11]]);
        let flags = words[13];
        let data = words.get(usize::from(words[12] >> 4) * 4..).unwrap_or_default();
        let Some(mut one) = self.connections.remove(&(who, port)) else {
            // Nobody is there any more: said so, once for each thing they say.
            if flags & RST == 0 {
                let end = their.wrapping_add(data.len() as u32).wrapping_add(u32::from(flags & (SYN | FIN) != 0));
                self.reset(out, who, port, acknowledged, end);
            }
            return;
        };
        if flags & RST != 0 {
            if one.state != State::Leaves {
                let heard = if one.state == State::Knocks { Heard::Refused } else { Heard::Broken };
                self.replies.push(Reply {
                    began: one.began,
                    took: now - one.began,
                    heard,
                    bytes: one.http.body,
                    visit: one.visit,
                });
            }
            return;
        }
        if one.state == State::Knocks {
            if flags & (SYN | ACK) != SYN | ACK || acknowledged != one.ours {
                self.settle(who, port, one);
                return;
            }
            one.theirs = their.wrapping_add(1);
            one.unheard = acknowledged;
            one.state = State::Listens;
            one.asked = true;
            one.tries = 0;
            let question = self.question(&one);
            let from = one.ours;
            one.ours = one.ours.wrapping_add(question.len() as u32);
            self.say(out, who, port, &one, from, &question);
            one.retry = Some(now + self.ticks(FIRST_RETRY));
            self.settle(who, port, one);
            return;
        }
        if flags & ACK != 0
            && acknowledged.wrapping_sub(one.unheard) as i32 > 0
            && one.ours.wrapping_sub(acknowledged) as i32 >= 0
        {
            one.unheard = acknowledged;
            one.tries = 0;
            one.retry = (one.unheard != one.ours).then(|| now + self.ticks(FIRST_RETRY));
        }
        let mut to_say = !data.is_empty() || flags & FIN != 0;
        let mut over = false;
        let skip = one.theirs.wrapping_sub(their) as usize;
        if their.wrapping_sub(one.theirs) as i32 <= 0 && skip <= data.len() {
            let fresh = &data[skip..];
            one.theirs = one.theirs.wrapping_add(fresh.len() as u32);
            if one.state == State::Listens {
                one.http.hears(fresh);
            }
            if flags & FIN != 0 {
                one.theirs = one.theirs.wrapping_add(1);
                over = true;
            }
        }
        if one.state == State::Listens && (one.http.done() || over) {
            let heard = match one.http.status {
                Some(status) if one.http.done() || one.http.until_the_end() => Heard::Status(status),
                _ => Heard::Broken,
            };
            self.replies.push(Reply {
                began: one.began,
                took: now - one.began,
                heard,
                bytes: one.http.body,
                visit: one.visit,
            });
            self.segment(out, who, port, &one, FIN | ACK, one.ours, &[]);
            one.ours = one.ours.wrapping_add(1);
            one.state = State::Leaves;
            one.until = now + self.ticks(LINGER);
            one.retry = Some(now + self.ticks(FIRST_RETRY));
            to_say = false;
            if over {
                // They hung up first and we answered: nothing more is owed but their last word.
                one.http.over = true;
            }
        }
        if one.state == State::Leaves {
            one.http.over |= over;
            if one.http.over && one.unheard == one.ours {
                if to_say {
                    self.segment(out, who, port, &one, ACK, one.ours, &[]);
                }
                return;
            }
        }
        if to_say {
            self.segment(out, who, port, &one, ACK, one.ours, &[]);
        }
        self.settle(who, port, one);
    }

    #[expect(clippy::too_many_arguments, reason = "one segment is all of these")]
    fn segment(&self, out: &mut Out, who: u32, port: u16, one: &Connection, flags: u8, sequence: u32, words: &[u8]) {
        let heard = if flags & ACK != 0 { one.theirs } else { 0 };
        out.frame(|frame| self.write(frame, who, port, flags, sequence, heard, words));
    }

    fn reset(&self, out: &mut Out, who: u32, port: u16, sequence: u32, heard: u32) {
        out.frame(|frame| self.write(frame, who, port, RST | ACK, sequence, heard, &[]));
    }

    #[expect(clippy::too_many_arguments, reason = "one segment is all of these")]
    fn write(&self, frame: &mut Vec<u8>, who: u32, port: u16, flags: u8, sequence: u32, heard: u32, words: &[u8]) {
        let options: &[u8] = if flags & SYN != 0 { &[2, 4, 5, 130, 1, 3, 3, SCALE] } else { &[] };
        let long = 20 + options.len() + words.len();
        self.outer(frame, who, 6, long);
        let at = frame.len();
        frame.extend_from_slice(&port.to_be_bytes());
        frame.extend_from_slice(&self.place.port.to_be_bytes());
        frame.extend_from_slice(&sequence.to_be_bytes());
        frame.extend_from_slice(&heard.to_be_bytes());
        frame.push(((20 + options.len()) << 2) as u8);
        frame.push(flags);
        frame.extend_from_slice(&WINDOW.to_be_bytes());
        frame.extend_from_slice(&[0; 4]);
        frame.extend_from_slice(options);
        frame.extend_from_slice(words);
        let sum = checked(&frame[at..], self.false_header(who, 6, long));
        frame[at + 16..at + 18].copy_from_slice(&sum.to_be_bytes());
    }

    /// The headers a segment or a datagram of `long` bytes travels under.
    fn outer(&self, frame: &mut Vec<u8>, from: u32, kind: u8, long: usize) {
        frame.extend_from_slice(&self.place.card);
        frame.extend_from_slice(&self.place.gate);
        frame.extend_from_slice(&[0x08, 0x00]);
        let at = frame.len();
        frame.extend_from_slice(&[0x45, 0]);
        frame.extend_from_slice(&(20 + long as u16).to_be_bytes());
        frame.extend_from_slice(&[0, 0, 0x40, 0, 57, kind, 0, 0]);
        frame.extend_from_slice(&from.to_be_bytes());
        frame.extend_from_slice(&self.place.address.octets());
        let sum = checked(&frame[at..], 0);
        frame[at + 10..at + 12].copy_from_slice(&sum.to_be_bytes());
    }

    fn false_header(&self, from: u32, kind: u8, long: usize) -> u32 {
        let to = u32::from(self.place.address);
        (from >> 16) + (from & 0xffff) + (to >> 16) + (to & 0xffff) + u32::from(kind) + long as u32
    }

    /// Asks the probe how the copy is just now.
    pub fn ask(&mut self, out: &mut Out) {
        self.asks = self.asks.wrapping_add(1);
        let words = self.asks.to_be_bytes();
        out.frame(|frame| {
            let long = 8 + words.len();
            self.outer(frame, LISTENER, 17, long);
            let at = frame.len();
            frame.extend_from_slice(&crate::probe::PORT.to_be_bytes());
            frame.extend_from_slice(&crate::probe::PORT.to_be_bytes());
            frame.extend_from_slice(&(long as u16).to_be_bytes());
            frame.extend_from_slice(&[0, 0]);
            frame.extend_from_slice(&words);
            let sum = checked(&frame[at..], self.false_header(LISTENER, 17, long));
            frame[at + 6..at + 8].copy_from_slice(&if sum == 0 { 0xffff } else { sum }.to_be_bytes());
        });
    }
}

/// The internet's checksum (RFC 1071) of these bytes, with `more` added.
fn checked(bytes: &[u8], more: u32) -> u16 {
    let (pairs, last) = bytes.as_chunks::<2>();
    let mut sum = u64::from(more);
    for pair in pairs {
        sum += u64::from(u16::from_be_bytes(*pair));
    }
    if let [odd] = last {
        sum += u64::from(*odd) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// As much of HTTP as it takes to know when an answer is whole.
#[derive(Debug, Default)]
struct Http {
    head: Vec<u8>,
    status: Option<u16>,
    body: u64,
    length: Option<u64>,
    chunks: Option<Chunks>,
    /// The server hung up.
    over: bool,
}

#[derive(Debug, Default)]
struct Chunks {
    /// Bytes of the chunk still to come, its line end among them.
    left: u64,
    line: Vec<u8>,
    last: bool,
    done: bool,
}

impl Http {
    fn done(&self) -> bool {
        self.status.is_some()
            && match (&self.chunks, self.length) {
                (Some(chunks), _) => chunks.done,
                (None, Some(length)) => self.body >= length,
                (None, None) => false,
            }
    }

    /// Whether the answer is as long as the connection lasts.
    fn until_the_end(&self) -> bool {
        self.status.is_some() && self.chunks.is_none() && self.length.is_none()
    }

    fn hears(&mut self, bytes: &[u8]) {
        if self.status.is_some() {
            self.reads(bytes);
            return;
        }
        let had = self.head.len().saturating_sub(3);
        self.head.extend_from_slice(bytes);
        let Some(end) = self.head[had..].windows(4).position(|four| four == b"\r\n\r\n").map(|at| had + at + 4) else {
            return;
        };
        let head = std::mem::take(&mut self.head);
        let said = String::from_utf8_lossy(&head[..end]);
        let mut lines = said.split("\r\n");
        let status =
            lines.next().and_then(|line| line.split(' ').nth(1)).and_then(|status| status.parse().ok()).unwrap_or(0);
        if (100..200).contains(&status) {
            self.hears(&head[end..]);
            return;
        }
        for line in lines {
            let Some((name, value)) = line.split_once(':') else { continue };
            if name.eq_ignore_ascii_case("content-length") {
                self.length = value.trim().parse().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding") && value.to_ascii_lowercase().contains("chunked") {
                self.chunks = Some(Chunks::default());
            }
        }
        if matches!(status, 204 | 304) {
            (self.length, self.chunks) = (Some(0), None);
        }
        self.status = Some(status);
        self.reads(&head[end..]);
    }

    fn reads(&mut self, mut bytes: &[u8]) {
        let Some(chunks) = &mut self.chunks else {
            self.body += bytes.len() as u64;
            return;
        };
        while !bytes.is_empty() && !chunks.done {
            if chunks.left > 0 {
                let take = bytes.len().min(usize::try_from(chunks.left).unwrap_or(usize::MAX));
                self.body += (take as u64).min(chunks.left.saturating_sub(2));
                chunks.left -= take as u64;
                bytes = &bytes[take..];
                continue;
            }
            let Some(end) = bytes.iter().position(|byte| *byte == b'\n') else {
                chunks.line.extend_from_slice(bytes);
                return;
            };
            chunks.line.extend_from_slice(&bytes[..end]);
            bytes = &bytes[end + 1..];
            let line = String::from_utf8_lossy(&chunks.line).trim().to_owned();
            chunks.line.clear();
            if chunks.last {
                chunks.done = line.is_empty();
                continue;
            }
            let size = line.split(';').next().unwrap_or_default().trim();
            match u64::from_str_radix(size, 16) {
                Ok(0) => chunks.last = true,
                Ok(size) => chunks.left = size.saturating_add(2),
                Err(_) => chunks.done = true,
            }
        }
    }
}

#[cfg(test)]
#[path = "crowd_tests.rs"]
mod tests;
