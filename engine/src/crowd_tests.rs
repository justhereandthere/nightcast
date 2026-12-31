use super::*;
use crate::chance::Chance;

const KHZ: u64 = 1_000_000;
const SECOND: u64 = KHZ * 1000;

/// A server on the other side of the card, as small as one can be.
struct Guest {
    /// What each new connection is answered with, in these pieces.
    pieces: Vec<Vec<u8>>,
    /// Whether it hangs up when it has answered.
    hangs_up: bool,
    refuses: bool,
    /// How many of the frames that reach it are lost first.
    loses: usize,
    /// What bends the frames that it sends out of shape.
    bends: Option<Chance>,
    heard: HashMap<(u32, u16), (u32, u32, Vec<u8>)>,
    asked: Vec<String>,
}

impl Guest {
    fn new(pieces: &[&str]) -> Self {
        Self {
            pieces: pieces.iter().map(|piece| piece.as_bytes().to_vec()).collect(),
            hangs_up: true,
            refuses: false,
            loses: 0,
            bends: None,
            heard: HashMap::new(),
            asked: Vec::new(),
        }
    }

    fn frame(to: u32, port: u16, flags: u8, sequence: u32, heard: u32, words: &[u8]) -> Vec<u8> {
        let mut frame = vec![2, 0, 10, 64, 0, 1, 2, 0, 10, 64, 0, 2, 8, 0];
        frame.extend_from_slice(&[0x45, 0]);
        frame.extend_from_slice(&(40 + words.len() as u16).to_be_bytes());
        frame.extend_from_slice(&[0, 0, 0x40, 0, 64, 6, 0, 0, 10, 64, 0, 2]);
        frame.extend_from_slice(&to.to_be_bytes());
        frame.extend_from_slice(&80u16.to_be_bytes());
        frame.extend_from_slice(&port.to_be_bytes());
        frame.extend_from_slice(&sequence.to_be_bytes());
        frame.extend_from_slice(&heard.to_be_bytes());
        frame.extend_from_slice(&[5 << 4, flags, 0xff, 0xff, 0, 0, 0, 0]);
        frame.extend_from_slice(words);
        frame
    }

    /// Every other frame arrives as it was. The rest have bytes changed, or an
    /// end cut off, or go to where the probe's datagrams go.
    fn bent(&mut self, mut frame: Vec<u8>) -> Vec<u8> {
        let Some(chance) = &mut self.bends else { return frame };
        if chance.below(2) == 0 {
            return frame;
        }
        for _ in 0..chance.below(4) {
            let at = 12 + chance.below(frame.len() - 12);
            frame[at] = chance.any() as u8;
        }
        if chance.below(4) == 0 {
            frame[23] = 17;
            frame[30..34].copy_from_slice(&LISTENER.to_be_bytes());
        }
        if chance.below(4) == 0 {
            frame.truncate(chance.below(frame.len()));
        }
        frame
    }

    fn hears(&mut self, frame: &[u8]) -> Vec<Vec<u8>> {
        if self.loses > 0 {
            self.loses -= 1;
            return Vec::new();
        }
        assert_eq!(frame[..6], [2, 0, 10, 64, 0, 2], "to the machine's card");
        assert_eq!(checked(&frame[14..34], 0), 0, "the packet's checksum");
        let from = u32::from_be_bytes(frame[26..30].try_into().unwrap());
        let words = &frame[34..];
        let to = u32::from_be_bytes([10, 64, 0, 2]);
        let false_header = (from >> 16) + (from & 0xffff) + (to >> 16) + (to & 0xffff) + 6 + words.len() as u32;
        assert_eq!(checked(words, false_header), 0, "the segment's checksum");
        let port = u16::from_be_bytes([words[0], words[1]]);
        let sequence = u32::from_be_bytes(words[4..8].try_into().unwrap());
        let flags = words[13];
        let data = &words[usize::from(words[12] >> 4) * 4..];
        if self.refuses {
            return vec![Self::frame(from, port, RST | ACK, 0, sequence.wrapping_add(1), &[])];
        }
        if flags & RST != 0 {
            self.heard.remove(&(from, port));
            return Vec::new();
        }
        if flags & SYN != 0 {
            self.heard.insert((from, port), (sequence.wrapping_add(1), 701, Vec::new()));
            return vec![Self::frame(from, port, SYN | ACK, 700, sequence.wrapping_add(1), &[])];
        }
        let Some((theirs, ours, asked)) = self.heard.get_mut(&(from, port)) else { return Vec::new() };
        if sequence != *theirs {
            return vec![Self::frame(from, port, ACK, *ours, *theirs, &[])];
        }
        *theirs = theirs.wrapping_add(data.len() as u32 + u32::from(flags & FIN != 0));
        asked.extend_from_slice(data);
        let mut said = Vec::new();
        if !data.is_empty() && asked.ends_with(b"\r\n\r\n") {
            self.asked.push(String::from_utf8(std::mem::take(asked)).unwrap());
            let last = self.pieces.len();
            for (at, piece) in self.pieces.iter().enumerate() {
                let end = if self.hangs_up && at + 1 == last { FIN } else { 0 };
                said.push(Self::frame(from, port, PSH | ACK | end, *ours, *theirs, piece));
                *ours = ours.wrapping_add(piece.len() as u32 + u32::from(end != 0));
            }
        } else if flags & FIN != 0 {
            said.push(Self::frame(from, port, ACK, *ours, *theirs, &[]));
            if !self.hangs_up {
                said.push(Self::frame(from, port, FIN | ACK, *ours, *theirs, &[]));
                *ours = ours.wrapping_add(1);
            }
        }
        said
    }
}

fn crowd(visits: &[(u32, u32)], check: &str) -> Crowd {
    let plan = Plan {
        visits: visits.iter().map(|(at, who)| Visit { at: *at, who: *who, page: 0 }).collect(),
        pages: Arc::new(vec!["/a?b=c".into()]),
        check: check.into(),
        host: "shop".into(),
    };
    let place = Place {
        card: [2, 0, 10, 64, 0, 2],
        gate: [2, 0, 10, 64, 0, 1],
        address: Ipv4Addr::new(10, 64, 0, 2),
        port: 80,
    };
    Crowd::new(Arc::new(plan), place, KHZ, 5 * SECOND)
}

/// Lives until `until` seconds: every answer takes a millisecond.
fn live(crowd: &mut Crowd, guest: &mut Guest, until: u64) -> usize {
    let mut now = 5 * SECOND;
    let mut frames = 0;
    let mut out = Out::default();
    while let Some(next) = crowd.next() {
        now = now.max(next);
        if now > (5 + until) * SECOND {
            break;
        }
        crowd.due(now, &mut out);
        let mut going: Vec<Vec<u8>> = out.frames().map(<[u8]>::to_vec).collect();
        out.clear();
        while !going.is_empty() {
            frames += going.len();
            now += KHZ;
            let answers: Vec<_> = going.drain(..).flat_map(|frame| guest.hears(&frame)).collect();
            for answer in answers {
                crowd.hears(&guest.bent(answer), now, &mut out);
            }
            going = out.frames().map(<[u8]>::to_vec).collect();
            out.clear();
        }
    }
    frames
}

const WHOLE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";

#[test]
fn a_visitor_is_answered_and_leaves() {
    let mut crowd = crowd(&[(1000, 3)], "");
    let mut guest = Guest::new(&[WHOLE]);
    let frames = live(&mut crowd, &mut guest, 60);
    assert_eq!(crowd.replies.len(), 1);
    let reply = crowd.replies[0];
    assert_eq!((reply.heard, reply.bytes, reply.visit), (Heard::Status(200), 5, Some(0)));
    assert_eq!(reply.began, 6 * SECOND);
    assert_eq!(reply.took, 2 * KHZ);
    assert_eq!(crowd.here(), 0, "nobody lingers");
    assert_eq!(frames, 3, "a knock, a question, and the last word");
    assert!(guest.asked[0].starts_with("GET /a?b=c HTTP/1.1\r\nHost: shop\r\n"), "{}", guest.asked[0]);
    assert!(guest.asked[0].contains("X-Forwarded-For: 198.18.1.3\r\n"));
}

#[test]
fn an_answer_in_pieces_is_read_to_its_end() {
    for pieces in [
        &["HTTP/1.1 200 OK\r\nContent-", "Length: 10\r\n\r", "\nhello", "world"][..],
        &["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel", "lo\r\n5;x=y\r\nworld\r", "\n0\r\n\r\n"][..],
        &["HTTP/1.0 200 OK\r\n\r\nhello", "world"][..],
        &["HTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhelloworld"][..],
    ] {
        let mut crowd = crowd(&[(0, 1)], "");
        live(&mut crowd, &mut Guest::new(pieces), 60);
        assert_eq!(crowd.replies.len(), 1, "{pieces:?}");
        assert_eq!((crowd.replies[0].heard, crowd.replies[0].bytes), (Heard::Status(200), 10), "{pieces:?}");
        assert_eq!(crowd.here(), 0, "{pieces:?}");
    }
}

#[test]
fn half_an_answer_is_none() {
    let mut crowd = crowd(&[(0, 1)], "");
    live(&mut crowd, &mut Guest::new(&["HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello"]), 60);
    assert_eq!(crowd.replies[0].heard, Heard::Broken);
}

#[test]
fn a_server_that_does_not_hang_up_is_left() {
    let mut crowd = crowd(&[(0, 1)], "");
    let mut guest = Guest::new(&[WHOLE]);
    guest.hangs_up = false;
    live(&mut crowd, &mut guest, 60);
    assert_eq!(crowd.replies[0].heard, Heard::Status(200));
    assert_eq!(crowd.here(), 0);
}

#[test]
fn what_is_lost_is_said_again() {
    for loses in 1..=3 {
        let mut crowd = crowd(&[(0, 1)], "");
        let mut guest = Guest::new(&[WHOLE]);
        guest.loses = loses;
        live(&mut crowd, &mut guest, 60);
        assert_eq!(crowd.replies.len(), 1);
        assert_eq!(crowd.replies[0].heard, Heard::Status(200), "after {loses} lost");
        assert!(crowd.replies[0].took >= SECOND);
        assert_eq!(crowd.here(), 0);
    }
}

#[test]
fn whatever_a_server_says_every_visit_comes_to_an_end() {
    let visits: Vec<_> = (0..5000).map(|who| (who * 50, who)).collect();
    for answer in [
        &[WHOLE][..],
        &["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel", "lo\r\n0\r\n\r\n"][..],
        &["HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n", "ffffffffffffffff\r\nhello"][..],
    ] {
        let mut crowd = crowd(&visits, "");
        let mut guest = Guest::new(answer);
        guest.bends = Some(Chance::new(7));
        live(&mut crowd, &mut guest, 400);
        let mut came: Vec<_> = crowd.replies.iter().filter_map(|reply| reply.visit).collect();
        came.sort_unstable();
        assert!(came.iter().copied().eq(0..5000), "{} of 5000 came to an end", came.len());
        assert_eq!(crowd.here(), 0);
    }
}

#[test]
fn a_closed_door_and_a_silent_house() {
    let mut turned_away = crowd(&[(0, 1)], "");
    let mut guest = Guest::new(&[WHOLE]);
    guest.refuses = true;
    live(&mut turned_away, &mut guest, 60);
    assert_eq!(turned_away.replies[0].heard, Heard::Refused);

    let mut ignored = crowd(&[(0, 1)], "");
    let mut guest = Guest::new(&[WHOLE]);
    guest.loses = usize::MAX;
    live(&mut ignored, &mut guest, 60);
    assert_eq!(ignored.replies[0].heard, Heard::Silence);
    assert_eq!(ignored.replies[0].took, 20 * SECOND);
    assert_eq!(ignored.here(), 0);
}

#[test]
fn the_watchman_makes_his_rounds() {
    let mut crowd = crowd(&[(10_000, 1), (10_000, 2), (200_000, 1)], "/");
    let mut guest = Guest::new(&[WHOLE]);
    live(&mut crowd, &mut guest, 299);
    let rounds = crowd.replies.iter().filter(|reply| reply.visit.is_none()).count();
    assert_eq!(rounds, 10);
    assert_eq!(crowd.replies.len(), 13);
    assert!(crowd.replies.iter().all(|reply| reply.heard == Heard::Status(200)));
}

#[test]
fn who_joins_late_finds_the_night_where_it_is() {
    let mut crowd = crowd(&[(10_000, 1), (50_000, 2), (200_000, 1)], "/");
    crowd.join((5 + 95) * SECOND);
    let mut guest = Guest::new(&[WHOLE]);
    live(&mut crowd, &mut guest, 299);
    // The rounds at 95, 125 and so on, and only the last of the visitors.
    let visits: Vec<_> = crowd.replies.iter().filter_map(|reply| reply.visit).collect();
    assert_eq!((visits, crowd.replies.len()), (vec![2], 8));
    assert!(crowd.replies.iter().all(|reply| reply.began >= 100 * SECOND));
}

#[test]
fn a_gate_is_asked_for_and_said() {
    let mut crowd = crowd(&[], "");
    let mut out = Out::default();
    let mut asked = vec![0xff; 6];
    asked.extend_from_slice(&[
        2, 0, 10, 64, 0, 2, 8, 6, 0, 1, 8, 0, 6, 4, 0, 1, 2, 0, 10, 64, 0, 2, 10, 64, 0, 2, 0, 0, 0, 0, 0, 0, 10, 64,
        0, 1,
    ]);
    crowd.hears(&asked, 0, &mut out);
    let said: Vec<_> = out.frames().collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0][20..42], [0, 2, 2, 0, 10, 64, 0, 1, 10, 64, 0, 1, 2, 0, 10, 64, 0, 2, 10, 64, 0, 2]);
}

#[test]
fn a_stranger_is_told_nobody_is_here() {
    let mut crowd = crowd(&[], "");
    let mut out = Out::default();
    crowd.hears(&Guest::frame(VISITORS + 9, 4000, FIN | ACK, 50, 60, b"x"), 0, &mut out);
    let said: Vec<_> = out.frames().collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0][47], RST | ACK);
    assert_eq!(u32::from_be_bytes(said[0][38..42].try_into().unwrap()), 60);
    assert_eq!(u32::from_be_bytes(said[0][42..46].try_into().unwrap()), 52);
}
