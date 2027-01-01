//! The asker's side of a time lapse: a machine that is held paused in the
//! cluster lives on for whoever asks its monitor, and the time in which
//! nothing of it runs is leapt over. What each word means is written down in
//! our change to virtax, `worker/vmm/src/vm/lapse.rs`.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering, fence};
use std::time::Duration;

use anyhow::{Context, bail, ensure};

/// Where virtax's worker keeps the sockets of its machine monitors.
const SOCKETS: &str = "/run/virtax/vmm";
const HELLO: &[u8; 8] = b"lapse\0\0\x01";
const PAGE: usize = 4096;

/// The page the monitor and we share. The first eight words are the
/// monitor's, the last three ours.
#[repr(C)]
struct Page {
    turn: AtomicU64,
    host: AtomicU64,
    machine: AtomicU64,
    ratio: AtomicU64,
    leaps: AtomicU64,
    leapt: AtomicU64,
    came: AtomicU64,
    missed: AtomicU64,
    next: AtomicU64,
    sent: AtomicU64,
    handled: AtomicU64,
}

/// How a run came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// Its clock came to the hour it was asked for.
    Reached,
    /// The time it was given ran out first.
    Spent,
    /// We cut it short.
    Cut,
    /// The machine ended.
    Ended,
    /// The cluster wanted the machine back.
    Taken,
    /// Its clocks could not be moved on.
    Failed,
}

/// What the monitor says after a run.
#[derive(Debug, Clone)]
pub struct Answer {
    pub came: Came,
    /// The machine's time stamp counter.
    pub now: u64,
    pub leaps: u64,
    pub took: Duration,
    /// How long nothing of the machine ran while something of it was still
    /// under way: a disk, or a packet.
    pub waited: Duration,
    pub why: String,
}

/// A machine whose monitor we have joined.
pub struct Lapse {
    stream: UnixStream,
    page: std::ptr::NonNull<Page>,
    bell: OwnedFd,
    /// The machine's counter when it was last said by an answer.
    pub now: u64,
    /// Its ticks in a millisecond.
    pub khz: u64,
    /// The process that holds the machine.
    pub monitor: i32,
    sent: u64,
    handled: u64,
    next: u64,
}

// SAFETY: the mapping is Lapse's own and every word of it is an atomic.
unsafe impl Send for Lapse {}

struct Raw {
    words: [u64; 8],
    why: String,
}

impl Raw {
    fn read(bytes: &[u8]) -> Self {
        let mut words = [0; 8];
        for (word, eight) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*eight);
        }
        let why = bytes[64..].split(|byte| *byte == 0).next().unwrap_or_default();
        Self { words, why: String::from_utf8_lossy(why).into_owned() }
    }
}

/// How many machine monitors run on this host, and how many of them can lapse time.
pub fn known() -> std::io::Result<(usize, usize)> {
    let (mut all, mut knowing) = (HashSet::new(), HashSet::new());
    for entry in std::fs::read_dir(SOCKETS)? {
        let path = entry?.path();
        let Some(name) = path.file_stem().map(std::ffi::OsStr::to_owned) else { continue };
        match path.extension().and_then(|end| end.to_str()) {
            Some("sock") => _ = all.insert(name),
            Some("lapse") => _ = knowing.insert(name),
            _ => {}
        }
    }
    // One that was killed leaves its socket behind.
    knowing.retain(|name| all.contains(name));
    Ok((all.len(), knowing.len()))
}

/// Whether the monitor that is installed by now can lapse time: copies begin
/// with that one, whichever those have that run. `None` if it is not found.
pub fn installed() -> Option<bool> {
    const KNOWS: &[u8] = b"virtax-lapse";
    let runs = |entry: std::io::Result<std::fs::DirEntry>| {
        let program = std::fs::read_link(entry.ok()?.path().join("exe")).ok()?;
        let program = program.to_str()?.trim_end_matches(" (deleted)").to_owned();
        program.ends_with("/virtax-vmm").then_some(program)
    };
    let program = std::fs::read(std::fs::read_dir("/proc").ok()?.find_map(runs)?).ok()?;
    Some(program.windows(KNOWS.len()).any(|part| part == KNOWS))
}

/// The monitor of a machine: its socket and its process.
pub struct Monitor {
    stream: UnixStream,
    pub process: i32,
}

impl Monitor {
    /// Finds the monitor that holds this machine.
    pub fn of(machine: &str) -> anyhow::Result<Self> {
        Self::found(Path::new(SOCKETS), machine)?
            .with_context(|| format!("no monitor that knows time lapses holds {machine} on this host"))
    }

    fn found(sockets: &Path, machine: &str) -> anyhow::Result<Option<Self>> {
        let entries = std::fs::read_dir(sockets).with_context(|| {
            format!("{} cannot be read: is this a virtax worker, and are we root?", sockets.display())
        })?;
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|end| end != "lapse") {
                continue;
            }
            // A socket whose monitor went away meanwhile is not the one.
            let Ok(mut stream) = UnixStream::connect(&path) else { continue };
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut hello = [0; 64];
            if stream.read_exact(&mut hello).is_err() || hello[..8] != *HELLO {
                continue;
            }
            let name = hello[8..].split(|byte| *byte == 0).next().unwrap_or_default();
            if name == machine.as_bytes() {
                stream.set_read_timeout(None)?;
                let process = peer(&stream)?;
                return Ok(Some(Self { stream, process }));
            }
        }
        Ok(None)
    }

    /// The names of the host's side of the machine's network cards, in the
    /// order the monitor opened them.
    pub fn cards(&self) -> anyhow::Result<Vec<String>> {
        let mut cards = Vec::new();
        let directory = format!("/proc/{}/fdinfo", self.process);
        let mut files: Vec<_> =
            std::fs::read_dir(&directory)?.filter_map(Result::ok).map(|entry| entry.path()).collect();
        files.sort_by_key(|path| {
            path.file_name().and_then(|name| name.to_str()).and_then(|name| name.parse::<i32>().ok())
        });
        for file in files {
            let Ok(said) = std::fs::read_to_string(file) else { continue };
            for line in said.lines() {
                if let Some(card) = line.strip_prefix("iff:").map(str::trim)
                    && !card.is_empty()
                    && !cards.iter().any(|known| known == card)
                {
                    cards.push(card.to_owned());
                }
            }
        }
        Ok(cards)
    }

    /// Joins the machine, which has to be paused.
    pub fn join(self) -> anyhow::Result<Lapse> {
        let Self { mut stream, process } = self;
        stream.write_all(&order(1, 0, Duration::ZERO))?;
        let (said, files) = with_files(&stream)?;
        let raw = Raw::read(&said);
        ensure!(raw.words[0] == 6, "the monitor refused: {}", raw.why);
        let [page, bell]: [OwnedFd; 2] = files.try_into().map_err(|_| anyhow::anyhow!("the monitor gave no page"))?;
        // SAFETY: a new shared mapping of a file of at least PAGE bytes (the monitor sealed its
        // size), at an address the kernel picks.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                PAGE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                page.as_raw_fd(),
                0,
            )
        };
        if at == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error()).context("the monitor's page cannot be mapped");
        }
        let page = std::ptr::NonNull::new(at.cast()).context("a page mapped at no address")?;
        Ok(Lapse {
            stream,
            page,
            bell,
            now: raw.words[1],
            khz: raw.words[2],
            monitor: process,
            sent: 0,
            handled: 0,
            next: u64::MAX,
        })
    }
}

fn order(order: u64, until: u64, budget: Duration) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[..8].copy_from_slice(&order.to_le_bytes());
    bytes[8..16].copy_from_slice(&until.to_le_bytes());
    bytes[16..24].copy_from_slice(&u64::try_from(budget.as_nanos()).unwrap_or(u64::MAX).to_le_bytes());
    bytes
}

fn peer(stream: &UnixStream) -> std::io::Result<i32> {
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `size` bytes to a ucred of ours.
    let failed = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &raw mut size)
    };
    if failed != 0 { Err(std::io::Error::last_os_error()) } else { Ok(who.pid) }
}

/// An answer of 256 bytes and the files that came with it.
fn with_files(stream: &UnixStream) -> anyhow::Result<([u8; 256], Vec<OwnedFd>)> {
    let mut said = [0u8; 256];
    let mut control = [0u64; 8];
    let mut part = libc::iovec { iov_base: said.as_mut_ptr().cast(), iov_len: said.len() };
    // SAFETY: a msghdr of zeroes is a valid empty one.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(&control);
    // SAFETY: the message names buffers of ours that live as long as the call.
    let came = unsafe { libc::recvmsg(stream.as_raw_fd(), &raw mut message, libc::MSG_CMSG_CLOEXEC) };
    if came < 0 {
        return Err(std::io::Error::last_os_error()).context("the monitor does not answer");
    }
    let mut files = Vec::new();
    // SAFETY: the kernel filled `control` and its length; each header is read only where CMSG_*
    // say one is, and each descriptor is new and ours alone.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&raw const message);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let count = ((*header).cmsg_len - libc::CMSG_LEN(0) as usize) / size_of::<RawFd>();
                for at in 0..count {
                    let fd = libc::CMSG_DATA(header).cast::<RawFd>().add(at).read_unaligned();
                    files.push(OwnedFd::from_raw_fd(fd));
                }
            }
            header = libc::CMSG_NXTHDR(&raw const message, header);
        }
    }
    let came = came as usize;
    if came < said.len() {
        ensure!(came > 0, "the monitor hung up");
        (&*stream).read_exact(&mut said[came..])?;
    }
    Ok((said, files))
}

impl Lapse {
    fn page(&self) -> &Page {
        // SAFETY: mapped in `join` for as long as self lives; every bit pattern is a Page.
        unsafe { self.page.as_ref() }
    }

    /// Lets the machine live on until its counter comes to `until`, in at
    /// most `budget` of our time. Its end is an answer to be read.
    pub fn run(&mut self, until: u64, budget: Duration) -> anyhow::Result<()> {
        self.stream.write_all(&order(2, until, budget)).context("the monitor is gone")
    }

    /// Ends the run under way; its answer comes all the same.
    pub fn cut(&mut self) -> anyhow::Result<()> {
        self.stream.write_all(&order(3, 0, Duration::ZERO)).context("the monitor is gone")
    }

    /// The answer to a run, waited for.
    pub fn answer(&mut self) -> anyhow::Result<Answer> {
        let mut said = [0; 256];
        self.stream.read_exact(&mut said).context("the monitor is gone")?;
        let Raw { words: [came, now, _, _, leaps, _, took, waited], why } = Raw::read(&said);
        let came = match came {
            0 => Came::Reached,
            1 => Came::Spent,
            2 => Came::Cut,
            3 => Came::Ended,
            4 => Came::Taken,
            5 => Came::Failed,
            _ => bail!("the monitor refused: {why}"),
        };
        self.now = now;
        Ok(Answer { came, now, leaps, took: Duration::from_nanos(took), waited: Duration::from_nanos(waited), why })
    }

    /// The machine's counter now, worked out from what the monitor last said.
    pub fn counter(&self) -> u64 {
        let page = self.page();
        loop {
            let turn = page.turn.load(Ordering::Acquire);
            let host = page.host.load(Ordering::Relaxed);
            let machine = page.machine.load(Ordering::Relaxed);
            let ratio = page.ratio.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if turn.is_multiple_of(2) && page.turn.load(Ordering::Relaxed) == turn {
                let ticks = u128::from(host_counter().saturating_sub(host));
                return machine.saturating_add(((ticks * u128::from(ratio)) >> 32) as u64);
            }
            std::hint::spin_loop();
        }
    }

    /// Counts packets put on the machine's card.
    pub fn sent(&mut self, packets: u64) {
        self.sent += packets;
        self.page().sent.store(self.sent, Ordering::Release);
    }

    /// Says when the machine is next to hear from us: that moment is not leapt over.
    pub fn next(&mut self, counter: u64) {
        if counter != self.next {
            self.next = counter;
            self.page().next.store(counter, Ordering::Release);
        }
    }

    /// Counts packets of the machine we are done with. What they called for
    /// must have been said with `sent` and `next` before.
    pub fn handled(&mut self, packets: u64) {
        self.handled += packets;
        self.page().handled.store(self.handled, Ordering::Release);
    }

    /// How often a packet was lost between the two counts.
    pub fn missed(&self) -> u64 {
        self.page().missed.load(Ordering::Relaxed)
    }

    /// How many leaps the run under way has made.
    pub fn leaps(&self) -> u64 {
        self.page().leaps.load(Ordering::Relaxed)
    }

    pub fn bell(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.bell.as_fd()
    }

    pub fn socket(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.stream.as_fd()
    }

    pub fn hush(&self) {
        let mut count = [0u8; 8];
        // SAFETY: reads at most eight bytes into eight of ours; the bell never blocks.
        unsafe { libc::read(self.bell.as_raw_fd(), count.as_mut_ptr().cast(), 8) };
    }

    pub fn ticks(&self, span: Duration) -> u64 {
        ticks(self.khz, span)
    }

    pub fn span(&self, ticks: u64) -> Duration {
        Duration::from_nanos(u64::try_from(u128::from(ticks) * 1_000_000 / u128::from(self.khz)).unwrap_or(u64::MAX))
    }
}

pub fn ticks(khz: u64, span: Duration) -> u64 {
    u64::try_from(span.as_nanos() * u128::from(khz) / 1_000_000).unwrap_or(u64::MAX)
}

impl Drop for Lapse {
    fn drop(&mut self) {
        // SAFETY: mapped in `join` with this length; nothing borrows it past self.
        unsafe { libc::munmap(self.page.as_ptr().cast(), PAGE) };
    }
}

#[cfg(target_arch = "x86_64")]
fn host_counter() -> u64 {
    // SAFETY: reads the time stamp counter, which every x86-64 processor has.
    unsafe {
        core::arch::x86_64::_mm_lfence();
        core::arch::x86_64::_rdtsc()
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn host_counter() -> u64 {
    unimplemented!("time lapses are for x86-64 hosts")
}
