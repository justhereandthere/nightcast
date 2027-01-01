//! What is known of a server's visitors: its access log, read once.
//!
//! The Common Log Format and the Combined one, as nginx, Apache, Caddy and
//! most servers write them:
//!
//! `203.0.113.9 - - [31/Dec/2026:18:00:03 +0000] "GET /cart HTTP/1.1" 200 5123 "-" "Mozilla/5.0"`

use std::collections::HashMap;

/// One visit of the past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Past {
    /// Unix seconds.
    pub at: i64,
    pub who: u32,
    pub page: u32,
    pub status: u16,
}

#[derive(Debug, Default)]
pub struct History {
    /// In the order they came.
    pub visits: Vec<Past>,
    pub pages: Vec<String>,
    /// How many different visitors there were.
    pub visitors: u32,
    /// Lines that were not visits as we read them.
    pub unread: u64,
    /// Visits that changed something: what they sent is not in a log, so they are not made again.
    pub sent: u64,
}

/// Reads a log in the pieces it comes in.
#[derive(Default)]
pub struct Reader {
    history: History,
    pages: HashMap<Box<[u8]>, u32>,
    visitors: HashMap<Box<[u8]>, u32>,
    /// A line whose end has not come yet.
    begun: Vec<u8>,
    /// Lines are read from the first whole one: a piece from the middle of a log begins inside one.
    skips: bool,
}

impl History {
    /// Whether this is no log as we read them: many lines, and not one that was understood.
    pub fn strange(&self) -> bool {
        self.visits.is_empty() && self.sent == 0 && self.unread > 20
    }
}

/// A part that was put away is read as it is unpacked.
impl std::io::Write for Reader {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.read(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Reader {
    /// Another part of the log follows, which is not `whole` if it may begin in the middle of a line.
    pub fn begin(&mut self, whole: bool) {
        let line = std::mem::take(&mut self.begun);
        self.line(&line);
        self.skips = !whole;
    }

    pub fn read(&mut self, mut bytes: &[u8]) {
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            let (line, rest) = (&bytes[..end], &bytes[end + 1..]);
            if self.begun.is_empty() {
                self.line(line);
            } else {
                self.begun.extend_from_slice(line);
                let line = std::mem::take(&mut self.begun);
                self.line(&line);
            }
            bytes = rest;
        }
        self.begun.extend_from_slice(bytes);
    }

    fn line(&mut self, line: &[u8]) {
        if line.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        if std::mem::take(&mut self.skips) {
            return;
        }
        let Some(visit) = visit(line) else {
            self.history.unread += 1;
            return;
        };
        if !matches!(visit.method, b"GET" | b"HEAD") {
            self.history.sent += 1;
            return;
        }
        let page = *self.pages.entry(visit.page.into()).or_insert_with(|| {
            self.history.pages.push(String::from_utf8_lossy(visit.page).into_owned());
            self.history.pages.len() as u32 - 1
        });
        let count = self.visitors.len() as u32;
        let who = *self.visitors.entry(visit.who.into()).or_insert(count);
        self.history.visits.push(Past { at: visit.at, who, page, status: visit.status });
    }

    pub fn done(mut self) -> History {
        if !self.begun.is_empty() {
            let line = std::mem::take(&mut self.begun);
            self.line(&line);
        }
        self.history.visitors = self.visitors.len() as u32;
        self.history.visits.sort_by_key(|visit| visit.at);
        self.history
    }
}

struct Line<'a> {
    who: &'a [u8],
    at: i64,
    method: &'a [u8],
    page: &'a [u8],
    status: u16,
}

fn visit(line: &[u8]) -> Option<Line<'_>> {
    let who = line.split(|byte| *byte == b' ').next().filter(|who| !who.is_empty())?;
    let open = line.iter().position(|byte| *byte == b'[')?;
    let close = open + line[open..].iter().position(|byte| *byte == b']')?;
    let at = hour(&line[open + 1..close])?;
    let rest = &line[close..];
    let quote = rest.iter().position(|byte| *byte == b'"')? + 1;
    let end = quote + rest[quote..].iter().position(|byte| *byte == b'"')?;
    let mut asked = rest[quote..end].split(|byte| *byte == b' ').filter(|part| !part.is_empty());
    let method = asked.next()?;
    let page = asked.next().filter(|page| page.starts_with(b"/") && page.is_ascii() && page.len() < 4096)?;
    let status = rest[end + 1..].split(|byte| *byte == b' ').find(|part| !part.is_empty())?;
    let status = std::str::from_utf8(status).ok()?.trim().parse().ok()?;
    Some(Line { who, at, method, page, status })
}

/// `31/Dec/2026:18:00:03 +0000`, in unix seconds.
fn hour(said: &[u8]) -> Option<i64> {
    let said = std::str::from_utf8(said).ok()?;
    let (clock, zone) = said.split_once(' ').unwrap_or((said, "+0000"));
    let mut parts = clock.split(['/', ':']);
    let day: i64 = parts.next()?.parse().ok()?;
    let month = parts.next()?;
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
        .iter()
        .position(|name| *name == month)? as i64
        + 1;
    let year: i64 = parts.next()?.parse().ok()?;
    let mut clock = [0i64; 3];
    for part in &mut clock {
        *part = parts.next()?.parse().ok()?;
    }
    let ahead: i64 = zone.trim().parse().ok()?;
    let ahead = (ahead / 100 * 60 + ahead % 100) * 60;
    Some(day_of(year, month, day) * 86400 + clock[0] * 3600 + clock[1] * 60 + clock[2] - ahead)
}

/// Days from 1 January 1970 to this one (Howard Hinnant's `days_from_civil`).
pub fn day_of(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = concat!(
        "203.0.113.9 - - [31/Dec/2026:18:00:03 +0000] \"GET /cart?x=1 HTTP/1.1\" 200 5123 \"-\" \"Mozilla/5.0\"\n",
        "in24.inetnebr.com - - [01/Aug/1995:00:00:01 -0400] \"GET /shuttle/missions/sts-68/news/sts-68-mcc-05.txt HTTP/1.0\" 200 1839\n",
        "\n",
        "203.0.113.9 - frank [31/Dec/2026:19:00:04 +0100] \"POST /buy HTTP/1.1\" 302 0\n",
        "203.0.113.9 - frank [31/Dec/2026:19:00:05 +0100] \"GET /cart?x=1 HTTP/1.1\" 500 -\n",
        "nonsense\n",
        "unicomp6.unicomp.net - - [01/Jul/1995:00:00:14 -0400] \"GET /shuttle/countdown/\" 200 3985",
    );

    #[test]
    fn a_log_is_read_in_any_pieces() {
        for size in [1, 7, 64, 10_000] {
            let mut reader = Reader::default();
            for piece in LOG.as_bytes().chunks(size) {
                reader.read(piece);
            }
            let history = reader.done();
            assert_eq!(
                history.visits.iter().map(|visit| visit.at).collect::<Vec<_>>(),
                [804_571_214, 807_249_601, 1_798_740_003, 1_798_740_005]
            );
            assert_eq!((history.unread, history.sent, history.visitors), (1, 1, 3));
            assert_eq!(history.visits[2].who, history.visits[3].who);
            assert_eq!(history.pages[history.visits[3].page as usize], "/cart?x=1");
            assert_eq!(history.visits[3].status, 500);
        }
    }

    #[test]
    fn the_middle_of_a_log_begins_at_its_first_whole_line() {
        let mut reader = Reader::default();
        reader.begin(false);
        reader.read(&LOG.as_bytes()[20..]);
        let history = reader.done();
        assert_eq!((history.visits.len(), history.unread), (3, 1));
    }

    #[test]
    fn the_parts_of_a_log_are_one_log() {
        let mut reader = Reader::default();
        reader.begin(true);
        // Its last line has no end.
        reader.read(LOG.trim_end().as_bytes());
        reader.begin(false);
        reader.read(&LOG.as_bytes()[20..]);
        let history = reader.done();
        assert_eq!((history.visits.len(), history.unread, history.visitors), (7, 2, 3));
        assert!(!history.strange());
    }

    #[test]
    fn a_log_in_another_form_is_told_from_one_that_nobody_is_in() {
        let mut reader = Reader::default();
        assert!(!History::default().strange());
        for _ in 0..30 {
            reader.read(b"{\"remote\":\"10.0.0.1\",\"uri\":\"/\",\"status\":200}\n");
        }
        assert!(reader.done().strange());
    }
}
