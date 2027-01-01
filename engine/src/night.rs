//! One night, lived by one copy: its visitors come at their hours, its own
//! clocks and timers go on as they would, and what happens to it is written
//! down until morning, or until it goes down.

use std::collections::VecDeque;
use std::os::fd::{AsFd, AsRawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;

use crate::card::{Card, LARGEST};
use crate::crowd::{Crowd, Heard, Out, Place, Plan, Reply};
use crate::lapse::{Came, Lapse, Monitor};
use crate::probe::{self, Letter, Sample};

/// How long a server has to be out of reach before it counts as down: as
/// long as it takes a watchman who looks every thirty seconds to find it so
/// twice.
const ROUNDS_MISSED: u32 = 2;
/// How long the copy has to be busy before it is asked how it is, and how often then.
const BUSY: Duration = Duration::from_millis(200);

/// Where a machine's visitors go.
#[derive(Debug, Clone)]
pub struct Door {
    /// The machine, by its id.
    pub machine: String,
    pub address: std::net::Ipv4Addr,
    pub port: u16,
}

/// What a night is asked to be.
#[derive(Clone)]
pub struct Asked {
    pub plan: Arc<Plan>,
    /// The hour it begins, in unix nanoseconds: the same for every copy.
    pub hour: i64,
    pub length: Duration,
    /// The longest it may take of our time.
    pub budget: Duration,
    pub over: Over,
    /// Whether every answer is kept.
    pub keep: bool,
}

/// When a night is over before its time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// As soon as the server is down.
    Down,
    /// As soon as somebody gets an answer: it is down when this begins.
    Back,
    /// Never: it goes on whatever happens.
    Never,
}

/// How a night ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The server is up in the morning.
    Dawn,
    /// It went down.
    Down { at: Duration, how: Fall },
    /// We could not tell: a fault of ours, never counted as either.
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fall {
    /// The machine itself ended: what it ran exited, or was killed.
    Ended,
    /// It ran on, and answered nobody.
    Silent,
    Refused,
    Broken,
    /// It answered, with an error of its own.
    Errors(u16),
}

/// A time in which nobody got an answer, and after which somebody did again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stumble {
    pub at: Duration,
    pub back: Duration,
    pub how: Fall,
}

#[derive(Debug, Clone)]
pub struct Night {
    pub end: End,
    pub samples: Vec<(Duration, Sample)>,
    pub kernel: Vec<(Duration, String)>,
    pub stumbles: Vec<Stumble>,
    /// When the first came who got an answer, if that was waited for.
    pub back: Option<Duration>,
    /// How its run came to an end, if it ever ran.
    pub came: Option<Came>,
    /// When the visitor came who waited longest for an answer, and how long.
    pub longest: (Duration, Duration),
    pub answered: u64,
    pub failed: u64,
    pub bytes: u64,
    /// How often the server tried to reach somebody outside.
    pub outward: u64,
    /// How far into the night it joined, and how far it came.
    pub joined: Duration,
    pub lived: Duration,
    pub took: Duration,
    pub waited: Duration,
    pub leaps: u64,
    /// Packets that got lost between the copy and us.
    pub lost: u64,
    /// Every answer, when they were asked to be kept.
    pub replies: Vec<Kept>,
    /// What its command wrote before it ended, if it ended: filled in by who can ask for it.
    pub last_words: Option<String>,
}

impl Night {
    /// A night in which nothing happened yet.
    pub fn new() -> Self {
        Self {
            end: End::Dawn,
            samples: Vec::new(),
            kernel: Vec::new(),
            stumbles: Vec::new(),
            back: None,
            came: None,
            longest: (Duration::ZERO, Duration::ZERO),
            answered: 0,
            failed: 0,
            bytes: 0,
            outward: 0,
            joined: Duration::ZERO,
            lived: Duration::ZERO,
            took: Duration::ZERO,
            waited: Duration::ZERO,
            leaps: 0,
            lost: 0,
            replies: Vec::new(),
            last_words: None,
        }
    }
}

/// One answer, as the check compares them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub at: Duration,
    pub visit: Option<u32>,
    pub heard: Heard,
    pub took: Duration,
    pub bytes: u64,
}

/// What is told while a night goes on.
pub enum News<'a> {
    Sample(Duration, &'a Sample),
    Kernel(Duration, &'a str),
}

/// A copy whose night has not begun.
pub struct Copy {
    lapse: Lapse,
    card: Card,
    place: Place,
    /// What its clock said when it was paused, as near as is known.
    paused: i64,
}

impl Copy {
    /// Joins a machine that is paused, and has been since that hour of its own.
    pub fn join(door: &Door, paused: i64) -> anyhow::Result<Self> {
        let monitor = Monitor::of(&door.machine)?;
        let cards = monitor.cards()?;
        let name = cards.first().context("the machine has no network card")?;
        // Listened on from before the monitor begins to count.
        let card = Card::open(name)?;
        let place = place(door, name)?;
        let lapse = monitor.join()?;
        Ok(Self { lapse, card, place, paused })
    }

    pub fn monitor(&self) -> i32 {
        self.lapse.monitor
    }

    /// How the copy is, without its living on.
    pub fn look(mut self) -> anyhow::Result<Sample> {
        self.asks()?.context("the copy does not say how it is")
    }

    /// Lives the night. `stop` ends it early, from another thread.
    pub fn live(mut self, asked: &Asked, stop: &AtomicBool, mut news: impl FnMut(News<'_>)) -> Night {
        let mut night = Night::new();
        if let Err(error) = self.lived(asked, stop, &mut night, &mut news) {
            night.end = End::Unknown(format!("{error:#}"));
        }
        night
    }

    fn lived(
        &mut self,
        asked: &Asked,
        stop: &AtomicBool,
        night: &mut Night,
        news: &mut impl FnMut(News<'_>),
    ) -> anyhow::Result<()> {
        let began = self.set_out(asked.hour)?;
        let until = began + self.lapse.ticks(asked.length);
        let mut crowd = Crowd::new(asked.plan.clone(), self.place, self.lapse.khz, began);
        crowd.join(self.lapse.now);
        night.joined = self.lapse.span(self.lapse.now.saturating_sub(began));
        let mut watch = Watch::default();
        let mut out = Out::default();
        let mut frame = vec![0u8; LARGEST];
        let mut letters = VecDeque::new();
        self.lapse.next(crowd.next().unwrap_or(u64::MAX));
        self.lapse.run(until, asked.budget)?;
        let busy = self.lapse.ticks(BUSY);
        let (mut leaps, mut since) = (0, began);
        let (mut back, mut cut) = (None, false);
        let answer = loop {
            let now = self.lapse.counter();
            crowd.due(now, &mut out);
            // A copy that is busy for long is asked how it is while it is:
            // what happens then happens within seconds.
            let made = self.lapse.leaps();
            if made != leaps {
                (leaps, since) = (made, now);
            } else if now.saturating_sub(since) > busy {
                since = now;
                crowd.ask(&mut out);
            }
            self.send(&mut out);
            self.lapse.next(crowd.next().unwrap_or(u64::MAX));
            let ahead = crowd.next().map_or(BUSY, |next| self.lapse.span(next.saturating_sub(self.lapse.counter())));
            let [heard, rung, said] =
                ready([self.card.as_fd(), self.lapse.bell(), self.lapse.socket()], ahead.min(BUSY))?;
            if rung {
                self.lapse.hush();
            }
            if heard {
                // As many as there are, each done with before the next.
                while let Some(frame) = self.card.take(&mut frame) {
                    let now = self.lapse.counter();
                    crowd.hears(frame, now, &mut out);
                    self.send(&mut out);
                    self.lapse.next(crowd.next().unwrap_or(u64::MAX));
                    self.lapse.handled(1);
                }
            }
            for letter in crowd.letters.drain(..) {
                letters.extend(probe::read(&letter));
            }
            while let Some(letter) = letters.pop_front() {
                let at = |counter: u64| self.lapse.span(counter.saturating_sub(began));
                match letter {
                    Letter::Sample(sample) => {
                        news(News::Sample(at(sample.counter), &sample));
                        night.samples.push((at(sample.counter), *sample));
                    }
                    Letter::Kernel { counter, words, .. } => {
                        news(News::Kernel(at(counter), &words));
                        night.kernel.push((at(counter), words));
                    }
                }
            }
            for reply in crowd.replies.drain(..) {
                watch.hears(&reply);
                if asked.over == Over::Back && reply.heard.good() {
                    back.get_or_insert(reply.began);
                }
                self.write_down(night, &reply, began, asked.keep);
            }
            let over = match asked.over {
                Over::Down => watch.down().is_some(),
                Over::Back => back.is_some(),
                Over::Never => false,
            };
            if !cut && (over || stop.load(Ordering::Relaxed)) {
                self.lapse.cut()?;
                cut = true;
            }
            if said {
                break self.lapse.answer()?;
            }
        };
        // What the machine said last may still be on its card.
        while let Some(frame) = self.card.take(&mut frame) {
            crowd.hears(frame, answer.now, &mut out);
        }
        for letter in crowd.letters.drain(..) {
            if let Some(Letter::Kernel { counter, words, .. }) = probe::read(&letter) {
                let at = self.lapse.span(counter.saturating_sub(began));
                news(News::Kernel(at, &words));
                night.kernel.push((at, words));
            }
        }
        if answer.came == Came::Ended {
            crowd.leave();
            for reply in crowd.replies.drain(..) {
                self.write_down(night, &reply, began, asked.keep);
            }
        }
        night.lived = self.lapse.span(answer.now.saturating_sub(began));
        night.took = answer.took;
        night.waited = answer.waited;
        night.leaps = answer.leaps;
        night.lost = self.lapse.missed() + u64::from(self.card.lost());
        night.outward = crowd.outward;
        let since = |counter: u64| self.lapse.span(counter.saturating_sub(began));
        night.stumbles = watch
            .stumbles
            .iter()
            .map(|(at, back, how)| Stumble { at: since(*at), back: since(*back), how: *how })
            .collect();
        night.back = back.map(since);
        night.came = Some(answer.came);
        night.end = match (answer.came, watch.down()) {
            (_, Some((at, how))) => End::Down { at: self.lapse.span(at.saturating_sub(began)), how },
            (Came::Ended, None) => End::Down { at: night.lived, how: Fall::Ended },
            (Came::Reached, None) => End::Dawn,
            (Came::Cut, None) => End::Unknown("it was stopped".into()),
            (Came::Spent, None) => End::Unknown(format!("it was only at {:?} when its time was up", night.lived)),
            (Came::Taken, None) => End::Unknown("the cluster took the copy back".into()),
            (Came::Failed, None) => End::Unknown(format!("its clocks could not be moved on: {}", answer.why)),
        };
        Ok(())
    }

    /// Asks the copy what its clock says, and has the counter it will show at
    /// `hour`. A copy whose probe does not answer is taken to say what it did
    /// when it was paused.
    fn set_out(&mut self, hour: i64) -> anyhow::Result<u64> {
        let from = self.lapse.now;
        let (counter, said) = self.asks()?.map_or((from, self.paused), |sample| (sample.counter, sample.hour));
        let ahead = i128::from(hour - said) * i128::from(self.lapse.khz) / 1_000_000;
        Ok((i128::from(counter) + ahead).max(0) as u64)
    }

    fn asks(&mut self) -> anyhow::Result<Option<Sample>> {
        let from = self.lapse.now;
        let mut crowd = Crowd::new(Arc::default(), self.place, self.lapse.khz, from);
        let mut out = Out::default();
        let mut frame = vec![0u8; LARGEST];
        self.lapse.next(u64::MAX);
        crowd.ask(&mut out);
        self.send(&mut out);
        self.lapse.run(from + self.lapse.ticks(Duration::from_millis(500)), Duration::from_secs(5))?;
        let mut told = None;
        let answer = loop {
            let [heard, _, said] = ready([self.card.as_fd(), self.lapse.bell(), self.lapse.socket()], BUSY)?;
            if heard {
                while let Some(frame) = self.card.take(&mut frame) {
                    crowd.hears(frame, self.lapse.counter(), &mut out);
                    self.send(&mut out);
                    self.lapse.handled(1);
                }
            }
            for letter in crowd.letters.drain(..) {
                if let (None, Some(Letter::Sample(sample))) = (&told, probe::read(&letter)) {
                    told = Some(*sample);
                    self.lapse.cut()?;
                }
            }
            if said {
                break self.lapse.answer()?;
            }
        };
        anyhow::ensure!(
            matches!(answer.came, Came::Reached | Came::Cut),
            "the copy did not get to the beginning of its night: {:?} {}",
            answer.came,
            answer.why
        );
        Ok(told)
    }

    fn send(&mut self, out: &mut Out) {
        let mut sent = 0;
        for frame in out.frames() {
            sent += u64::from(self.card.send(frame));
        }
        if sent > 0 {
            self.lapse.sent(sent);
        }
        out.clear();
    }

    fn write_down(&self, night: &mut Night, reply: &Reply, began: u64, keep: bool) {
        let at = self.lapse.span(reply.began.saturating_sub(began));
        let took = self.lapse.span(reply.took);
        if keep {
            night.replies.push(Kept { at, visit: reply.visit, heard: reply.heard, took, bytes: reply.bytes });
        }
        if reply.visit.is_none() {
            return;
        }
        if reply.heard.good() {
            night.answered += 1;
            if took > night.longest.1 {
                night.longest = (at, took);
            }
        } else {
            night.failed += 1;
        }
        night.bytes += reply.bytes;
    }
}

/// Follows whether the server is up, by the watchman's rounds, and since when
/// it is not, by everybody's.
#[derive(Default)]
pub struct Watch {
    /// The first who got nothing since somebody last got something.
    since: Option<(u64, Heard)>,
    missed: u32,
    /// From when until when nobody got an answer, before somebody did again.
    stumbles: Vec<(u64, u64, Fall)>,
}

impl Watch {
    pub fn hears(&mut self, reply: &Reply) {
        if self.down().is_some() {
            return;
        }
        if reply.heard.good() {
            // An answer that was long on its way says nothing of who knocked after it was asked for.
            match self.since {
                Some((since, _)) if reply.began < since => {}
                Some((since, heard)) => {
                    // An error is an answer too: one page that fails is not the server, unless its watchman has none either.
                    if self.missed > 0 || !matches!(heard, Heard::Status(_)) {
                        self.stumbles.push((since, reply.began, fall(heard)));
                    }
                    self.since = None;
                    self.missed = 0;
                }
                None => {}
            }
            return;
        }
        let since = self.since.get_or_insert((reply.began, reply.heard));
        if reply.began < since.0 {
            *since = (reply.began, reply.heard);
        }
        self.missed += u32::from(reply.visit.is_none());
    }

    /// Since when nobody has got an answer, be it for a moment or for good.
    pub fn since(&self) -> Option<u64> {
        Some(self.since?.0)
    }

    fn down(&self) -> Option<(u64, Fall)> {
        let (since, heard) = self.since?;
        (self.missed >= ROUNDS_MISSED).then_some((since, fall(heard)))
    }
}

fn fall(heard: Heard) -> Fall {
    match heard {
        Heard::Refused => Fall::Refused,
        Heard::Broken => Fall::Broken,
        Heard::Silence => Fall::Silent,
        Heard::Status(status) => Fall::Errors(status),
    }
}

/// Where the packets of a machine's visitors go: virtax makes the address of
/// its card from the one it has on the network.
fn place(door: &Door, card: &str) -> anyhow::Result<Place> {
    let [a, b, c, d] = door.address.octets();
    Ok(Place { card: [2, 0, a, b, c, d], gate: hardware(card)?, address: door.address, port: door.port })
}

fn hardware(card: &str) -> anyhow::Result<[u8; 6]> {
    let said = std::fs::read_to_string(format!("/sys/class/net/{card}/address"))
        .with_context(|| format!("there is no card {card}"))?;
    let mut address = [0; 6];
    for (byte, digits) in address.iter_mut().zip(said.trim().split(':')) {
        *byte = u8::from_str_radix(digits, 16).context("a card with no hardware address")?;
    }
    Ok(address)
}

/// Waits until one of these has something, or for `most`.
pub fn ready<const N: usize>(files: [std::os::fd::BorrowedFd<'_>; N], most: Duration) -> std::io::Result<[bool; N]> {
    let mut asked = files.map(|file| libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 });
    let most = libc::timespec { tv_sec: most.as_secs() as i64, tv_nsec: i64::from(most.subsec_nanos()) };
    // SAFETY: the descriptors and the time are live for the call; no signals are named.
    let came = unsafe { libc::ppoll(asked.as_mut_ptr(), N as libc::nfds_t, &raw const most, std::ptr::null()) };
    if came < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
        return Ok([false; N]);
    }
    Ok(asked.map(|one| one.revents != 0))
}

/// Visits a machine that runs, at its own pace: `plan` begins at `began`, in
/// unix nanoseconds, and is followed until `until`, `stop`, or the end of the
/// machine's card.
pub fn stroll(
    door: &Door,
    plan: &Arc<Plan>,
    began: i64,
    until: i64,
    stop: &AtomicBool,
    mut heard: impl FnMut(&Reply),
) -> anyhow::Result<()> {
    const MILLISECOND: u64 = 1_000_000;
    const SECOND: u64 = 1000 * MILLISECOND;
    let now = || crate::now() as u64;
    let monitor = Monitor::of(&door.machine)?;
    let name = monitor.cards()?.into_iter().next().context("the machine has no network card")?;
    let card = Card::open(&name)?;
    let there = std::path::PathBuf::from(format!("/sys/class/net/{name}"));
    let mut crowd = Crowd::new(plan.clone(), place(door, &name)?, MILLISECOND, began as u64);
    let mut out = Out::default();
    let mut frame = vec![0u8; LARGEST];
    let mut looked = now();
    while crate::now() < until && !stop.load(Ordering::Relaxed) {
        crowd.due(now(), &mut out);
        for frame in out.frames() {
            card.send(frame);
        }
        out.clear();
        if now().saturating_sub(looked) > SECOND {
            looked = now();
            anyhow::ensure!(there.exists(), "the machine's card is gone");
        }
        let ahead = crowd.next().map_or(SECOND, |next| next.saturating_sub(now())).min(SECOND);
        ready([card.as_fd()], Duration::from_nanos(ahead))?;
        while let Some(frame) = card.take(&mut frame) {
            crowd.hears(frame, now(), &mut out);
        }
        crowd.replies.drain(..).for_each(|reply| heard(&reply));
        crowd.letters.clear();
    }
    Ok(())
}

/// Has every thread of a process stand back for the host's own work: a copy
/// takes only what the real machines leave. And should the host run out of
/// memory all the same, its kernel is to end a copy, and never one of those.
pub fn stand_back(process: i32) {
    let _ = std::fs::write(format!("/proc/{process}/oom_score_adj"), "1000");
    let Ok(threads) = std::fs::read_dir(format!("/proc/{process}/task")) else { return };
    for thread in threads.flatten() {
        if let Some(id) = thread.file_name().to_str().and_then(|name| name.parse::<libc::id_t>().ok()) {
            // SAFETY: names no memory; a thread that ended meanwhile is not found, and that is all.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, id, 10) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(began: u64, heard: Heard, visit: Option<u32>) -> Reply {
        Reply { visit, began, took: 1, heard, bytes: 0 }
    }

    #[test]
    fn two_rounds_missed_are_a_fall_and_it_began_with_the_first_who_got_nothing() {
        let mut watch = Watch::default();
        watch.hears(&reply(10, Heard::Status(200), Some(0)));
        watch.hears(&reply(20, Heard::Refused, Some(1)));
        watch.hears(&reply(30, Heard::Refused, None));
        assert_eq!(watch.down(), None);
        // Asked before the fall, answered after it: it says nothing.
        watch.hears(&reply(19, Heard::Status(200), Some(2)));
        watch.hears(&reply(60, Heard::Silence, None));
        assert_eq!(watch.down(), Some((20, Fall::Refused)));
        watch.hears(&reply(90, Heard::Status(200), None));
        assert_eq!((watch.down(), watch.stumbles.len()), (Some((20, Fall::Refused)), 0));
    }

    #[test]
    fn a_page_that_fails_is_not_the_server() {
        let mut watch = Watch::default();
        watch.hears(&reply(20, Heard::Status(500), Some(1)));
        watch.hears(&reply(25, Heard::Status(200), Some(2)));
        assert_eq!(watch.stumbles.len(), 0);
        // Its watchman had an error too, so it was all of it.
        watch.hears(&reply(28, Heard::Status(500), Some(3)));
        watch.hears(&reply(30, Heard::Status(500), None));
        watch.hears(&reply(60, Heard::Status(200), None));
        assert_eq!(watch.stumbles[..], [(28, 60, Fall::Errors(500))]);
    }

    #[test]
    fn what_gets_up_again_has_stumbled() {
        let mut watch = Watch::default();
        watch.hears(&reply(20, Heard::Broken, Some(1)));
        watch.hears(&reply(25, Heard::Refused, Some(2)));
        watch.hears(&reply(30, Heard::Status(404), None));
        assert_eq!((watch.down(), &watch.stumbles[..]), (None, &[(20, 30, Fall::Broken)][..]));
        watch.hears(&reply(60, Heard::Status(503), None));
        watch.hears(&reply(90, Heard::Status(503), None));
        assert_eq!(watch.down(), Some((60, Fall::Errors(503))));
    }
}
