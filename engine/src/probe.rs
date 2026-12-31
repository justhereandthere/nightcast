//! What the probe inside a copy says, read back. The probe itself is
//! `probe/probe.c`: five kilobytes, no library, so that it starts in any
//! image and weighs nothing on the copy it looks at.

use std::time::Duration;

/// The program, as build.rs made it.
pub const PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/probe"));
/// The port it speaks from and is asked on.
pub const PORT: u16 = 40404;

/// How a copy was at one moment of its night.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sample {
    /// The copy's time stamp counter, and what its clock said then.
    pub counter: u64,
    pub hour: i64,
    /// For how long it has been up.
    pub up: Duration,
    pub memory: u64,
    pub memory_free: u64,
    pub memory_available: u64,
    pub swap: u64,
    pub swap_free: u64,
    /// KiB of the fullest disk its programs write to, and where it is.
    pub disk: u64,
    pub disk_free: u64,
    pub inodes: u64,
    pub inodes_free: u64,
    pub disk_at: String,
    pub busy: u64,
    pub counted: u64,
    pub processes: u32,
    /// The process that holds the most memory, and how much, in KiB.
    pub largest: String,
    pub largest_id: u32,
    pub largest_memory: u64,
    /// The process nearest its limit of open files.
    pub fullest: String,
    pub files: u32,
    pub files_most: u32,
    /// Whether it looked at the processes too, as it does each minute, and each second while the copy is busy.
    pub whole: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Letter {
    Sample(Box<Sample>),
    /// What the kernel warned of.
    Kernel {
        counter: u64,
        hour: i64,
        words: String,
    },
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*first)
    }
    fn long(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
    fn word(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
    fn text<const N: usize>(&mut self) -> Option<String> {
        let bytes = self.take::<N>()?;
        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(N);
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }
}

/// Reads one datagram of the probe's; none when it is not one.
pub fn read(bytes: &[u8]) -> Option<Letter> {
    let mut from = Reader(bytes);
    if from.take::<4>()? != *b"ncst" {
        return None;
    }
    let [kind, _why] = from.take::<2>()?;
    let length = u16::from_le_bytes(from.take()?);
    let counter = from.long()?;
    let hour = from.long()? as i64;
    let up = Duration::from_nanos(from.long()?);
    let mut sample = Sample { counter, hour, up, ..Sample::default() };
    for value in [
        &mut sample.memory,
        &mut sample.memory_free,
        &mut sample.memory_available,
        &mut sample.swap,
        &mut sample.swap_free,
        &mut sample.disk,
        &mut sample.disk_free,
        &mut sample.inodes,
        &mut sample.inodes_free,
        &mut sample.busy,
        &mut sample.counted,
        &mut sample.largest_memory,
    ] {
        *value = from.long()?;
    }
    sample.processes = from.word()?;
    sample.whole = sample.processes > 0;
    sample.files = from.word()?;
    sample.files_most = from.word()?;
    sample.largest_id = from.word()?;
    let _fullest_id = from.word()?;
    sample.largest = from.text::<16>()?;
    sample.fullest = from.text::<16>()?;
    sample.disk_at = from.text::<32>()?;
    match kind {
        1 => Some(Letter::Sample(Box::new(sample))),
        2 => {
            // The struct's own padding ends before the text does.
            let words = bytes.get(bytes.len().checked_sub(usize::from(length))?..)?;
            Some(Letter::Kernel { counter, hour, words: String::from_utf8_lossy(words).into_owned() })
        }
        _ => None,
    }
}
