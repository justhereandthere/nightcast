//! A forecast from beginning to end: the machine is captured once, copies of
//! the capture each live a plausible tonight, and what they come to is
//! counted. That is the forecast, and it is out. Then remedies are tried on
//! the nights that went wrong, while one more copy lives what the real
//! machine has lived meanwhile, to see whether copies can be trusted at all.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use futures_util::future::BoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use virtax::{Machine, NetworkId, Phase, Point};

use crate::cluster::{Change, Cluster, Waiting};
use crate::crowd::{Heard, Plan};
use crate::history::{self, History};
use crate::lapse::Came;
use crate::night::{self, Asked, Door, End, News, Night, Over};
use crate::probe::Sample;
use crate::store::{Host, Store};
use crate::tonight::{self, Basis, Future};
use crate::verdict::{self, Cause, Course, Growth, Measure, Odds, Tipping, When};
use crate::visit;

/// What a forecast is asked to be.
#[derive(Debug, Clone)]
pub struct Options {
    pub machine: String,
    /// Where the machine keeps its access log; found by itself when not said.
    pub logs: Vec<String>,
    /// How far ahead to look; until it is morning where the machine is when not said.
    pub length: Option<Duration>,
    pub nights: usize,
    pub port: Option<u16>,
    /// The page that says whether the server is up.
    pub check: String,
    pub host: Option<String>,
    pub lanes: Option<usize>,
    pub seed: u64,
    /// Commands to be tried as remedies.
    pub remedies: Vec<Change>,
    /// Whether to look for remedies at all.
    pub heal: bool,
    /// Whether to see what becomes of it after it went down.
    pub linger: bool,
    /// Whether to end with a rehearsal of what really happened meanwhile.
    pub rehearse: bool,
    /// Whether to keep the capture, so that nights can be walked into.
    pub keep: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            machine: String::new(),
            logs: Vec::new(),
            length: None,
            nights: 24,
            port: None,
            check: "/".into(),
            host: None,
            lanes: None,
            seed: 1,
            remedies: Vec::new(),
            heal: true,
            linger: true,
            rehearse: true,
            keep: true,
        }
    }
}

/// What a night can be made again from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub point: String,
    /// When it was captured, in unix nanoseconds.
    #[serde(default)]
    pub captured: i64,
    pub logs: Vec<String>,
    pub check: String,
    pub host: String,
    pub seed: u64,
    /// What else was asked for, to ask for the same again: the hours to look
    /// ahead, when they were said, and the commands to try.
    #[serde(default)]
    pub hours: Option<f64>,
    #[serde(default)]
    pub tries: Vec<String>,
}

/// The machine a forecast is of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub id: String,
    pub name: String,
    pub cpus: u32,
    pub memory: u64,
    pub most_memory: u64,
}

/// One night of a forecast, as it is kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub n: usize,
    /// How many days ago the night was that it is like, and how many come for each that came then.
    pub ago: i64,
    pub scale: f64,
    pub visits: usize,
    pub end: Ending,
    /// Seconds after it began at which it went down, or stumbled first.
    pub at: Option<f64>,
    /// When it answered again, if it stumbled.
    #[serde(default)]
    pub back: Option<f64>,
    /// What became of it after it went down, if that was seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<Then>,
    pub cause: Option<Cause>,
    /// What grew until there was no more to have, if that was it.
    #[serde(default)]
    pub growth: Option<Growth>,
    /// What the kernel, or the program itself, said last.
    pub words: Option<String>,
    /// What it had left: seconds after it began, MiB of memory, MiB of disk, files.
    pub left: Vec<(f64, u64, u64, u64)>,
    pub answered: u64,
    pub failed: u64,
    /// The longest anybody waited for an answer, in milliseconds, and when they came.
    pub longest: u64,
    #[serde(default)]
    pub longest_at: f64,
    /// Seconds it lived and seconds that took.
    pub lived: f64,
    pub took: f64,
    /// Seconds in which nothing of it ran and a disk or a packet was waited for.
    #[serde(default)]
    pub waited: f64,
    pub leaps: u64,
    /// Packets that got lost between it and its visitors.
    #[serde(default)]
    pub lost: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ending {
    Dawn,
    Down,
    /// It went down on the way and came up again by itself.
    Stumbled,
    /// We failed, not the server: it counts as neither.
    #[default]
    Lost,
}

/// What becomes of a server that went down and still stands.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Then {
    /// It answers again by itself, so many seconds after the night began.
    Back { at: f64 },
    /// It ends after all, and is gone until somebody starts it: the kernel kills it, or it does so itself.
    Ended { at: f64, killed: bool },
    /// It stands there and answers nobody for as long as it was watched.
    Still { until: f64 },
}

/// A remedy, and how it did on nights that are known.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remedy {
    /// What it is asked for by, from 1: the same from when it was first tried.
    pub number: usize,
    pub change: Change,
    /// The nights it was tried on, and in how many of them the server went down without it and with it.
    pub nights: Vec<Told>,
    pub before: usize,
    pub after: usize,
    /// How likely the server is to go down with it, over all nights.
    pub chance: f64,
    /// When it was done to the real server, in unix seconds, if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<i64>,
}

/// How a copy did that lived what the real machine lived meanwhile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rehearsal {
    /// How many seconds of the real machine's life.
    pub span: f64,
    pub visits: usize,
    /// How many visitors got the answer from the copy they really got.
    pub same: usize,
    /// MiB of memory free at the end: the real machine's, and the copy's.
    pub memory: (u64, u64),
    pub disk: (u64, u64),
    pub good: bool,
}

/// All of a forecast.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Forecast {
    pub id: String,
    pub about: About,
    /// When the night begins, in unix seconds, and how many seconds it is long.
    pub hour: i64,
    pub length: u64,
    /// How far the machine's clocks are ahead of universal time, in seconds.
    pub zone: i64,
    pub basis: Based,
    pub odds: Odds,
    /// In how many nights it went down and came up again by itself.
    #[serde(default)]
    pub stumbled: usize,
    pub when: Option<When>,
    /// What it goes down of, or else stumbles over, the most common first, and in how many nights.
    pub causes: Vec<(Cause, usize)>,
    pub tipping: Option<Tipping>,
    pub nights: Vec<Told>,
    pub remedies: Vec<Remedy>,
    pub rehearsal: Option<Rehearsal>,
    /// What could not be found out, and why: the forecast stands without it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<String>,
    pub cost: Cost,
    #[serde(default)]
    pub kept: Option<Kept>,
    /// Of which forecast these are some nights, lived once more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<Again>,
}

/// Nights of a forecast that new copies have lived once more.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Again {
    pub of: String,
    /// Which of its nights.
    pub nights: Vec<usize>,
    /// How many of them ended as they had before.
    pub alike: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Based {
    /// `nights`, `pace` or `nobody`.
    pub on: String,
    pub nights: usize,
    pub visits: usize,
    pub visitors: u32,
    pub port: u16,
    pub log: Option<String>,
    /// How many are expected in each ten minutes of the night.
    #[serde(default)]
    pub expected: Vec<f32>,
}

/// What it took, for those who want to know.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub captured_ms: f64,
    pub copied_ms: f64,
    pub took: f64,
    /// Hours of machine time lived in it.
    pub hours: f64,
    pub requests: u64,
    pub leaps: u64,
    pub lanes: usize,
}

/// What is told as a forecast goes on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case", tag = "type")]
pub enum Event {
    Began {
        id: String,
        about: About,
        nights: usize,
    },
    Doing {
        what: String,
    },
    Captured {
        ms: f64,
    },
    Based {
        basis: Based,
    },
    Copied {
        copies: usize,
        of: usize,
        ms: f64,
    },
    /// All copies are ready: their nights begin at this hour.
    Dusk {
        hour: i64,
        zone: i64,
        length: u64,
        lanes: usize,
    },
    Night {
        n: usize,
        ago: i64,
        scale: f64,
        visits: usize,
    },
    Left {
        n: usize,
        at: f64,
        memory: u64,
        disk: u64,
        files: u64,
    },
    Ended {
        night: Box<Told>,
        odds: Odds,
    },
    /// The forecast stands. Told again with each thing that is found out after it.
    Known {
        #[serde(skip)]
        forecast: Box<Forecast>,
    },
    Trying {
        number: usize,
        what: String,
        nights: Vec<usize>,
    },
    Tried {
        number: usize,
        n: usize,
        after: Ending,
    },
    Remedy {
        remedy: Box<Remedy>,
    },
    Rehearsing {
        span: f64,
    },
    Rehearsed {
        rehearsal: Rehearsal,
    },
    /// All else is found out: some of the nights in which it went down are lived on.
    After {
        nights: usize,
    },
    Done {
        forecast: Box<Forecast>,
    },
    Failed {
        why: String,
    },
}

pub type Tell = Arc<dyn Fn(Event) + Send + Sync>;

/// The places an access log is usually kept at.
const LOGS: [&str; 8] = [
    "/var/log/nginx/access.log",
    "/var/log/apache2/access.log",
    "/var/log/httpd/access_log",
    "/usr/local/apache2/logs/access_log",
    "/var/log/caddy/access.log",
    "/var/log/access.log",
    "/data/access.log",
    "/app/access.log",
];
/// The most of a log that is read: its end.
const LOG: u64 = 2 << 30;
/// The same of a part that was put away.
const PART: u64 = 1 << 30;
/// The longest a night may take of our time.
const LONGEST: Duration = Duration::from_secs(900);
/// What is said up to so long after the first who got no answer still belongs to why.
const AFTER: Duration = Duration::from_secs(60);
/// How many nights a remedy is tried on, and how many of them at most are nights that went well without it.
const TRIED: usize = 8;
const WELL: usize = 2;
/// In how many nights to see what becomes of it after it went down, all at once, and how much of our time that may take.
const LINGER: usize = 4;
const PATIENCE: Duration = Duration::from_secs(300);

/// Everything the parts of one forecast share.
pub struct Work {
    cluster: Cluster,
    id: String,
    point: Point,
    network: NetworkId,
    lanes: Arc<Semaphore>,
    port: u16,
    length: Duration,
    hour: i64,
    stop: Arc<AtomicBool>,
    tell: Tell,
    /// MiB a copy may come to take.
    size: u64,
    /// Copies that went down and still stand, kept as they are until there is
    /// time to see what becomes of them, and how many there may be.
    stand: Mutex<Vec<(usize, Waiting)>>,
    linger: usize,
}

impl Work {
    fn door(&self, copy: &Waiting) -> Door {
        Door { machine: copy.id.to_string(), address: copy.address, port: self.port }
    }

    /// The night that is being forecast, with these visitors.
    fn night(&self, plan: &Arc<Plan>) -> Asked {
        Asked {
            plan: plan.clone(),
            hour: self.hour,
            length: self.length,
            budget: LONGEST,
            over: Over::Down,
            keep: false,
        }
    }
}

pub fn about(machine: &Machine) -> About {
    let memory = machine.shape.memory.get() >> 20;
    About {
        id: machine.id.to_string(),
        name: if machine.name.is_empty() { machine.id.to_string() } else { machine.name.clone() },
        cpus: machine.shape.cpus,
        memory,
        most_memory: machine.shape.most.and_then(|most| most.memory).map_or(memory, |most| most.get() >> 20),
    }
}

/// Makes a forecast, tells of it in the store as well as by `tell`, and keeps
/// it. It ends early by `stop`, or when somebody asks for that in the store.
pub async fn make(
    cluster: Cluster,
    store: &Store,
    options: Options,
    tell: Tell,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<Forecast> {
    let host = store.hold()?;
    let told = aloud(&host, tell)?;
    let asked = heeds(store, &stop);
    let made = forecast(&cluster, &host, options, &told, stop).await;
    asked.abort();
    if let Err(error) = &made {
        told(Event::Failed { why: format!("{error:#}") });
    }
    made
}

/// Has new copies of the capture that was kept for a forecast live some of its
/// nights once more, and tells of that as of a forecast. The server itself is
/// left alone.
pub async fn again(cluster: Cluster, store: &Store, of: Forecast, stop: Arc<AtomicBool>) -> anyhow::Result<Forecast> {
    let host = store.hold()?;
    let told = aloud(&host, Arc::new(|_| {}))?;
    let asked = heeds(store, &stop);
    let made = once_more(&cluster, &host, &of, &told, stop).await;
    asked.abort();
    match &made {
        Ok(forecast) => told(Event::Done { forecast: Box::new(forecast.clone()) }),
        Err(error) => told(Event::Failed { why: format!("{error:#}") }),
    }
    made
}

/// Tells in the store, to whoever looks there, and to `tell`.
fn aloud(host: &Host, tell: Tell) -> anyhow::Result<Tell> {
    let telling = host.begin()?;
    let keeps = host.store.clone();
    Ok(Arc::new(move |event: Event| {
        // Kept before anybody hears of it, so that they find it.
        if let Event::Known { forecast } | Event::Done { forecast } = &event
            && let Err(error) = keeps.keep(forecast)
        {
            let why = format!("the forecast could not be kept: {error:#}");
            telling.tell(&Event::Doing { what: why.clone() });
            tell(Event::Doing { what: why });
        }
        telling.tell(&event);
        tell(event);
    }))
}

/// Sets `stop` once somebody asks for that in the store.
fn heeds(store: &Store, stop: &Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    let (store, stop) = (store.clone(), stop.clone());
    tokio::spawn(async move {
        while !store.asked_to_stop() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        stop.store(true, Ordering::Relaxed);
    })
}

/// Has the host for what is made under a name from now on. What is left of
/// whoever was ended in the middle goes first: nobody else would remove it.
async fn take(cluster: &Cluster, host: &Host, name: &str) -> anyhow::Result<()> {
    if let Some(left) = host.noted() {
        // It may have come as far as a forecast that was kept, whose nights can be walked into.
        let kept = host.store.get(&left).ok().and_then(|forecast| forecast.kept);
        cluster.clear(&left, None, kept.as_ref().map(|kept| kept.point.as_str())).await;
    }
    host.note(name)
}

/// Makes a forecast. Whatever it made in the cluster is removed again,
/// however it ends: only the capture stays, if it is to be kept.
async fn forecast(
    cluster: &Cluster,
    host: &Host,
    options: Options,
    tell: &Tell,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<Forecast> {
    crate::fit::here()?;
    let machine = cluster.machine(&options.machine).await?;
    let about = about(&machine);
    let id = name_of(&about.name);
    tell(Event::Began { id: id.clone(), about: about.clone(), nights: options.nights });
    if host.noted().is_some() {
        tell(Event::Doing { what: "clearing up after one that was ended in the middle".into() });
    }
    take(cluster, host, &id).await?;
    let result = made(cluster, &options, &machine, about, &id, tell, &stop).await;
    tell(Event::Doing { what: "clearing up".into() });
    let kept = result.as_ref().ok().and_then(|forecast| forecast.kept.as_ref()).map(|kept| kept.point.as_str());
    cluster.clear(&id, None, kept).await;
    if kept.is_some() {
        cluster.forget_older(&machine.id, &id).await;
    }
    let forecast = result?;
    tell(Event::Done { forecast: Box::new(forecast.clone()) });
    Ok(forecast)
}

fn name_of(machine: &str) -> String {
    let (year, month, day, seconds) = civil(crate::now() / 1_000_000_000);
    let _ = year;
    let machine: String = machine.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect();
    format!("{machine}-{month:02}{day:02}-{:02}{:02}{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// The day and the second of it that a unix second is.
pub fn civil(at: i64) -> (i64, i64, i64, i64) {
    let days = at.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let years = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * years + years / 4 - years / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (years + era * 400 + i64::from(month <= 2), month, day, at.rem_euclid(86_400))
}

async fn made(
    cluster: &Cluster,
    options: &Options,
    machine: &Machine,
    about: About,
    id: &str,
    tell: &Tell,
    stop: &Arc<AtomicBool>,
) -> anyhow::Result<Forecast> {
    let started = Instant::now();
    ensure!(
        machine.phase == Phase::Running,
        "{} is {}: only a machine that runs has a night ahead of it",
        about.name,
        machine.phase
    );
    ensure!(
        machine.shape.nets().next().is_some(),
        "{} is on no network: nobody can visit it, so there is nothing to forecast",
        about.name
    );
    let network = cluster.network().await?;
    let doing = |what: &str| tell(Event::Doing { what: what.into() });

    doing("capturing the machine");
    let (point, captured, took) = cluster.capture(&machine.id, id).await?;
    tell(Event::Captured { ms: took.as_secs_f64() * 1e3 });

    // One copy is read in the machine's stead: its log, and what it listens on.
    doing("reading its past in a copy");
    let scout = cluster.copy(&point, &network, id, "scout", None, None).await?;
    cluster.resume(&scout.id).await?;
    let zone = cluster.command(&scout.id, "date +%z").await.ok().and_then(|said| zone(said.words.trim())).unwrap_or(0);
    let port = match options.port {
        Some(port) => port,
        None => listens(cluster, &scout.id).await?,
    };
    let log = find_log(cluster, &scout.id, &options.logs).await;
    let history = past(cluster, &scout.id, &log).await?;
    let _ = cluster.remove(&scout.id).await;

    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    let lanes = options.lanes.unwrap_or_else(|| (processors.saturating_sub(2) / about.cpus.max(1) as usize).max(1));
    doing("making the copies");
    let copying = Instant::now();
    let copies = copies(cluster, &point, &network, id, options.nights, None, tell).await?;
    let copied = copying.elapsed();
    ensure!(!stop.load(Ordering::Relaxed), "stopped");

    // Every copy's night begins at the same moment: just after the last was paused.
    let latest = copies.iter().flatten().map(|copy| copy.hour).max().context("no copy could be made")?;
    // A whole second, as all that is told of the nights counts from it in seconds.
    let hour = ((latest + 200_000_000).div_euclid(1_000_000_000) + 1) * 1_000_000_000;
    let length = options.length.unwrap_or_else(|| until_morning(hour / 1_000_000_000 + zone));
    let host = options.host.clone().unwrap_or_else(|| about.name.clone());
    let (basis, futures) =
        tonight::futures(&history, hour / 1_000_000_000, length, options.nights, &options.check, &host, options.seed);
    let basis = Based {
        on: match basis {
            Basis::Nights(_) => "nights",
            Basis::Pace(_) => "pace",
            Basis::Nobody => "nobody",
        }
        .into(),
        nights: if let Basis::Nights(nights) = basis { nights } else { 0 },
        visits: history.visits.len(),
        visitors: history.visitors,
        port,
        log: log.first().cloned(),
        expected: expected(&futures, length),
    };
    tell(Event::Based { basis: basis.clone() });
    tell(Event::Dusk { hour: hour / 1_000_000_000, zone, length: length.as_secs(), lanes });

    let work = Arc::new(Work {
        cluster: cluster.clone(),
        id: id.into(),
        point,
        network,
        lanes: Arc::new(Semaphore::new(lanes)),
        port,
        length,
        hour,
        stop: stop.clone(),
        tell: tell.clone(),
        size: about.memory,
        stand: Mutex::default(),
        // Each keeps its memory, and the nights that are still to come need theirs.
        linger: if options.linger { LINGER.min(lanes).min(spare(about.memory, lanes)) } else { 0 },
    });
    let nights = play(&work, &futures, copies).await;
    ensure!(!stop.load(Ordering::Relaxed), "stopped");
    let done: Vec<&Told> = nights.iter().filter(|night| night.end != Ending::Lost).collect();
    ensure!(
        !done.is_empty(),
        "no night came to an end: {}",
        nights.iter().find_map(|night| night.words.clone()).unwrap_or_default()
    );

    let cost = |forecast: &mut Forecast| {
        let all = || forecast.nights.iter().chain(forecast.remedies.iter().flat_map(|remedy| &remedy.nights));
        forecast.cost = Cost {
            captured_ms: took.as_secs_f64() * 1e3,
            copied_ms: copied.as_secs_f64() * 1e3,
            took: started.elapsed().as_secs_f64(),
            hours: all().map(|night| night.lived).sum::<f64>() / 3600.0,
            requests: all().map(|night| night.answered + night.failed).sum(),
            leaps: all().map(|night| night.leaps).sum(),
            lanes,
        };
    };
    let mut forecast = Forecast {
        id: id.into(),
        about,
        hour: hour / 1_000_000_000,
        length: length.as_secs(),
        zone,
        basis,
        kept: options.keep.then(|| Kept {
            point: work.point.id.to_string(),
            captured,
            logs: log.clone(),
            check: options.check.clone(),
            host: host.clone(),
            seed: options.seed,
            hours: options.length.map(|length| length.as_secs_f64() / 3600.0),
            tries: options
                .remedies
                .iter()
                .filter_map(
                    |change| if let Change::Command { command } = change { Some(command.clone()) } else { None },
                )
                .collect(),
        }),
        ..come_to(nights)
    };
    cost(&mut forecast);
    tell(Event::Known { forecast: Box::new(forecast.clone()) });

    // What may help, and whether copies can be trusted, are found out side by side.
    let known = forecast.clone();
    let (work, futures, known, log, host) = (&work, &futures, &known, &log, &host);
    let mut finding: FuturesUnordered<BoxFuture<'_, Found>> = FuturesUnordered::new();
    if options.rehearse {
        finding.push(Box::pin(async move { Found::Rehearsal(rehearse(work, &machine.id, captured, log, host).await) }));
    }
    if matches!(known.causes.first(), Some((Cause::Exited, _))) {
        finding.push(Box::pin(async move { Found::Words(overheard(work, futures, known).await) }));
    }
    if options.heal && known.odds.down + known.stumbled > 0 {
        let mut changes = ideas(&known.about, known.causes.first().map(|(cause, _)| cause));
        changes.extend(options.remedies.iter().cloned());
        for (at, change) in changes.into_iter().enumerate() {
            finding.push(Box::pin(async move { Found::Remedy(remedy(work, futures, known, at + 1, change).await) }));
        }
    }
    let mut stand = std::mem::take(&mut *work.stand.lock().unwrap_or_else(PoisonError::into_inner));
    let mut stopped = false;
    loop {
        let Some(found) = finding.next().await else {
            if stand.is_empty() || stop.load(Ordering::Relaxed) {
                stopped |= !stand.is_empty();
                break;
            }
            // The last of it: it takes long, and what helps is what somebody waits for.
            tell(Event::After { nights: stand.len() });
            for (n, copy) in stand.drain(..) {
                finding.push(Box::pin(async move { Found::Then(aftermath(work, n, copy, &futures[n].plan).await) }));
            }
            continue;
        };
        match found {
            Found::Remedy(Ok(remedy)) => {
                tell(Event::Remedy { remedy: Box::new(remedy.clone()) });
                forecast.remedies.push(remedy);
                forecast.remedies.sort_by_key(|remedy| remedy.number);
            }
            Found::Rehearsal(Ok(rehearsal)) => {
                tell(Event::Rehearsed { rehearsal: rehearsal.clone() });
                forecast.rehearsal = Some(rehearsal);
            }
            Found::Words(Ok((n, words))) => forecast.nights[n].words = Some(words),
            Found::Then(Ok((n, then))) => forecast.nights[n].then = Some(then),
            // The forecast stands without them.
            Found::Remedy(Err(_)) | Found::Rehearsal(Err(_)) | Found::Words(Err(_)) | Found::Then(Err(_))
                if stop.load(Ordering::Relaxed) =>
            {
                stopped = true;
                continue;
            }
            Found::Remedy(Err(why)) => miss(&mut forecast, "A remedy could not be tried", &why),
            Found::Rehearsal(Err(why)) => {
                miss(&mut forecast, "Whether a copy does what the real server does could not be checked", &why);
            }
            Found::Words(Err(why)) => miss(&mut forecast, "What it says as it ends could not be heard", &why),
            Found::Then(Err(why)) => miss(&mut forecast, "What becomes of it after that could not be seen", &why),
        }
        cost(&mut forecast);
        tell(Event::Known { forecast: Box::new(forecast.clone()) });
    }
    if stopped {
        // Whoever reads it later was not there.
        forecast.missed.push("It was stopped before all of this was found out.".into());
    }
    cost(&mut forecast);
    Ok(forecast)
}

async fn once_more(
    cluster: &Cluster,
    host: &Host,
    of: &Forecast,
    tell: &Tell,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<Forecast> {
    let started = Instant::now();
    // As many as can be lived side by side: that is what there is to see.
    let chosen = some(&of.nights, of.cost.lanes.clamp(4, 12));
    let count = chosen.len();
    let id = format!("{}-again", of.id);
    tell(Event::Began { id: id.clone(), about: of.about.clone(), nights: count });
    let mut work = later(cluster, host, of, "again", stop.clone()).await?;
    Arc::get_mut(&mut work).context("nobody else has it yet")?.tell = tell.clone();
    let lived = async {
        let kept = of.kept.as_ref().context("the capture this forecast was made from was not kept")?;
        tell(Event::Doing { what: "reading its past in a copy".into() });
        let scout = cluster.copy(&work.point, &work.network, &id, "scout", None, None).await?;
        cluster.resume(&scout.id).await?;
        let history = past(cluster, &scout.id, &kept.logs).await?;
        let _ = cluster.remove(&scout.id).await;
        let (_, futures) =
            tonight::futures(&history, of.hour, work.length, of.nights.len(), &kept.check, &kept.host, kept.seed);
        let futures: Vec<Future> =
            futures.into_iter().enumerate().filter(|(n, _)| chosen.contains(n)).map(|(_, future)| future).collect();
        tell(Event::Doing { what: "making the copies".into() });
        let copying = Instant::now();
        // Set back to the hour the forecast's own nights began at.
        let hour = Some(work.hour - 1_000_000_000);
        let copies = copies(cluster, &work.point, &work.network, &id, count, hour, tell).await?;
        let copied = copying.elapsed();
        ensure!(!stop.load(Ordering::Relaxed), "stopped");
        tell(Event::Based { basis: of.basis.clone() });
        tell(Event::Dusk { hour: of.hour, zone: of.zone, length: of.length, lanes: of.cost.lanes });
        let nights = play(&work, &futures, copies).await;
        ensure!(!stop.load(Ordering::Relaxed), "stopped");
        ensure!(nights.iter().any(|night| night.end != Ending::Lost), "no night came to an end");
        anyhow::Ok((nights, copied))
    };
    let lived = lived.await;
    cluster.clear(&id, None, None).await;
    let (nights, copied) = lived?;
    let cost = Cost {
        captured_ms: of.cost.captured_ms,
        copied_ms: copied.as_secs_f64() * 1e3,
        took: started.elapsed().as_secs_f64(),
        hours: nights.iter().map(|night| night.lived).sum::<f64>() / 3600.0,
        requests: nights.iter().map(|night| night.answered + night.failed).sum(),
        leaps: nights.iter().map(|night| night.leaps).sum(),
        lanes: of.cost.lanes,
    };
    let alike = nights.iter().zip(&chosen).filter(|(night, n)| night.end == of.nights[**n].end).count();
    Ok(Forecast {
        id,
        about: of.about.clone(),
        hour: of.hour,
        length: of.length,
        zone: of.zone,
        basis: of.basis.clone(),
        cost,
        again: Some(Again { of: of.id.clone(), nights: chosen, alike }),
        ..come_to(nights)
    })
}

/// A few nights that stand for all of them: as large a part of them goes down,
/// stumbles, and stays up. In the order of their numbers.
fn some(nights: &[Told], count: usize) -> Vec<usize> {
    let mut all: Vec<usize> = (0..nights.len()).filter(|n| nights[*n].end != Ending::Lost).collect();
    let ends = [Ending::Down, Ending::Stumbled, Ending::Dawn];
    all.sort_by_key(|n| ends.iter().position(|end| *end == nights[*n].end));
    let count = count.min(all.len());
    let mut chosen: Vec<usize> = (0..count).map(|k| all[(2 * k + 1) * all.len() / (2 * count)]).collect();
    chosen.sort_unstable();
    chosen
}

/// What nights come to.
fn come_to(nights: Vec<Told>) -> Forecast {
    let falls: Vec<Duration> = worst(&nights).filter_map(|night| night.at).map(Duration::from_secs_f64).collect();
    let causes = causes(&nights);
    Forecast {
        odds: odds(&nights),
        stumbled: nights.iter().filter(|night| night.end == Ending::Stumbled).count(),
        when: verdict::when(&falls),
        tipping: causes.first().and_then(|(cause, _)| Measure::of(cause)).and_then(|what| tipping(&nights, what)),
        causes,
        nights,
        ..Forecast::default()
    }
}

/// Keeps what could not be found out, and why, once for each reason.
fn miss(forecast: &mut Forecast, what: &str, why: &anyhow::Error) {
    let missed = format!("{what}: {why:#}.");
    if !forecast.missed.contains(&missed) {
        forecast.missed.push(missed);
    }
}

/// What is found out once a forecast stands.
enum Found {
    Remedy(anyhow::Result<Remedy>),
    Rehearsal(anyhow::Result<Rehearsal>),
    /// What it says as it ends by itself, and in which night.
    Words(anyhow::Result<(usize, String)>),
    /// What becomes of it after it went down, and in which night.
    Then(anyhow::Result<(usize, Then)>),
}

/// What becomes of a server that went down and still stands: its copy, left
/// as it was then, lives on until somebody gets an answer, until it ends, or
/// until the night is over.
async fn aftermath(work: &Arc<Work>, n: usize, copy: Waiting, plan: &Arc<Plan>) -> anyhow::Result<(usize, Then)> {
    let _lane = work.lanes.clone().acquire_owned().await;
    ensure!(!work.stop.load(Ordering::Relaxed), "stopped");
    let asked = Asked { over: Over::Back, budget: PATIENCE, ..work.night(plan) };
    let night = lives(work, &copy, asked, |_| {}).await;
    let _ = work.cluster.remove(&copy.id).await;
    let night = night?;
    let killed = night.kernel.iter().any(|(_, words)| words.contains("Killed process"));
    let then = match (night.back, night.came, night.end) {
        (Some(at), ..) => Then::Back { at: tenths(at) },
        (None, Some(Came::Ended), _) => Then::Ended { at: tenths(night.lived), killed },
        (None, Some(Came::Reached | Came::Spent), _) => Then::Still { until: tenths(night.lived) },
        (None, _, End::Unknown(why)) => bail!(why),
        (None, ..) => bail!("it could not be watched for as long as it takes"),
    };
    Ok((n, then))
}

/// What a server says that comes to an end by itself. Nobody can hear it in
/// time lapse: virtax's channel into the machine breaks at the first leap, and
/// the log goes down with the machine. So one copy more lives such a night up
/// to a moment before, and is let go and listened to.
async fn overheard(work: &Arc<Work>, futures: &[Future], known: &Forecast) -> anyhow::Result<(usize, String)> {
    const BEFORE: Duration = Duration::from_secs(12);
    let ended = |night: &&Told| night.end == Ending::Down && night.cause == Some(Cause::Exited);
    let night = known.nights.iter().find(ended).context("no night ended so")?;
    let at = Duration::from_secs_f64(night.at.unwrap_or_default());
    let plan = futures.get(night.n).context("there is no such night")?.plan.clone();
    let _lane = work.lanes.clone().acquire_owned().await;
    room(work.size, &work.stop).await?;
    let set_back = Some(work.hour - 1_000_000_000);
    let copy = work.cluster.copy(&work.point, &work.network, &work.id, "witness", set_back, None).await?;
    let words = async {
        let until = at.saturating_sub(BEFORE);
        let inside = visit::enter(&copy, work.door(&copy), plan, work.hour, until, &work.stop, |_| {}).await?;
        let over = Arc::new(AtomicBool::new(false));
        inside.let_go(&work.cluster, over.clone()).await?;
        let words = work.cluster.overhear(&copy.id, BEFORE * 5).await;
        over.store(true, Ordering::Relaxed);
        words.context("it did not end this time")
    };
    let words = words.await;
    let _ = work.cluster.remove(&copy.id).await;
    Ok((night.n, words?))
}

/// How many come in each ten minutes, over all plausible nights.
fn expected(futures: &[Future], length: Duration) -> Vec<f32> {
    let mut come = vec![0.0; length.as_secs().div_ceil(600).max(1) as usize];
    let last = come.len() - 1;
    for visit in futures.iter().flat_map(|future| &future.plan.visits) {
        come[(visit.at as usize / 600_000).min(last)] += 1.0 / futures.len() as f32;
    }
    come
}

/// From a moment of a machine's own day until it is morning there. A night
/// that is nearly over is not worth a forecast: then it is the next one.
fn until_morning(at: i64) -> Duration {
    const MORNING: i64 = 7 * 3600;
    let left = (MORNING - at).rem_euclid(86_400);
    Duration::from_secs((if left < 4 * 3600 { left + 86_400 } else { left }) as u64)
}

/// How far `date +%z` says a clock is ahead, in seconds.
pub fn zone(said: &str) -> Option<i64> {
    let ahead: i64 = said.parse().ok()?;
    Some((ahead / 100 * 60 + ahead % 100) * 60)
}

/// The port a server's visitors most likely come to: of those it listens on
/// for anybody, a usual one first.
async fn listens(cluster: &Cluster, machine: &virtax::MachineId) -> anyhow::Result<u16> {
    const USUAL: [u16; 9] = [80, 8080, 8000, 3000, 5000, 8888, 4000, 9000, 5173];
    let ports = cluster.ports(machine).await.context("what it listens on cannot be read: say it with --port")?;
    let ports = ports.into_iter().filter_map(|(port, anybody)| anybody.then_some(port));
    let first = ports.min_by_key(|port| (USUAL.iter().position(|usual| usual == port).unwrap_or(USUAL.len()), *port));
    first.context("it listens on no port that visitors could reach: say which with --port")
}

async fn find_log(cluster: &Cluster, machine: &virtax::MachineId, said: &[String]) -> Vec<String> {
    if !said.is_empty() {
        return said.to_vec();
    }
    let looks = LOGS
        .map(|path| format!("[ -s {path} ] && [ ! -c {path} ] && [ ! -p {path} ] && readlink -f {path}"))
        .join("; ");
    // What a program that runs has open by such a name is its log, wherever it keeps it: the longest, if it has several.
    const HELD: &str = "for held in /proc/[0-9]*/fd/*; do readlink \"$held\"; done 2>/dev/null \
        | grep -i 'access[^/]*$' | sort -u | while read -r file; do [ -s \"$file\" ] && [ -f \"$file\" ] && wc -c \"$file\"; done \
        | sort -rn | sed 's/^ *[0-9]* //'";
    let found =
        cluster.command(machine, &format!("{HELD}; {looks}; true")).await.map(|said| said.words).unwrap_or_default();
    found
        .lines()
        .find(|path| path.starts_with('/') && !path.starts_with("/dev/") && !path.starts_with("/proc/"))
        .map(|path| vec![path.to_owned()])
        .unwrap_or_default()
}

/// The parts of a log that were put away, as `logrotate` and its like do every
/// night: those of the last two weeks and a little, the newest first.
async fn put_away(cluster: &Cluster, machine: &virtax::MachineId, log: &str) -> Vec<String> {
    let Some((place, name)) = log.rsplit_once('/') else { return Vec::new() };
    // Not for a name that means something to a shell.
    if !log.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)) {
        return Vec::new();
    }
    let looks = format!("find {place}/ -maxdepth 1 -type f -name '{name}[.-]*' -mtime -16 2>/dev/null; true");
    let found = cluster.command(machine, &looks).await.map(|said| said.words).unwrap_or_default();
    let mut parts: Vec<String> = found.lines().filter(|part| is_part(part, log)).map(str::to_owned).collect();
    parts.sort();
    parts
}

/// Whether a file is a part of this log that was put away: `.1`, `.2.gz`,
/// `-20261231.gz` or `.2026-12-31`, and not a copy or another log.
fn is_part(file: &str, log: &str) -> bool {
    let Some(rest) = file.strip_prefix(log).and_then(|rest| rest.strip_prefix(['.', '-'])) else { return false };
    let rest = rest.strip_suffix(".gz").unwrap_or(rest);
    rest.starts_with(|first: char| first.is_ascii_digit())
        && rest.bytes().all(|byte| byte.is_ascii_digit() || b".-_".contains(&byte))
}

/// Reads the machine's logs, with what was put away of them; `-` is what its command writes.
pub async fn past(cluster: &Cluster, machine: &virtax::MachineId, logs: &[String]) -> anyhow::Result<History> {
    let mut reader = history::Reader::default();
    for log in logs {
        if log == "-" {
            reader.begin(true);
            cluster.written(machine, |bytes, _| reader.read(bytes)).await?;
            continue;
        }
        let mut begun = false;
        cluster
            .read(machine, log, LOG, |bytes, whole| {
                if !std::mem::replace(&mut begun, true) {
                    reader.begin(whole);
                }
                reader.read(bytes);
            })
            .await?;
        for part in put_away(cluster, machine, log).await {
            let (mut all, mut whole) = (Vec::new(), true);
            let take = |bytes: &[u8], from_its_beginning| {
                whole = from_its_beginning;
                all.extend_from_slice(bytes);
            };
            // One that is being put away this very moment is not missed.
            if cluster.read(machine, &part, PART, take).await.is_err() {
                continue;
            }
            reader.begin(whole);
            if !part.ends_with(".gz") {
                reader.read(&all);
            } else if whole {
                let _ = std::io::copy(&mut flate2::read::MultiGzDecoder::new(&all[..]), &mut reader);
            }
        }
    }
    let history = tokio::task::spawn_blocking(move || reader.done()).await?;
    ensure!(
        !history.strange(),
        "its log is in a form that Nightcast does not read: it knows the common and the combined log format. \
         Name another with --log, or say --log /dev/null to have a forecast without visitors"
    );
    Ok(history)
}

/// Makes the copies, a few at a time. A place is empty where one could not be made.
async fn copies(
    cluster: &Cluster,
    point: &Point,
    network: &NetworkId,
    id: &str,
    count: usize,
    hour: Option<i64>,
    tell: &Tell,
) -> anyhow::Result<Vec<Option<Waiting>>> {
    let start = Instant::now();
    let few = Arc::new(Semaphore::new(8));
    let mut making = JoinSet::new();
    for n in 0..count {
        let (cluster, point, network, id, few) =
            (cluster.clone(), point.clone(), network.clone(), id.to_owned(), few.clone());
        making.spawn(async move {
            let _one = few.acquire_owned().await;
            (n, cluster.copy(&point, &network, &id, &format!("night-{n}"), hour, None).await)
        });
    }
    let mut copies: Vec<Option<Waiting>> = vec![None; count];
    let (mut ready, mut refused) = (0, None);
    while let Some(made) = making.join_next().await {
        match made? {
            (n, Ok(copy)) => {
                ready += 1;
                copies[n] = Some(copy);
                tell(Event::Copied { copies: ready, of: count, ms: start.elapsed().as_secs_f64() * 1e3 });
            }
            (_, Err(error)) => refused = Some(error),
        }
    }
    match refused {
        Some(error) if ready == 0 => Err(error),
        _ => Ok(copies),
    }
}

/// How many copies can keep their memory while as many as there are lanes, and one more, live on.
fn spare(size: u64, lanes: usize) -> usize {
    let needed = size * (lanes as u64 + 1) + crate::fit::memory("MemTotal:") / 10;
    (crate::fit::free().saturating_sub(needed) / size.max(1)) as usize
}

/// Waits until this host has room for one more copy to live in: the machines
/// that are real come first.
async fn room(size: u64, stop: &AtomicBool) -> anyhow::Result<()> {
    let spare = size + crate::fit::memory("MemTotal:") / 10;
    for _ in 0..1200 {
        if crate::fit::free() > spare || stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("this server had no {spare} MB of memory left for a copy")
}

/// Has a copy that waits live as it is asked, and take only what the host's own machines leave.
async fn lives(
    work: &Work,
    copy: &Waiting,
    asked: Asked,
    news: impl FnMut(News<'_>) + Send + 'static,
) -> anyhow::Result<Night> {
    let (door, paused, stop) = (work.door(copy), copy.hour, work.stop.clone());
    let night = tokio::task::spawn_blocking(move || -> anyhow::Result<Night> {
        let copy = night::Copy::join(&door, paused)?;
        night::stand_back(copy.monitor());
        Ok(copy.live(&asked, &stop, news))
    });
    night.await?
}

/// Lives one night in a copy that waits, and removes the copy. If it is told
/// as which night, everybody hears on the way what the copy has left.
async fn lived(work: &Arc<Work>, copy: Waiting, asked: Asked, telling: Option<usize>) -> anyhow::Result<Night> {
    let tell = work.tell.clone();
    let mut last = (f64::NEG_INFINITY, 0);
    let mut killed = f64::NEG_INFINITY;
    let news = move |news: News<'_>| {
        let (at, sample) = match news {
            News::Sample(at, sample) => (at.as_secs_f64(), sample),
            News::Kernel(at, words) => {
                if words.contains("Killed process") {
                    killed = at.as_secs_f64();
                }
                return;
            }
        };
        let (memory, disk, files) = left(sample);
        // Every few minutes, and whenever much has changed. What is free
        // because the server is no more is nothing it has left.
        if let Some(n) = telling
            && at > killed + 60.0
            && (at >= last.0 + 240.0 || memory.abs_diff(last.1) * 25 > sample.memory >> 10)
        {
            last = (at, memory);
            tell(Event::Left { n, at, memory, disk, files });
        }
    };
    let mut night = lives(work, &copy, asked, news).await;
    let cluster = work.cluster.clone();
    if let Ok(night) = &mut night
        && let End::Down { at, how } = night.end
        && !matches!(verdict::cause(night, at, at + AFTER, how), Cause::Memory { .. } | Cause::Exited)
    {
        night.last_words = cluster.last_words(&copy.id).await;
        // It was let go to be asked.
        let _ = cluster.pause(&copy.id).await;
    }
    if let (Some(n), Ok(night)) = (telling, &night)
        && matches!(night.end, End::Down { .. })
        && night.came != Some(Came::Ended)
    {
        let mut stand = work.stand.lock().unwrap_or_else(PoisonError::into_inner);
        if stand.len() < work.linger {
            stand.push((n, Waiting { hour: work.hour + night.lived.as_nanos() as i64, ..copy }));
            return Ok(night.clone());
        }
    }
    tokio::spawn(async move { cluster.remove(&copy.id).await });
    night
}

/// Seconds, to a tenth.
fn tenths(at: Duration) -> f64 {
    (at.as_secs_f64() * 10.0).round() / 10.0
}

fn left(sample: &Sample) -> (u64, u64, u64) {
    (
        Measure::Memory.left(sample).unwrap_or_default(),
        Measure::Disk.left(sample).unwrap_or_default(),
        Measure::Files.left(sample).unwrap_or_default(),
    )
}

/// What a copy had left through its night: every five minutes and the least
/// it came to in between, and every half second for the last two minutes
/// before it went down.
fn thinned(samples: &[(Duration, Sample)], fell: Option<Duration>) -> Vec<(f64, u64, u64, u64)> {
    const STEP: f64 = 285.0;
    let mut kept: Vec<(f64, u64, u64, u64)> = Vec::new();
    let (mut files, mut lowest) = (0, None::<(f64, u64, u64, u64)>);
    let mut last = f64::NEG_INFINITY;
    let close = fell.map_or(f64::INFINITY, |fell| fell.as_secs_f64() - 120.0);
    let past = fell.map_or(f64::INFINITY, |fell| fell.as_secs_f64() + 60.0);
    for (at, sample) in samples {
        let at = (at.as_secs_f64() * 10.0).round() / 10.0;
        let (memory, disk, more) = left(sample);
        if sample.whole {
            files = more;
        }
        let one = (at, memory, disk, files);
        if at < last + if (close..past).contains(&at) { 0.5 } else { STEP } {
            if lowest.is_none_or(|(_, least, ..)| memory < least) {
                lowest = Some(one);
            }
            continue;
        }
        // Only a dip is worth a word of its own: lower than what is before and after it.
        if let Some(low) = lowest.take()
            && kept.last().is_none_or(|(_, before, ..)| low.1 * 50 < before * 49)
            && low.1 * 50 < memory * 49
        {
            kept.push(low);
        }
        kept.push(one);
        last = at;
    }
    kept
}

fn told(n: usize, future: &Future, night: anyhow::Result<Night>) -> Told {
    let mut told = Told {
        n,
        ago: future.ago,
        scale: (future.scale * 100.0).round() / 100.0,
        visits: future.plan.visits.len(),
        ..Told::default()
    };
    let night = match night {
        Ok(night) => night,
        Err(error) => {
            told.words = Some(format!("{error:#}"));
            return told;
        }
    };
    let stumble = night.stumbles.first();
    let (end, fell) = match (&night.end, stumble) {
        (End::Down { at, how }, _) => (Ending::Down, Some((*at, *at + AFTER, *how))),
        (End::Dawn, Some(stumble)) => (Ending::Stumbled, Some((stumble.at, stumble.back, stumble.how))),
        (End::Dawn, None) => (Ending::Dawn, None),
        (End::Unknown(why), _) => {
            told.words = Some(why.clone());
            (Ending::Lost, None)
        }
    };
    told.end = end;
    if let Some((at, until, how)) = fell {
        told.at = Some(tenths(at));
        told.back = (end == Ending::Stumbled).then(|| tenths(until));
        let cause = verdict::cause(&night, at, until, how);
        told.growth = matches!(cause, Cause::Memory { .. }).then(|| verdict::growth(&night, at, until)).flatten();
        told.cause = Some(cause);
        // The program's own words first: the kernel's are only asked for when there are none.
        told.words = night.last_words.clone().or_else(|| verdict::complaint(&night, at, until).map(str::to_owned));
    }
    told.left = thinned(&night.samples, fell.map(|(at, ..)| at));
    if end == Ending::Down
        && let Some(at) = told.at
        && matches!(told.cause, Some(Cause::Memory { .. }))
    {
        // What came free when the server was gone is nothing it had left.
        let last = told
            .left
            .iter()
            .enumerate()
            .filter(|(_, (when, ..))| *when >= at - 120.0)
            .min_by_key(|(_, (_, memory, ..))| *memory);
        let last = last.map_or(told.left.len(), |(last, _)| last + 1);
        told.left.truncate(last);
    }
    told.answered = night.answered;
    told.failed = night.failed;
    told.longest = night.longest.1.as_millis() as u64;
    told.longest_at = tenths(night.longest.0);
    told.lived = night.lived.saturating_sub(night.joined).as_secs_f64();
    told.took = night.took.as_secs_f64();
    told.waited = night.waited.as_secs_f64();
    told.leaps = night.leaps;
    told.lost = night.lost;
    told
}

/// What is shared by copies of a capture that was kept for a forecast, made
/// under a name of their own.
pub async fn later(
    cluster: &Cluster,
    host: &Host,
    forecast: &Forecast,
    name: &str,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<Arc<Work>> {
    crate::fit::here()?;
    let kept = forecast.kept.as_ref().context("the capture this forecast was made from was not kept")?;
    let point = cluster.point(&kept.point).await.context("the capture this forecast was made from is gone")?;
    let id = format!("{}-{name}", forecast.id);
    take(cluster, host, &id).await?;
    Ok(Arc::new(Work {
        cluster: cluster.clone(),
        id,
        point,
        network: cluster.network().await?,
        lanes: Arc::new(Semaphore::new(forecast.cost.lanes.max(1))),
        port: forecast.basis.port,
        length: Duration::from_secs(forecast.length),
        hour: forecast.hour * 1_000_000_000,
        stop,
        tell: Arc::new(|_| {}),
        size: forecast.about.memory,
        stand: Mutex::default(),
        linger: 0,
    }))
}

/// Has copies of a forecast's capture live other nights than it did.
pub async fn live_these(work: &Arc<Work>, futures: &[Future]) -> Vec<Told> {
    // Set back to the hour the forecast's own nights began at, as remedies are.
    let mut copies = Vec::new();
    for n in 0..futures.len() {
        let (hour, name) = (work.hour - 1_000_000_000, format!("exam-{n}"));
        copies.push(work.cluster.copy(&work.point, &work.network, &work.id, &name, Some(hour), None).await.ok());
    }
    let nights = play(work, futures, copies).await;
    work.cluster.clear(&work.id, None, None).await;
    nights
}

/// Has a copy live all that the real machine has lived since a forecast, and compares the two.
pub async fn check(
    cluster: &Cluster,
    host: &Host,
    forecast: &Forecast,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<Rehearsal> {
    let machine = cluster.machine(&forecast.about.id).await?;
    let (then, now) = (forecast.about.memory, about(&machine).memory);
    let done = forecast.remedies.iter().filter_map(|remedy| Some((remedy.done?, remedy))).max_by_key(|(at, _)| *at);
    if let Some((at, remedy)) = done {
        let (what, when) = (crate::tell::named(&remedy.change), crate::tell::clock(at + forecast.zone));
        bail!(
            "since {when} it is another server than the one that was forecast: {what}. A new forecast says how it does"
        );
    }
    ensure!(
        then == now,
        "it has {now} MB of memory now and had {then} MB when it was forecast: there is nothing to compare"
    );
    let work = later(cluster, host, forecast, "check", stop).await?;
    let kept = forecast
        .kept
        .as_ref()
        .filter(|kept| kept.captured > 0)
        .context("it is not known when this forecast's capture was made")?;
    let found = rehearse(&work, &machine.id, kept.captured, &kept.logs, &kept.host).await;
    cluster.clear(&work.id, None, None).await;
    found
}

/// Lives every night, as many at once as there are lanes.
async fn play(work: &Arc<Work>, futures: &[Future], copies: Vec<Option<Waiting>>) -> Vec<Told> {
    let nights: Arc<Mutex<Vec<Told>>> = Arc::default();
    let mut playing = JoinSet::new();
    for (n, (future, copy)) in futures.iter().cloned().zip(copies).enumerate() {
        let (work, nights) = (work.clone(), nights.clone());
        playing.spawn(async move {
            let _lane = work.lanes.clone().acquire_owned().await;
            let room = room(work.size, &work.stop).await;
            let night = match copy {
                _ if room.is_err() => Err(room.unwrap_err()),
                Some(copy) if !work.stop.load(Ordering::Relaxed) => {
                    (work.tell)(Event::Night {
                        n,
                        ago: future.ago,
                        scale: future.scale,
                        visits: future.plan.visits.len(),
                    });
                    lived(&work, copy, work.night(&future.plan), Some(n)).await
                }
                Some(_) => Err(anyhow::anyhow!("stopped")),
                None => Err(anyhow::anyhow!("its copy could not be made")),
            };
            let told = told(n, &future, night);
            let mut nights = nights.lock().unwrap_or_else(PoisonError::into_inner);
            nights.push(told.clone());
            let odds = odds(&nights);
            (work.tell)(Event::Ended { night: Box::new(told), odds });
        });
    }
    while playing.join_next().await.is_some() {}
    let mut nights = std::mem::take(&mut *nights.lock().unwrap_or_else(PoisonError::into_inner));
    nights.sort_by_key(|night| night.n);
    nights
}

pub fn odds(nights: &[Told]) -> Odds {
    let down = nights.iter().filter(|night| night.end == Ending::Down).count();
    Odds::of(down, nights.iter().filter(|night| night.end != Ending::Lost).count())
}

/// The nights that say what there is to be afraid of: those it goes down in,
/// or those in which it only stumbles when it never does.
pub fn worst(nights: &[Told]) -> impl Iterator<Item = &Told> {
    let down = nights.iter().any(|night| night.end == Ending::Down);
    let worst = if down { Ending::Down } else { Ending::Stumbled };
    nights.iter().filter(move |night| night.end == worst)
}

fn causes(nights: &[Told]) -> Vec<(Cause, usize)> {
    let mut causes: Vec<(Cause, usize)> = Vec::new();
    for cause in worst(nights).filter_map(|night| night.cause.as_ref()) {
        match causes.iter_mut().find(|(known, _)| known.like(cause)) {
            Some((known, count)) => {
                *count += 1;
                if matches!(cause, Cause::Memory { killed: true, .. }) {
                    *known = cause.clone();
                }
            }
            None => causes.push((cause.clone(), 1)),
        }
    }
    causes.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    causes
}

fn tipping(nights: &[Told], what: Measure) -> Option<Tipping> {
    let fell: Vec<usize> = worst(nights).map(|night| night.n).collect();
    let nights: Vec<Course> = nights
        .iter()
        .filter(|night| night.end != Ending::Lost)
        .map(|night| {
            let samples = night
                .left
                .iter()
                .map(|(at, memory, disk, files)| {
                    let sample = Sample {
                        memory_available: memory << 10,
                        disk: u64::from(*disk > 0),
                        disk_free: disk << 10,
                        files_most: u32::try_from(*files).unwrap_or(u32::MAX),
                        whole: true,
                        ..Sample::default()
                    };
                    (Duration::from_secs_f64(*at), sample)
                })
                .collect();
            Course { samples, fell: night.at.filter(|_| fell.contains(&night.n)).map(Duration::from_secs_f64) }
        })
        .collect();
    verdict::tipping(&nights, what)
}

/// What is worth trying, by what it went down of.
fn ideas(about: &About, cause: Option<&Cause>) -> Vec<Change> {
    let mut ideas = Vec::new();
    if matches!(cause, Some(Cause::Memory { .. })) && about.most_memory > about.memory {
        let more = (about.memory * 3 / 2).next_multiple_of(128).min(about.most_memory);
        ideas.push(Change::Memory { mib: more });
    }
    ideas.push(Change::Restart);
    ideas
}

/// Tries a change on nights that are known: those that went wrong first, and
/// some that did not, to see that it does no harm.
async fn remedy(
    work: &Arc<Work>,
    futures: &[Future],
    known: &Forecast,
    number: usize,
    change: Change,
) -> anyhow::Result<Remedy> {
    // Falling over and getting up again is what a remedy is to mend as well.
    let bad = |night: &Told| matches!(night.end, Ending::Down | Ending::Stumbled);
    let well = known.nights.iter().filter(|night| night.end == Ending::Dawn);
    let few = well.clone().count().min(WELL);
    let picked: Vec<&Told> =
        known.nights.iter().filter(|night| bad(night)).take(TRIED - few).chain(well.take(few)).collect();
    (work.tell)(Event::Trying {
        number,
        what: crate::tell::capital(&crate::tell::named(&change)),
        nights: picked.iter().map(|night| night.n).collect(),
    });
    let mut trying = JoinSet::new();
    for night in &picked {
        let (work, future, change, n) = (work.clone(), futures[night.n].clone(), change.clone(), night.n);
        trying.spawn(async move {
            let _lane = work.lanes.clone().acquire_owned().await;
            // Made only now, it is set back to the hour the others began at.
            // One that was started anew joins its night where it is by now.
            let set = work.hour - 1_000_000_000;
            let night = async {
                room(if let Change::Memory { mib } = change { mib } else { work.size }, &work.stop).await?;
                ensure!(!work.stop.load(Ordering::Relaxed), "stopped");
                let copy = work
                    .cluster
                    .copy(
                        &work.point,
                        &work.network,
                        &work.id,
                        &format!("remedy-{number}-{n}"),
                        Some(set),
                        Some(&change),
                    )
                    .await?;
                lived(&work, copy, work.night(&future.plan), None).await
            };
            let told = told(n, &future, night.await);
            (work.tell)(Event::Tried { number, n, after: told.end });
            told
        });
    }
    let mut nights = Vec::new();
    while let Some(told) = trying.join_next().await {
        nights.push(told?);
    }
    // What a few of them came to says little.
    ensure!(!work.stop.load(Ordering::Relaxed), "stopped");
    nights.sort_by_key(|night| night.n);
    let told: Vec<&Told> = nights.iter().filter(|night| night.end != Ending::Lost).collect();
    ensure!(
        !told.is_empty(),
        "{}",
        nights.iter().find_map(|night| night.words.clone()).unwrap_or_else(|| "no night of it came to an end".into())
    );
    let was: BTreeMap<usize, &Told> = picked.iter().map(|night| (night.n, *night)).collect();
    let pairs: Vec<(Ending, Ending)> =
        told.iter().filter_map(|night| Some((was.get(&night.n)?.end, night.end))).collect();
    Ok(Remedy {
        number,
        change,
        before: told.iter().filter(|night| was.get(&night.n).is_some_and(|was| bad(was))).count(),
        after: told.iter().filter(|night| bad(night)).count(),
        chance: with(&pairs, known.odds.down, known.stumbled, known.odds.of),
        nights,
        done: None,
    })
}

/// The chance to go down with a remedy, by how the nights it was tried in
/// ended without it and with it. It is the chance the forecast gives, of going
/// down and not of stumbling, and each kind of night counts for as many as
/// there are of it: those that went wrong are tried more often than they come.
fn with(pairs: &[(Ending, Ending)], down: usize, stumbled: usize, of: usize) -> f64 {
    let still = |was: Ending| {
        let (fell, all) = pairs
            .iter()
            .filter(|(before, _)| *before == was)
            .fold((0, 0), |(fell, all), (_, after)| (fell + usize::from(*after == Ending::Down), all + 1));
        (all > 0).then(|| fell as f64 / all as f64)
    };
    let part = |many: usize| many as f64 / of.max(1) as f64;
    part(down) * still(Ending::Down).unwrap_or(1.0)
        + part(stumbled) * still(Ending::Stumbled).unwrap_or(0.0)
        + part(of.saturating_sub(down + stumbled)) * still(Ending::Dawn).unwrap_or(0.0)
}

/// Has a copy of the first capture live what the real machine has lived
/// since, with the visitors who really came, and compares the two.
async fn rehearse(
    work: &Arc<Work>,
    machine: &virtax::MachineId,
    from: i64,
    log: &[String],
    host: &str,
) -> anyhow::Result<Rehearsal> {
    // A copy says how it is once a minute: a check of less than that has nothing to go by.
    while crate::now() - from < 90_000_000_000 && !work.stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let _lane = work.lanes.clone().acquire_owned().await;
    ensure!(!work.stop.load(Ordering::Relaxed), "stopped");
    let (now, until, _) = work.cluster.capture(machine, &work.id).await?;
    let span = Duration::from_nanos((until - from).max(0) as u64);
    (work.tell)(Event::Rehearsing { span: span.as_secs_f64() });
    let real = work.cluster.copy(&now, &work.network, &work.id, "now", None, None).await?;
    let (door, paused) = (work.door(&real), real.hour);
    let truth = tokio::task::spawn_blocking(move || night::Copy::join(&door, paused)?.look()).await??;
    ensure!(truth.up >= span, "the server was started anew meanwhile: there is nothing to compare");
    work.cluster.resume(&real.id).await?;
    let history = past(&work.cluster, &real.id, log).await?;
    let _ = work.cluster.remove(&real.id).await;

    // It begins a moment later than the capture, as every copy does.
    let begins = from + 1_000_000_000;
    let plan = tonight::again(&history, begins.div_euclid(1_000_000_000), until.div_euclid(1_000_000_000), "", host);
    let expected: Vec<u16> = plan_statuses(&history, begins.div_euclid(1_000_000_000), until.div_euclid(1_000_000_000));
    let plan = Arc::new(plan);
    let copy = work.cluster.copy(&work.point, &work.network, &work.id, "again", Some(from), None).await?;
    let hour = begins.div_euclid(1_000_000_000) * 1_000_000_000;
    let length = Duration::from_nanos((until - hour).max(0) as u64);
    let night =
        lived(work, copy, Asked { hour, length, over: Over::Never, keep: true, ..work.night(&plan) }, None).await?;
    // It was stopped, or took too long: that says nothing of whether copies can be trusted.
    if let End::Unknown(why) = &night.end {
        bail!("{why}");
    }
    let as_really = |reply: &&night::Kept| match (reply.visit, reply.heard) {
        (Some(visit), Heard::Status(status)) => expected.get(visit as usize) == Some(&status),
        _ => false,
    };
    let same = night.replies.iter().filter(as_really).count();
    let (_, last) = night.samples.last().context("the copy said nothing of itself")?;
    let memory = (truth.memory_available >> 10, last.memory_available >> 10);
    let disk = (truth.disk_free >> 10, last.disk_free >> 10);
    let near = |real: u64, copy: u64, all: u64| real.abs_diff(copy) * 100 <= all * 10;
    let good = night.end == End::Dawn
        && near(memory.0, memory.1, truth.memory >> 10)
        && near(disk.0, disk.1, truth.disk >> 10)
        && same * 100 >= plan.visits.len() * 98;
    Ok(Rehearsal { span: span.as_secs_f64(), visits: plan.visits.len(), same, memory, disk, good })
}

fn plan_statuses(history: &History, from: i64, until: i64) -> Vec<u16> {
    // Who had the page already was told so, and who asked for a part got one. A visitor of ours asks for all of it.
    let plain = |status| if matches!(status, 206 | 304) { 200 } else { status };
    history.visits.iter().filter(|visit| (from..until).contains(&visit.at)).map(|visit| plain(visit.status)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_nights_stand_for_all_of_them() {
        let end = |n: usize| match n % 4 {
            1 | 3 => Ending::Down,
            0 => Ending::Stumbled,
            _ => Ending::Dawn,
        };
        let nights: Vec<Told> = (0..24).map(|n| Told { n, end: end(n), ..Told::default() }).collect();
        let chosen = some(&nights, 6);
        let of = |end| chosen.iter().filter(|n| nights[**n].end == end).count();
        assert_eq!((chosen.len(), of(Ending::Down)), (6, 3));
        assert!(of(Ending::Stumbled) > 0 && of(Ending::Dawn) > 0);
        assert!(chosen.windows(2).all(|two| two[0] < two[1]));
        assert_eq!(some(&nights[..2], 6), [0, 1]);
        assert!(some(&[], 6).is_empty());
    }

    #[test]
    fn a_night_ends_when_it_is_seven_there() {
        let hours = |at: i64| until_morning(1_798_675_200 + at * 3600).as_secs() / 3600;
        assert_eq!([hours(0), hours(3), hours(4), hours(7), hours(19), hours(22)], [7, 4, 27, 24, 12, 9]);
    }

    #[test]
    fn a_part_of_a_log_that_was_put_away_is_known_by_its_name() {
        let log = "/var/log/nginx/access.log";
        for part in [".1", ".2.gz", "-20261231", "-20261231.gz", ".2026-12-31.gz"] {
            assert!(is_part(&format!("{log}{part}"), log), "{part}");
        }
        for other in ["", ".bak", ".json", ".1.bak", ".gz", "-old"] {
            assert!(!is_part(&format!("{log}{other}"), log), "{other}");
        }
    }

    #[test]
    fn a_remedy_is_given_the_odds_the_forecast_gives() {
        use Ending::{Dawn, Down, Stumbled};
        // It changes nothing: 12 of 24 nights go down without it, and with it.
        let same = [(Down, Down), (Down, Down), (Stumbled, Stumbled), (Dawn, Dawn)];
        assert_eq!(with(&same, 12, 6, 24), 0.5);
        // It saves every second night that went down, and harms every second that was well.
        let half = [(Down, Dawn), (Down, Down), (Dawn, Down), (Dawn, Dawn)];
        assert_eq!(with(&half, 12, 6, 24), 0.375);
        assert_eq!(with(&[], 12, 0, 24), 0.5);
    }

    #[test]
    fn days_are_told_as_calendars_do() {
        assert_eq!(civil(0), (1970, 1, 1, 0));
        assert_eq!(civil(951_782_400 + 5), (2000, 2, 29, 5));
        assert_eq!(civil(1_798_761_599), (2026, 12, 31, 86_399));
        assert_eq!([zone("+0100"), zone("-0330"), zone("UTC")], [Some(3600), Some(-12_600), None]);
    }
}
