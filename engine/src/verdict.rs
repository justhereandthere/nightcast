//! What a set of nights says: how likely the server is to go down, when, of
//! what, and what the nights it goes down in have in common beforehand.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::night::{Fall, Night};
use crate::probe::Sample;

/// What a server went down of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Cause {
    /// It ran out of memory: the kernel killed this process, or everything
    /// stood still looking for some.
    Memory {
        process: String,
        killed: bool,
    },
    Disk {
        at: String,
    },
    /// This process had as many files and connections open as it may.
    Files {
        process: String,
    },
    /// What it ran came to its end by itself.
    Exited,
    /// It ran on and did not answer.
    Silent,
    /// It ran on and refused or broke off every connection.
    Refused,
    Errors {
        status: u16,
    },
}

impl Cause {
    /// Whether it is the same to whoever has to mend it: killed for memory or
    /// standing still for want of it, for one.
    pub fn like(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Memory { .. }, Self::Memory { .. })) || self == other
    }
}

/// How much a program held before it grew until there was no more to have,
/// how much it came to, and how long that took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Growth {
    pub process: String,
    /// MiB.
    pub from: u64,
    pub to: u64,
    /// Seconds after the night began at which it began to grow, and how many it grew for.
    pub at: f64,
    pub over: f64,
}

/// A process the kernel put an end to for the memory it held.
struct Killed<'a> {
    at: Duration,
    id: u32,
    name: &'a str,
    /// MiB it held then.
    held: u64,
}

/// How long before nobody got an answer something may have happened that is the reason.
const BEFORE: Duration = Duration::from_secs(300);

/// "Out of memory: Killed process 1 (node) total-vm:1914328kB, anon-rss:433592kB, file-rss:88kB, …"
fn killed(night: &Night, from: Duration, until: Duration) -> Option<Killed<'_>> {
    kernel(night, from, until).find_map(|(at, words)| {
        let after = words.split_once("Killed process ")?.1;
        let (id, after) = after.split_once(" (")?;
        let (name, after) = after.split_once(')')?;
        let held =
            after.split("-rss:").skip(1).filter_map(|kib| kib.split_once("kB")?.0.parse::<u64>().ok()).sum::<u64>()
                >> 10;
        Some(Killed { at: *at, id: id.parse().ok()?, name, held })
    })
}

/// What the kernel said around a time without answers, the last first.
fn kernel(night: &Night, from: Duration, until: Duration) -> impl Iterator<Item = &(Duration, String)> {
    let first = from.saturating_sub(BEFORE);
    night.kernel.iter().rev().filter(move |(at, _)| (first..=until).contains(at))
}

/// The line in which the kernel says what is wrong, if there is one: its
/// reports are long, and most lines of them say nothing by themselves.
pub fn complaint(night: &Night, from: Duration, until: Duration) -> Option<&str> {
    const TELLS: [&str; 10] = [
        "Killed process",
        "Kernel panic",
        "segfault at",
        "traps: ",
        "EXT4-fs error",
        "I/O error",
        "soft lockup",
        "blocked for more than",
        "table full",
        "SYN flooding",
    ];
    TELLS.iter().find_map(|tells| Some(kernel(night, from, until).find(|(_, words)| words.contains(tells))?.1.as_str()))
}

/// What a process was started as, by the samples in which it was the largest.
fn named(night: &Night, id: u32) -> Option<&str> {
    night
        .samples
        .iter()
        .rev()
        .find(|(_, sample)| sample.whole && sample.largest_id == id)
        .map(|(_, sample)| sample.largest.as_str())
}

/// The process that was killed, by the number it has where the server runs:
/// the kernel may count processes otherwise than a server that is in a
/// container. It kills the largest, so it is the one that was before.
fn which(night: &Night, killed: &Killed<'_>) -> Option<u32> {
    let before =
        night.samples.iter().rev().find(|(when, sample)| sample.whole && *when <= killed.at).map(|(_, sample)| sample);
    match before {
        Some(sample) if sample.largest_memory >> 10 <= killed.held => Some(sample.largest_id),
        _ => named(night, killed.id).map(|_| killed.id),
    }
}

/// How the program a night's server ran out of memory with came to hold so
/// much, when nobody got an answer from `from` until `until`. Nothing, when
/// none of them grew by what would explain it.
pub fn growth(night: &Night, from: Duration, until: Duration) -> Option<Growth> {
    let looks = || night.samples.iter().filter(|(when, sample)| sample.whole && *when <= until);
    let killed = killed(night, from, until);
    let id = match &killed {
        Some(killed) => which(night, killed)?,
        None => looks().next_back()?.1.largest_id,
    };
    let mut held: Vec<(f64, u64)> = looks()
        .filter(|(_, sample)| sample.largest_id == id)
        .map(|(when, sample)| (when.as_secs_f64(), sample.largest_memory >> 10))
        .collect();
    let process = named(night, id)?.to_owned();
    if let Some(killed) = &killed {
        held.retain(|(when, _)| *when < killed.at.as_secs_f64());
        held.push((killed.at.as_secs_f64(), killed.held));
    }
    let top = (0..held.len()).max_by_key(|at| held[*at].1)?;
    let all = held[top].1 - held[..=top].iter().map(|(_, held)| *held).min()?;
    let whole = night.samples.iter().map(|(_, sample)| sample.memory >> 10).max()?;
    if all * 20 < whole {
        return None;
    }
    // The shortest stretch in which it grew by a quarter of that, and from where it began to climb like it:
    // what it took bit by bit all day is not what it went down of.
    let mut from = (0..top).rev().find(|from| (held[top].1.saturating_sub(held[*from].1)) * 4 >= all)?;
    let pace = |a: usize, b: usize| (held[b].1 as f64 - held[a].1 as f64) / (held[b].0 - held[a].0).max(0.001);
    let steep = pace(from, top);
    while from > 0 && pace(from - 1, from) * 5.0 > steep {
        from -= 1;
    }
    let began = began(night, held[from], held[from + 1]);
    Some(Growth { process, from: held[from].1, to: held[top].1, at: began, over: held[top].0 - began })
}

/// When a process began to grow that held so much at one look and so much at
/// the next. There may be minutes between two looks at the processes, but
/// what the server has left is asked far more often: it was still about as
/// much just before.
fn began(night: &Night, (one, held): (f64, u64), (next, then): (f64, u64)) -> f64 {
    let grew = then.saturating_sub(held);
    let between = || {
        night
            .samples
            .iter()
            .map(|(when, sample)| (when.as_secs_f64(), sample.memory_available >> 10))
            .filter(|(when, _)| (one..next).contains(when))
    };
    let Some((_, had)) = between().next() else { return one };
    between().rfind(|(_, left)| left + grew / 5 >= had).map_or(one, |(when, _)| when)
}

/// Of what nobody got an answer in a night from `from` until `until`, in this way.
pub fn cause(night: &Night, from: Duration, until: Duration, how: Fall) -> Cause {
    if let Some(killed) = killed(night, from, until) {
        let process = which(night, &killed).and_then(|id| named(night, id)).unwrap_or(killed.name);
        return Cause::Memory { process: process.to_owned(), killed: true };
    }
    // What it said of itself meanwhile, the last first, or else the last it said before.
    let before = || night.samples.iter().rev().filter(|(when, _)| *when <= until);
    let last = before().next().or(night.samples.last());
    let meanwhile = || before().take_while(|(when, _)| *when >= from).chain(last).map(|(_, sample)| sample);
    let whole = before().find(|(_, sample)| sample.whole);
    let full = |sample: &&Sample| {
        sample.disk > 0
            && (sample.disk_free * 1000 < sample.disk || sample.inodes > 0 && sample.inodes_free * 1000 < sample.inodes)
    };
    if let Some(sample) = meanwhile().find(full) {
        return Cause::Disk { at: sample.disk_at.clone() };
    }
    let without = |sample: &Sample| sample.memory > 0 && sample.memory_available * 100 < sample.memory * 4;
    if how != Fall::Ended && meanwhile().any(without) {
        let process = whole.map(|(_, sample)| sample.largest.clone()).unwrap_or_default();
        return Cause::Memory { process, killed: false };
    }
    if let Some((_, sample)) = whole
        && sample.files_most > 0
        && u64::from(sample.files) * 100 >= u64::from(sample.files_most) * 97
    {
        return Cause::Files { process: sample.fullest.clone() };
    }
    match how {
        Fall::Ended => Cause::Exited,
        Fall::Silent => Cause::Silent,
        Fall::Refused | Fall::Broken => Cause::Refused,
        Fall::Errors(status) => Cause::Errors { status },
    }
}

/// How likely, with how sure one can be from so few nights.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Odds {
    pub down: usize,
    pub of: usize,
    /// Between these, 9 times in 10 (Wilson's interval).
    pub low: f64,
    pub high: f64,
}

impl Default for Odds {
    fn default() -> Self {
        Self::of(0, 0)
    }
}

impl Odds {
    pub fn of(down: usize, of: usize) -> Self {
        if of == 0 {
            return Self { down, of, low: 0.0, high: 1.0 };
        }
        let z = 1.645;
        let (n, p) = (of as f64, down as f64 / of as f64);
        let middle = (p + z * z / (2.0 * n)) / (1.0 + z * z / n);
        let half = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt() / (1.0 + z * z / n);
        Self { down, of, low: (middle - half).max(0.0), high: (middle + half).min(1.0) }
    }

    pub fn chance(self) -> f64 {
        if self.of == 0 { 0.0 } else { self.down as f64 / self.of as f64 }
    }
}

/// When they went down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct When {
    /// Seconds after the night began: the middle one, and between which nine of ten fell.
    pub middle: u64,
    pub first: u64,
    pub last: u64,
}

pub fn when(falls: &[Duration]) -> Option<When> {
    let mut falls: Vec<u64> = falls.iter().map(Duration::as_secs).collect();
    falls.sort_unstable();
    let last = falls.len().checked_sub(1)?;
    let at = |part: f64| falls[(last as f64 * part).round() as usize];
    Some(When { middle: at(0.5), first: at(0.05), last: at(0.95) })
}

/// What tells, some time before, the nights it goes down in from the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tipping {
    pub what: Measure,
    /// Seconds after the night began at which it is told.
    pub at: u64,
    /// The amount that parts them best. MiB, or files.
    pub needs: u64,
    /// Of the nights that had at least so much, how many it went down in, and how many there were.
    pub above: (usize, usize),
    /// And of those that had less.
    pub below: (usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Measure {
    Memory,
    Disk,
    Files,
}

impl Measure {
    /// How much of it a copy had left.
    pub fn left(self, sample: &Sample) -> Option<u64> {
        match self {
            Self::Memory => Some(sample.memory_available / 1024),
            Self::Disk => (sample.disk > 0).then_some(sample.disk_free / 1024),
            Self::Files => (sample.whole && sample.files_most > 0)
                .then(|| u64::from(sample.files_most.saturating_sub(sample.files))),
        }
    }

    /// Which of them a server goes down of, if of one.
    pub fn of(cause: &Cause) -> Option<Self> {
        match cause {
            Cause::Memory { .. } => Some(Self::Memory),
            Cause::Disk { .. } => Some(Self::Disk),
            Cause::Files { .. } => Some(Self::Files),
            _ => None,
        }
    }
}

/// How much of a measure a night had left at a moment, by its last sample before it.
pub fn left(night: &[(Duration, Sample)], at: Duration, what: Measure) -> Option<u64> {
    night.iter().rev().filter(|(when, _)| *when <= at).find_map(|(_, sample)| what.left(sample))
}

/// What is left of a night to compare it with others by.
#[derive(Default)]
pub struct Course {
    pub samples: Vec<(Duration, Sample)>,
    /// When it went down, if it did.
    pub fell: Option<Duration>,
}

/// Looks for the amount that parts the nights that fell from those that did
/// not, a minute before the first of most of them fell.
pub fn tipping(nights: &[Course], what: Measure) -> Option<Tipping> {
    let falls: Vec<Duration> = nights.iter().filter_map(|night| night.fell).collect();
    if falls.is_empty() || falls.len() == nights.len() {
        return None;
    }
    let first = Duration::from_secs(when(&falls)?.first);
    let at = first.saturating_sub(Duration::from_secs(60));
    let had: Vec<(u64, bool)> = nights
        .iter()
        .filter(|night| night.fell.is_none_or(|fell| fell > at))
        .filter_map(|night| Some((left(&night.samples, at, what)?, night.fell.is_some())))
        .collect();
    // Of the nights with at least so much and of those with less: how many fell, and how many there were.
    let parted = |needs: u64| {
        let side = |above: bool| {
            let nights = had.iter().filter(move |(had, _)| (*had >= needs) == above);
            (nights.clone().filter(|(_, fell)| *fell).count(), nights.count())
        };
        (side(true), side(false))
    };
    let right = |needs: u64| {
        let (above, below) = parted(needs);
        above.1 - above.0 + below.0
    };
    let mut amounts: Vec<u64> = had.iter().map(|(had, _)| *had).collect();
    amounts.sort_unstable();
    amounts.dedup();
    // Halfway between two that were seen is as good a guess as there is.
    let (count, needs) = amounts
        .windows(2)
        .map(|two| (two[0] + two[1]).div_ceil(2))
        .map(|needs| (right(needs), needs))
        .max_by_key(|(count, _)| *count)?;
    let usual = had.iter().filter(|(_, fell)| *fell).count();
    let usual = usual.max(had.len() - usual);
    let (above, below) = parted(needs);
    // Only worth saying when it tells clearly more than a guess would.
    let tells = count * 6 >= had.len() * 5 && (count == had.len() || count > usual + 1);
    tells.then_some(Tipping { what, at: at.as_secs(), needs, above, below })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn few_nights_leave_much_open() {
        let odds = Odds::of(11, 27);
        assert!((odds.chance() - 0.407).abs() < 0.001);
        assert!((odds.low - 0.267).abs() < 0.005 && (odds.high - 0.565).abs() < 0.005, "{odds:?}");
        let none = Odds::of(0, 20);
        assert!(none.low == 0.0 && (none.high - 0.119).abs() < 0.005, "{none:?}");
        assert!(Odds::of(20, 20).high == 1.0 && Odds::of(0, 0).high == 1.0);
    }

    #[test]
    fn what_they_had_left_tells_them_apart() {
        let sample = |minute: u64, mib: u64| {
            (
                Duration::from_secs(minute * 60),
                Sample { memory: 512 << 10, memory_available: mib << 10, whole: true, ..Sample::default() },
            )
        };
        // Twenty nights with 5 MB more each: which of them fall?
        let told = |falls: &dyn Fn(u64) -> bool| {
            let nights: Vec<Course> = (0..20)
                .map(|n| {
                    let mib = 150 + n * 5;
                    let fell = falls(n).then_some(Duration::from_secs(540 * 60 + 5));
                    Course { samples: vec![sample(538, mib + 1), sample(539, mib), sample(540, 3)], fell }
                })
                .collect();
            tipping(&nights, Measure::Memory)
        };
        let clear = told(&|n| n < 10).unwrap();
        assert_eq!((clear.needs, clear.at, clear.above, clear.below), (198, 539 * 60 + 5, (0, 10), (10, 10)));
        // Near the edge chance decides: then it is told with how it went on either side.
        let edge = told(&|n| n < 8 || n == 9 || n == 11).unwrap();
        assert_eq!((edge.needs, edge.above, edge.below), (208, (0, 8), (10, 12)));
        assert_eq!(told(&|n| n % 3 == 0), None, "it says nothing");
        assert_eq!(told(&|n| n == 0 || n == 12 || n == 15), None, "hardly more than that it seldom falls");
    }

    /// A night whose largest program held this much, by second.
    fn held(held: &[(f64, u64)], kernel: &[(f64, &str)]) -> Night {
        let mut night = Night::new();
        let sample = |mib: u64| Sample {
            memory: 512 << 10,
            memory_available: (480 - mib) << 10,
            whole: true,
            processes: 3,
            largest: "node".into(),
            largest_id: 1,
            largest_memory: mib << 10,
            ..Sample::default()
        };
        night.samples = held.iter().map(|(at, mib)| (Duration::from_secs_f64(*at), sample(*mib))).collect();
        night.kernel = kernel.iter().map(|(at, words)| (Duration::from_secs_f64(*at), (*words).to_owned())).collect();
        night
    }

    #[test]
    fn what_grew_at_once_did_so_from_that_moment_on() {
        let mut known: Vec<(f64, u64)> =
            (0..=420).map(|minute| (f64::from(minute) * 60.0, 200 + minute as u64 / 10)).collect();
        known.extend([(25_201.0, 260), (25_202.0, 330), (25_203.0, 410)]);
        let words = "Out of memory: Killed process 1 (MainThread) total-vm:1914328kB, anon-rss:433152kB, file-rss:1024kB, shmem-rss:0kB, UID:0";
        let night = held(&known, &[(25_204.0, words)]);
        let at = Duration::from_secs(25_204);
        let until = at + MINUTE;
        assert_eq!(
            growth(&night, at, until),
            Some(Growth { process: "node".into(), from: 242, to: 424, at: 25_200.0, over: 4.0 })
        );
        assert_eq!(cause(&night, at, until, Fall::Ended), Cause::Memory { process: "node".into(), killed: true });
        // It has nothing to do with what happens hours later.
        let later = at + 60 * MINUTE;
        assert_eq!(cause(&night, later, later + MINUTE, Fall::Errors(500)), Cause::Errors { status: 500 });
        assert_eq!((complaint(&night, at, until), complaint(&night, later, later + MINUTE)), (Some(words), None));
    }

    #[test]
    fn who_stumbles_for_want_of_memory_has_it_again_when_it_is_back() {
        let sample = |mib: u64| Sample { memory: 512 << 10, memory_available: mib << 10, ..Sample::default() };
        let mut night = held(&[(60.0, 200)], &[(101.0, "Mem-Info:"), (101.0, "13195 pages reserved")]);
        for (at, left) in [(100, 190), (101, 40), (110, 3), (119, 30), (121, 210)] {
            night.samples.push((Duration::from_secs(at), sample(left)));
        }
        let [at, back] = [101, 122].map(Duration::from_secs);
        assert_eq!(cause(&night, at, back, Fall::Silent), Cause::Memory { process: "node".into(), killed: false });
        assert_eq!(complaint(&night, at, back), None);
    }

    /// As in a night of the shop: its container counts processes from 1 and
    /// the kernel does not, and nobody looked at them for a quarter of an hour before.
    #[test]
    fn who_was_killed_is_who_was_largest_and_grew_when_the_memory_went() {
        let words = "Out of memory: Killed process 63 (MainThread) total-vm:1999896kB, anon-rss:432760kB, file-rss:92kB, shmem-rss:0kB, UID:0";
        let mut night = held(
            &[
                (22_800.0, 255),
                (24_000.0, 266),
                (24_156.0, 266),
                (24_216.0, 266),
                (24_225.4, 275),
                (24_226.0, 298),
                (24_227.7, 349),
                (24_229.8, 444),
            ],
            &[(24_229.9, words)],
        );
        for (_, sample) in &mut night.samples[2..] {
            // A sample without a look at the processes knows of none.
            *sample = Sample {
                whole: false,
                processes: 0,
                largest: String::new(),
                largest_id: 0,
                largest_memory: 0,
                ..sample.clone()
            };
        }
        // Once it is gone, there is much left.
        night.samples.push((
            Duration::from_secs_f64(24_230.0),
            Sample { memory: 512 << 10, memory_available: 419 << 10, ..Sample::default() },
        ));
        let at = Duration::from_secs(24_235);
        let grew = growth(&night, at, at + MINUTE).unwrap();
        assert_eq!((grew.process.as_str(), grew.from, grew.to, grew.at), ("node", 266, 422, 24_225.4));
        assert!((grew.over - 4.5).abs() < 0.01);
        assert_eq!(
            cause(&night, at, at + MINUTE, Fall::Silent),
            Cause::Memory { process: "node".into(), killed: true }
        );
    }

    #[test]
    fn a_leak_is_not_taken_for_the_jump_at_its_end() {
        // Six hours in which it takes 40 MiB, and then 148 in a few seconds.
        let mut known: Vec<(f64, u64)> =
            (0..=388).map(|minute| (f64::from(minute) * 60.0, 235 + minute as u64 * 40 / 388)).collect();
        known.push((23_290.0, 423));
        let mut night = held(&known, &[]);
        for (when, sample) in &mut night.samples {
            sample.memory_available =
                (430 - known.iter().rev().find(|(at, _)| *at <= when.as_secs_f64()).unwrap().1) << 10;
        }
        let at = Duration::from_secs(23_290);
        let growth = growth(&night, at, at + MINUTE).unwrap();
        assert_eq!((growth.from, growth.to, growth.at, growth.over), (275, 423, 23_280.0, 10.0));
    }

    #[test]
    fn what_grew_at_once_is_not_taken_for_what_leaked_all_day() {
        // From 120 to 273 MB in twenty hours, and to 423 in seven seconds.
        let mut known: Vec<(f64, u64)> =
            (0..=1200).map(|minute| (f64::from(minute) * 60.0, 120 + (minute as u64 * 153) / 1200)).collect();
        known.extend([(72_004.0, 330), (72_007.0, 423)]);
        let at = Duration::from_secs(72_010);
        let growth = growth(&held(&known, &[]), at, at + MINUTE).unwrap();
        assert_eq!((growth.from, growth.to, growth.at, growth.over), (273, 423, 72_000.0, 7.0));
    }

    #[test]
    fn what_leaks_grows_all_night() {
        let known: Vec<(f64, u64)> = (0..=400).map(|minute| (f64::from(minute) * 60.0, 60 + minute as u64)).collect();
        let grew = |known: &[(f64, u64)], at| {
            growth(&held(known, &[]), Duration::from_secs(at), Duration::from_secs(at) + MINUTE)
        };
        let growth = grew(&known, 24_000).unwrap();
        assert_eq!((growth.from, growth.to, growth.over), (60, 460, 24_000.0));
        // One that held as much from the beginning explains nothing.
        assert_eq!(grew(&[(0.0, 400), (60.0, 401), (120.0, 402)], 120), None);
    }

    #[test]
    fn nights_that_all_end_alike_have_no_tipping_point() {
        assert_eq!(tipping(&[Course::default(), Course::default()], Measure::Memory), None);
        assert_eq!(when(&[]), None);
        let falls: Vec<_> = (0..21).map(|n| Duration::from_secs(1000 + n)).collect();
        assert_eq!(when(&falls), Some(When { middle: 1010, first: 1001, last: 1019 }));
    }
}
