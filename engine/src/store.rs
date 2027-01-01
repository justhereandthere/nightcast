//! Forecasts that were made, kept as files: one each, as JSON. And the one
//! that is being made, as a file of what is told of it, line by line: whoever
//! wants to follow it reads along, whichever program makes it.

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, ensure};
use serde::Serialize;

use crate::forecast::{Event, Forecast};
use crate::verdict::Odds;

/// Where they are kept, unless NIGHTCAST_HOME says otherwise.
const PLACE: &str = "/var/lib/nightcast";
/// What is told of the forecast that is being made, and that somebody wants it to stop.
const MAKING: &str = "making";
const STOP: &str = "stop";

#[derive(Debug, Clone)]
pub struct Store {
    place: PathBuf,
}

/// A forecast in a list of them.
#[derive(Debug, Clone, Serialize)]
pub struct Short {
    pub id: String,
    pub machine: String,
    pub name: String,
    pub hour: i64,
    pub length: u64,
    pub zone: i64,
    pub odds: Odds,
}

impl Store {
    pub fn open() -> Self {
        Self { place: std::env::var_os("NIGHTCAST_HOME").map_or_else(|| PLACE.into(), PathBuf::from) }
    }

    fn make(&self) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.place).with_context(|| format!("{} cannot be made", self.place.display()))
    }

    /// Holds this host. There is only ever one forecast at a time on it: two
    /// would take each other's processors and both be wrong.
    pub fn hold(&self) -> anyhow::Result<Host> {
        self.make()?;
        let lock = File::options().create(true).truncate(false).read(true).write(true).open(self.place.join("lock"))?;
        // Who only looks whether it is held holds it for a moment as well.
        let mut tries = 0;
        while lock.try_lock().is_err() {
            tries += 1;
            ensure!(tries < 10, "another forecast is being made on this host: wait until it is done");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The one before is over, with all that was told of it and asked of it.
        for old in [MAKING, STOP] {
            let _ = std::fs::remove_file(self.place.join(old));
        }
        Ok(Host { store: self.clone(), lock, mine: AtomicBool::new(false) })
    }

    /// Whether this host is held.
    pub fn busy(&self) -> bool {
        File::open(self.place.join("lock")).is_ok_and(|lock| lock.try_lock_shared().is_err())
    }

    /// Whether it is held by a forecast that is told of, and not by a check or an exam.
    pub fn tells(&self) -> bool {
        self.busy() && self.place.join(MAKING).exists()
    }

    /// Reads along from now on: with one that is being made from its beginning,
    /// and with those that come after it.
    pub fn follow(&self) -> Following {
        let open = File::open(self.place.join(MAKING)).ok();
        let mut following =
            Following { store: self.clone(), open, rest: Vec::new(), goes: false, heard: Instant::now() };
        // What is over is not told again. It stays open: so the next is known to be another.
        if !self.tells() || following.behind() {
            let _ = following.read();
            following.rest.clear();
        }
        following
    }

    /// Asks whoever makes a forecast here to stop, whichever program that is.
    pub fn ask_to_stop(&self) -> anyhow::Result<()> {
        Ok(std::fs::write(self.place.join(STOP), "")?)
    }

    pub fn asked_to_stop(&self) -> bool {
        self.place.join(STOP).exists()
    }

    /// What has to be known to change anything from the page; made up at the first start.
    pub fn key(&self) -> anyhow::Result<String> {
        self.make()?;
        let path = self.place.join("key");
        if let Ok(key) = std::fs::read_to_string(&path) {
            return Ok(key.trim().to_owned());
        }
        let mut random = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let key: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        File::options().create_new(true).write(true).mode(0o600).open(&path)?.write_all(key.as_bytes())?;
        Ok(key)
    }

    /// Keeps a forecast in place of what was known of it. Whoever is still
    /// finding out about it need not know what was done meanwhile: that stays.
    pub fn keep(&self, forecast: &Forecast) -> anyhow::Result<()> {
        self.make()?;
        let (path, new) = (self.path(&forecast.id)?, self.place.join(format!(".{}.new", forecast.id)));
        let mut forecast = forecast.clone();
        if let Some(before) = kept(&path) {
            for remedy in &mut forecast.remedies {
                let known = before.remedies.iter().find(|known| known.number == remedy.number);
                remedy.done = remedy.done.or(known.and_then(|known| known.done));
            }
        }
        std::fs::write(&new, serde_json::to_vec(&forecast)?)?;
        std::fs::rename(&new, &path)?;
        Ok(())
    }

    /// Notes that a remedy was done to the real server.
    pub fn done(&self, forecast: &str, remedy: usize) -> anyhow::Result<()> {
        let mut forecast = self.get(forecast)?;
        let now = crate::now().div_euclid(1_000_000_000);
        forecast.remedies.iter_mut().filter(|one| one.number == remedy).for_each(|one| one.done = Some(now));
        self.keep(&forecast)
    }

    /// The forecast of this id, or the latest of the machine of this name.
    pub fn get(&self, named: &str) -> anyhow::Result<Forecast> {
        let path = self.path(named)?;
        if path.exists() {
            return kept(&path).with_context(|| format!("{} is no forecast", path.display()));
        }
        let latest = self.all().into_iter().find(|short| short.name == named || short.machine == named);
        let latest =
            latest.with_context(|| format!("there is no forecast {named}, and none of a machine of that name"))?;
        self.get(&latest.id)
    }

    /// All of them, the latest first.
    pub fn all(&self) -> Vec<Short> {
        let entries = std::fs::read_dir(&self.place).into_iter().flatten().flatten();
        let mut all: Vec<Short> = entries
            .filter(|entry| entry.path().extension().is_some_and(|end| end == "json"))
            .filter_map(|entry| kept(&entry.path()))
            // Nights that were lived once more say nothing new of their machine.
            .filter(|forecast| forecast.again.is_none())
            .map(|forecast| Short {
                id: forecast.id,
                machine: forecast.about.id,
                name: forecast.about.name,
                hour: forecast.hour,
                length: forecast.length,
                zone: forecast.zone,
                odds: forecast.odds,
            })
            .collect();
        all.sort_by_key(|short| std::cmp::Reverse(short.hour));
        all
    }

    /// A name that comes from outside is no path to anywhere else.
    fn path(&self, id: &str) -> anyhow::Result<PathBuf> {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        ensure!(!id.is_empty() && id.len() <= 80 && id.chars().all(plain), "{id:?} is no name of a forecast");
        Ok(self.place.join(format!("{id}.json")))
    }
}

/// The forecast that is kept in a file, if one is.
fn kept(path: &Path) -> Option<Forecast> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// This host, for as long as somebody holds it. All they make in the cluster
/// carries a name that is noted here, and struck out once it is gone: a name
/// that the next one finds is of somebody who was ended before they could
/// clear up.
pub struct Host {
    pub store: Store,
    lock: File,
    /// Whether what is noted is theirs, and not somebody else's before them.
    mine: AtomicBool,
}

impl Host {
    /// Begins to tell of a forecast.
    pub fn begin(&self) -> anyhow::Result<Telling> {
        Ok(Telling { file: Mutex::new(File::create_new(self.store.place.join(MAKING))?) })
    }

    pub fn note(&self, name: &str) -> anyhow::Result<()> {
        self.mine.store(true, Ordering::Relaxed);
        self.lock.set_len(0)?;
        self.lock.write_all_at(name.as_bytes(), 0)?;
        Ok(self.lock.sync_data()?)
    }

    pub fn noted(&self) -> Option<String> {
        let mut name = [0; 120];
        let length = self.lock.read_at(&mut name, 0).ok()?;
        let name = std::str::from_utf8(&name[..length]).ok()?.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Whoever breaks down has not cleared up, nor has whoever made nothing yet.
        if *self.mine.get_mut() && !std::thread::panicking() {
            let _ = self.lock.set_len(0);
        }
    }
}

/// A forecast that is being made and told of.
pub struct Telling {
    file: Mutex<File>,
}

impl Telling {
    pub fn tell(&self, event: &Event) {
        let Ok(mut line) = serde_json::to_vec(event) else { return };
        line.push(b'\n');
        // Whoever makes a forecast does not fail for want of somebody to tell.
        let _ = self.file.lock().unwrap_or_else(PoisonError::into_inner).write_all(&line);
    }
}

/// Reads along with whatever forecast is being made, one after another.
pub struct Following {
    store: Store,
    open: Option<File>,
    rest: Vec<u8>,
    /// Whether what was heard last has no end yet, and when that was.
    goes: bool,
    heard: Instant,
}

impl Following {
    /// The lines that were written since. Whoever writes them may be killed in
    /// the middle: that is told in their place.
    pub fn more(&mut self) -> std::io::Result<Vec<String>> {
        const QUIET: Duration = Duration::from_secs(2);
        const GONE: &str = r#"{"type":"failed","why":"whoever was making it was ended in the middle"}"#;
        let mut lines = self.written()?;
        if let Some(last) = lines.last() {
            self.goes = ![r#"{"type":"done""#, r#"{"type":"failed""#].iter().any(|end| last.starts_with(end));
            self.heard = Instant::now();
        } else if self.goes && self.heard.elapsed() > QUIET {
            self.heard = Instant::now();
            if !self.store.busy() {
                self.goes = false;
                lines.push(GONE.into());
            }
        }
        Ok(lines)
    }

    /// Whether another one is being told of by now than the one that is open.
    fn behind(&self) -> bool {
        let there = std::fs::metadata(self.store.place.join(MAKING)).ok().map(|about| about.ino());
        let open = self.open.as_ref().and_then(|open| open.metadata().ok()).map(|about| about.ino());
        there.is_some() && there != open
    }

    fn written(&mut self) -> std::io::Result<Vec<String>> {
        if self.behind() {
            let Ok(new) = File::open(self.store.place.join(MAKING)) else { return Ok(Vec::new()) };
            let had = self.read()?;
            self.open = Some(new);
            self.rest.clear();
            if !had.is_empty() {
                return Ok(had);
            }
        }
        self.read()
    }

    fn read(&mut self) -> std::io::Result<Vec<String>> {
        let Some(open) = &mut self.open else { return Ok(Vec::new()) };
        open.read_to_end(&mut self.rest)?;
        let whole = self.rest.iter().rposition(|byte| *byte == b'\n').map_or(0, |last| last + 1);
        let lines = self.rest.drain(..whole).collect::<Vec<u8>>();
        Ok(String::from_utf8_lossy(&lines).lines().map(str::to_owned).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::Change;
    use crate::forecast::Remedy;

    fn doing(what: &str) -> Event {
        Event::Doing { what: what.into() }
    }

    #[test]
    fn what_was_done_stays_known() {
        let place = std::env::temp_dir().join(format!("nightcast-done-{}", std::process::id()));
        let store = Store { place: place.clone() };
        let remedy = |number| Remedy {
            number,
            change: Change::Restart,
            nights: Vec::new(),
            before: 3,
            after: 0,
            chance: 0.0,
            done: None,
        };
        let mut forecast = Forecast { id: "shop-1".into(), remedies: vec![remedy(1)], ..Forecast::default() };
        store.keep(&forecast).unwrap();
        store.done("shop-1", 1).unwrap();
        // Whoever makes it finds another one, and has not heard of that.
        forecast.remedies.push(remedy(2));
        store.keep(&forecast).unwrap();
        let known: Vec<_> =
            store.get("shop-1").unwrap().remedies.iter().map(|one| (one.number, one.done.is_some())).collect();
        assert_eq!(known, [(1, true), (2, false)]);
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn who_follows_before_anything_was_told_hears_the_first_from_its_beginning() {
        let place = std::env::temp_dir().join(format!("nightcast-first-{}", std::process::id()));
        let store = Store { place: place.clone() };
        // So it is after the installation, and after a check, which tells of nothing.
        drop(store.hold().unwrap());
        let mut early = store.follow();
        assert!(early.more().unwrap().is_empty());
        let host = store.hold().unwrap();
        let first = host.begin().unwrap();
        first.tell(&doing("one"));
        first.tell(&doing("two"));
        assert_eq!(early.more().unwrap().len(), 2);
        first.tell(&Event::Failed { why: "stopped".into() });
        drop(host);
        // Nor is anything lost of one that begins before whoever listens has looked once.
        let mut late = store.follow();
        let host = store.hold().unwrap();
        host.begin().unwrap().tell(&doing("three"));
        assert_eq!(late.more().unwrap(), [r#"{"type":"doing","what":"three"}"#]);
        assert_eq!(early.more().unwrap(), [r#"{"type":"failed","why":"stopped"}"#]);
        assert_eq!(early.more().unwrap(), [r#"{"type":"doing","what":"three"}"#]);
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn who_follows_hears_all_of_what_is_being_made_and_nothing_of_what_is_over() {
        let place = std::env::temp_dir().join(format!("nightcast-store-{}", std::process::id()));
        let store = Store { place: place.clone() };
        let host = store.hold().unwrap();
        let first = host.begin().unwrap();
        first.tell(&doing("one"));
        assert!(store.busy() && store.tells() && store.hold().is_err());
        let mut early = store.follow();
        assert_eq!(early.more().unwrap(), [r#"{"type":"doing","what":"one"}"#]);
        first.tell(&doing("two"));
        assert_eq!(early.more().unwrap().len(), 1);
        first.tell(&doing("three"));
        drop(host);
        let mut late = store.follow();
        assert!(!store.busy() && late.more().unwrap().is_empty());
        let host = store.hold().unwrap();
        let second = host.begin().unwrap();
        second.tell(&doing("four"));
        assert_eq!(late.more().unwrap(), [r#"{"type":"doing","what":"four"}"#]);
        assert_eq!(early.more().unwrap(), [r#"{"type":"doing","what":"three"}"#]);
        assert_eq!(early.more().unwrap(), [r#"{"type":"doing","what":"four"}"#]);
        // Asked to stop, it is over; an exam that is held then is not told of.
        store.ask_to_stop().unwrap();
        assert!(store.asked_to_stop());
        second.tell(&Event::Failed { why: "stopped".into() });
        drop(host);
        let exam = store.hold().unwrap();
        assert!(store.busy() && !store.tells() && !store.asked_to_stop());
        assert_eq!(early.more().unwrap(), [r#"{"type":"failed","why":"stopped"}"#]);
        drop(exam);
        // Whoever makes one is killed: the file has no end, and nobody holds it.
        let host = store.hold().unwrap();
        host.begin().unwrap().tell(&doing("five"));
        drop(host);
        assert_eq!(early.more().unwrap(), [r#"{"type":"doing","what":"five"}"#]);
        assert!(early.more().unwrap().is_empty());
        early.heard -= Duration::from_secs(3);
        assert!(early.more().unwrap()[0].starts_with(r#"{"type":"failed""#) && early.more().unwrap().is_empty());
        assert_eq!(store.key().unwrap(), store.key().unwrap());
        assert!(store.get("../key").is_err() && store.get("nobody").is_err());
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn who_was_ended_in_the_middle_is_found_by_the_next_one() {
        let place = std::env::temp_dir().join(format!("nightcast-host-{}", std::process::id()));
        let store = Store { place: place.clone() };
        let first = store.hold().unwrap();
        assert_eq!(first.noted(), None);
        first.note("till-1231-220421-and-more").unwrap();
        first.note("shop-1231-214631").unwrap();
        assert_eq!(first.noted().unwrap(), "shop-1231-214631");
        // One that ends in good order has cleared up.
        drop(first);
        let second = store.hold().unwrap();
        assert_eq!(second.noted(), None);
        // One that is killed has not: its file is closed, and nothing else is done.
        second.note("shop-1231-233000-exam").unwrap();
        let lock = second.lock.try_clone().unwrap();
        std::mem::forget(second);
        lock.unlock().unwrap();
        // It is found until somebody has taken its place, and not only come and gone.
        assert_eq!(store.hold().unwrap().noted().unwrap(), "shop-1231-233000-exam");
        let next = store.hold().unwrap();
        assert_eq!(next.noted().unwrap(), "shop-1231-233000-exam");
        next.note("till-0101-010000").unwrap();
        drop(next);
        assert_eq!(store.hold().unwrap().noted(), None);
        // Nor has one that breaks down.
        let broken = {
            let store = store.clone();
            std::thread::spawn(move || {
                let third = store.hold().unwrap();
                third.note("shop-0101-000000").unwrap();
                panic!("on purpose");
            })
        };
        assert!(broken.join().is_err());
        assert_eq!(store.hold().unwrap().noted().unwrap(), "shop-0101-000000");
        std::fs::remove_dir_all(place).unwrap();
    }
}
