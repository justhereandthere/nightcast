//! Servers to forecast, for whoever has none at hand: each small and real,
//! with a long past, people who go on visiting it, and one ordinary mistake.
//!
//! The visitors are real: a third of those who came to NASA's web server in
//! July 1995, moved to today (`demo/visitors/make.js`). The past is real too.
//! The server is set back to when it was last started and lives all that has
//! been since, in the same time lapse a forecast is made with, until its clock
//! is right again.

use std::collections::HashSet;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::Context;
use virtax::MachineId;

use crate::cluster::Cluster;
use crate::crowd::{self, Plan, Visit};
use crate::history::{History, Past};
use crate::night::{self, Asked, Door, End, News, Over};
use crate::{forecast, now, tonight};

const VISITORS: &[u8] = include_bytes!("../../demo/visitors/visitors.gz");
const SHOP: &str = include_str!("../../demo/shop/shop.js");
const TILL: &str = include_str!("../../demo/till/till.js");
const DAY: i64 = 86_400;
/// Where the demo's programs listen.
const PORT: u16 = 8080;
/// How many days the visitors came for, and which of them is the day the demo is made.
const DAYS: i64 = 27;
const TODAY: i64 = 14;

/// Run in it: ends when its program answers.
const OPENS: &str = "NODE_OPTIONS= node -e '\
    const t = setInterval(() => fetch(\"http://127.0.0.1:8080/up\").then(() => clearInterval(t), () => {}), 50)'";

/// How many pages the shop has kept at three when its backup is a close call.
const CLOSE: usize = 26_200;

/// How long it is until the shop's next backup that anybody has the time to
/// forecast: one that is minutes away comes while the demo is still being made.
fn backup(made: i64, zone: i64) -> i64 {
    const SOON: i64 = 6 * 60;
    (3 * 3600 - made - zone - SOON).rem_euclid(DAY) + SOON
}

/// Everybody who comes to town, over and over.
pub struct Town {
    /// Seconds after the first midnight, who, and which page.
    visits: Vec<(u32, u32, u32)>,
    people: u32,
    pages: Arc<Vec<String>>,
    /// The first midnight, in unix seconds.
    first: i64,
}

impl Town {
    /// `made` is when the demo was made, `zone` how far its clocks are ahead.
    pub fn new(made: i64, zone: i64) -> anyhow::Result<Self> {
        let mut text = String::new();
        flate2::read::GzDecoder::new(VISITORS).read_to_string(&mut text)?;
        let (mut at, mut people, mut pages) = (0, 0, 0);
        let mut visits = Vec::with_capacity(700_000);
        for line in text.lines() {
            let mut numbers = line.split(' ').map(str::parse::<u32>);
            let mut number =
                || numbers.next().context("the visitors end in the middle")?.context("the visitors are no numbers");
            let (later, who, page) = (number()?, number()?, number()?);
            at += later;
            people = people.max(who + 1);
            pages = pages.max(page + 1);
            visits.push((at, who, page));
        }
        let pages = (0..pages).map(|page| if page == 0 { "/".into() } else { format!("/item/{}", page - 1) }).collect();
        let midnight = (made + zone).div_euclid(DAY) * DAY - zone;
        Ok(Self { visits, people, pages: Arc::new(pages), first: midnight - TODAY * DAY })
    }

    /// Who comes between two moments, by unix seconds.
    pub fn between(&self, from: i64, until: i64) -> Vec<(i64, u32, u32)> {
        let mut found = Vec::new();
        let span = DAYS * DAY;
        for round in (from - self.first).div_euclid(span)..=(until - self.first).div_euclid(span) {
            let zero = self.first + round * span;
            let begin = self.visits.partition_point(|(at, ..)| zero + i64::from(*at) < from);
            let end = self.visits.partition_point(|(at, ..)| zero + i64::from(*at) < until);
            let strangers = u32::try_from(round.rem_euclid(1000)).unwrap_or_default() * self.people;
            found.extend(
                self.visits[begin..end].iter().map(|(at, who, page)| (zero + i64::from(*at), who + strangers, *page)),
            );
        }
        found
    }

    /// The nights to come that a server's log cannot know yet: how many days
    /// ahead each is, and who comes in it, from this hour on.
    pub fn unseen(&self, hour: i64, length: u64) -> Vec<(i64, Arc<Plan>)> {
        let length = length as i64;
        let left = (self.first + DAYS * DAY - hour - length).div_euclid(DAY);
        (0..=left)
            .map(|ahead| (ahead, hour + ahead * DAY))
            .map(|(ahead, from)| (ahead, Arc::new(self.plan(from, from + length))))
            .collect()
    }

    /// What the shop's log says of everybody who came before a moment.
    pub fn known(&self, until: i64) -> History {
        let from = self.first.max(until - 16 * DAY);
        let visits = self.between(from, until).into_iter().map(|(at, who, page)| Past { at, who, page, status: 200 });
        History { visits: visits.collect(), pages: self.pages.to_vec(), ..History::default() }
    }

    /// How long ago the shop was last started, for its backup in `backup`
    /// seconds to be a close call: by then it will have kept `CLOSE` pages, if
    /// tonight goes as it is most likely to. In the morning a whole day of
    /// visitors is still to come, and it was started later than in the evening.
    fn close(&self, made: i64, backup: i64) -> i64 {
        let mut come = self.come(made, backup, 1);
        come.sort_unstable();
        let before = CLOSE.saturating_sub(come[come.len() / 2]);
        // Back from now, until as many pages were asked for as are missing.
        let mut kept = HashSet::new();
        let visits = self.between(made - 7 * DAY, made);
        let first = visits.iter().rev().find(|(_, who, page)| {
            kept.insert((who, page));
            kept.len() >= before
        });
        first.map_or(DAY, |(at, ..)| made - at).max(3600)
    }

    /// How many pages the shop keeps from now until its backup, in each of 49 plausible nights.
    fn come(&self, made: i64, backup: i64, seed: u64) -> Vec<usize> {
        let length = Duration::from_secs(backup as u64);
        let (_, futures) = tonight::futures(&self.known(made), made, length, 49, "", "", seed);
        let kept = |plan: &Plan| plan.visits.iter().map(|visit| (visit.who, visit.page)).collect::<HashSet<_>>().len();
        futures.iter().map(|one| kept(&one.plan)).collect()
    }

    fn plan(&self, from: i64, until: i64) -> Plan {
        let visits = self
            .between(from, until)
            .into_iter()
            .map(|(at, who, page)| Visit { at: ((at - from) * 1000) as u32, who, page })
            .collect();
        Plan { visits, pages: self.pages.clone(), check: "/up".into(), host: "shop".into() }
    }

    /// What a server they came to would have written down.
    fn log(&self, from: i64, until: i64, zone: i64) -> Vec<u8> {
        use std::io::Write;
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let mut log = Vec::new();
        for (at, who, page) in self.between(from, until) {
            let (year, month, day, second) = forecast::civil(at + zone);
            let _ = writeln!(
                log,
                "{} - - [{day:02}/{}/{year}:{:02}:{:02}:{:02} {}{:02}{:02}] \"GET {} HTTP/1.1\" 200 {} \"-\" \"-\"",
                crowd::address(who),
                MONTHS[month as usize - 1],
                second / 3600,
                second / 60 % 60,
                second % 60,
                if zone < 0 { '-' } else { '+' },
                zone.abs() / 3600,
                zone.abs() / 60 % 60,
                self.pages[page as usize],
                6100 + page % 700,
            );
        }
        log
    }
}

/// What is wrong with a demo's server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Fault {
    /// A shop whose backup at three needs more memory by the day. Tonight is a close call.
    Backup,
    /// A till whose bank's certificate runs out at 02:14. Nothing about it looks wrong before.
    Certificate,
}

/// What a demo is asked to be.
pub struct Wanted {
    pub name: String,
    pub fault: Fault,
    /// The time zone it is in, such as Africa/Lagos.
    pub zone: String,
    /// How long it has been up, with visitors, since it was last started.
    /// When not said: long enough for its next backup to be a close call.
    pub aged: Option<Duration>,
    /// How many orders the shop has had before, all of which its backup reads.
    pub orders: u32,
}

/// A place where it is evening by now: the night of a server there is near,
/// and takes minutes to forecast and not half an hour.
pub fn evening(now: i64) -> &'static str {
    // By the hours they are ahead of universal time in winter.
    const PLACES: [(i64, &str); 24] = [
        (-11, "Pacific/Pago_Pago"),
        (-10, "Pacific/Honolulu"),
        (-9, "America/Anchorage"),
        (-8, "America/Los_Angeles"),
        (-7, "America/Denver"),
        (-6, "America/Mexico_City"),
        (-5, "America/New_York"),
        (-4, "America/Halifax"),
        (-3, "America/Sao_Paulo"),
        (-2, "America/Noronha"),
        (-1, "Atlantic/Azores"),
        (0, "Europe/London"),
        (1, "Africa/Lagos"),
        (2, "Africa/Johannesburg"),
        (3, "Africa/Nairobi"),
        (4, "Asia/Dubai"),
        (5, "Asia/Karachi"),
        (6, "Asia/Dhaka"),
        (7, "Asia/Bangkok"),
        (8, "Asia/Singapore"),
        (9, "Asia/Tokyo"),
        (10, "Australia/Brisbane"),
        (11, "Pacific/Noumea"),
        (12, "Pacific/Auckland"),
    ];
    const HALF_PAST_NINE: i64 = 21 * 3600 + 1800;
    let far = |(ahead, _): &&(i64, &str)| {
        let off = ((now + ahead * 3600).rem_euclid(DAY) - HALF_PAST_NINE).abs();
        off.min(DAY - off)
    };
    PLACES.iter().min_by_key(far).map_or("UTC", |(_, place)| place)
}

/// Makes a server with a past; none at all when that fails, or `stop` is set
/// before it is ready.
pub async fn open(
    cluster: &Cluster,
    wanted: &Wanted,
    stop: &Arc<AtomicBool>,
    say: impl Fn(&str),
    far: impl Fn(u64, u64),
) -> anyhow::Result<MachineId> {
    say("getting its image, node:24-slim");
    let orders = wanted.orders.to_string();
    let (file, program, env): (_, _, &[_]) = match wanted.fault {
        // As in many a real server, somebody let the program grow larger than the machine is.
        Fault::Backup => (
            "/app/shop.js",
            SHOP,
            &[
                ("TZ", wanted.zone.as_str()),
                ("ORDERS", &orders),
                ("NODE_OPTIONS", "--no-warnings --max-old-space-size=448"),
            ],
        ),
        Fault::Certificate => ("/app/till.js", TILL, &[("TZ", wanted.zone.as_str())]),
    };
    let machine = cluster.demo(&wanted.name, file, env).await?;
    let Err(error) = furnish(cluster, &machine, wanted, (file, program), stop, say, far).await else {
        return Ok(machine);
    };
    // Half a server is of no use to anybody, and in the way of the next one of this name.
    cluster.remove(&machine).await.with_context(|| format!("{error:#}, and what there is of it stays"))?;
    anyhow::ensure!(!stop.load(Ordering::Relaxed), "stopped; what there was of {} is removed again", wanted.name);
    Err(error)
}

/// Gives a new machine its program and its past.
async fn furnish(
    cluster: &Cluster,
    machine: &MachineId,
    wanted: &Wanted,
    (file, program): (&str, &str),
    stop: &Arc<AtomicBool>,
    say: impl Fn(&str),
    far: impl Fn(u64, u64),
) -> anyhow::Result<()> {
    let zone = cluster.command(machine, "date +%z").await?;
    let zone = forecast::zone(zone.words.trim()).context("it does not know what time it is")?;
    let made = now() / 1_000_000_000;
    let town = Town::new(made, zone)?;
    let aged = wanted.aged.map_or_else(|| town.close(made, backup(made, zone)), |aged| aged.as_secs() as i64);
    say("writing down who came these two weeks");
    let log = town.log(town.first, made - aged, zone);
    cluster.write(machine, "/data/access.log", log).await?;
    cluster.write(machine, file, program.as_bytes().to_vec()).await?;
    cluster.command(machine, OPENS).await.context("it does not open")?;
    say(&format!("living the {} hours since it was last started", aged / 3600));
    live_up(cluster, machine, &town, now() - aged * 1_000_000_000, stop, |lived| far(lived, aged as u64)).await
}

/// Sets a machine back to `from` and has it live, visited, until its clock is
/// right. `far` is told now and then how many seconds of that are over.
async fn live_up(
    cluster: &Cluster,
    machine: &MachineId,
    town: &Town,
    from: i64,
    stop: &Arc<AtomicBool>,
    far: impl Fn(u64),
) -> anyhow::Result<()> {
    let address = cluster.set_back(machine, from).await?;
    let mut hour = from + 1_000_000_000;
    // The first takes minutes, in which time goes on: the last takes none.
    while now() - hour > 1_000_000_000 {
        let until = now();
        let whole = hour.div_euclid(1_000_000_000);
        let plan = Arc::new(town.plan(whole, until.div_euclid(1_000_000_000)));
        let length = Duration::from_nanos((until - whole * 1_000_000_000) as u64);
        let door = Door { machine: machine.to_string(), address, port: PORT };
        let lived = Arc::new(AtomicU64::new(0));
        let mut living = tokio::task::spawn_blocking({
            let (lived, stop) = (Arc::clone(&lived), Arc::clone(stop));
            move || -> anyhow::Result<night::Night> {
                let copy = night::Copy::join(&door, hour)?;
                let asked = Asked {
                    plan,
                    hour: whole * 1_000_000_000,
                    length,
                    budget: Duration::from_secs(1200),
                    over: Over::Never,
                    keep: false,
                };
                Ok(copy.live(&asked, &stop, |news| {
                    if let News::Sample(at, _) = news {
                        lived.store(at.as_secs(), Ordering::Relaxed);
                    }
                }))
            }
        });
        let before = ((hour - from) / 1_000_000_000) as u64;
        let night = loop {
            tokio::select! {
                night = &mut living => break night??,
                () = tokio::time::sleep(Duration::from_millis(500)) => far(before + lived.load(Ordering::Relaxed)),
            }
        };
        anyhow::ensure!(night.end == End::Dawn, "it did not get to today: {:?} after {:.0?}", night.end, night.lived);
        hour = until;
    }
    cluster.resume(machine).await?;
    cluster.unprobe(machine).await
}

/// When a machine was made, in unix seconds.
pub fn made(machine: &virtax::Machine) -> i64 {
    machine
        .made
        .and_then(|made| made.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(now() / 1_000_000_000, |made| made.as_secs() as i64)
}

/// Has the town visit a machine for as long as this runs, at its real pace.
pub async fn visit(cluster: &Cluster, name: &str, say: impl Fn(&str)) -> anyhow::Result<()> {
    let machine = cluster.machine(name).await?;
    let made = made(&machine);
    let zone = cluster
        .command(&machine.id, "date +%z")
        .await
        .ok()
        .and_then(|said| forecast::zone(said.words.trim()))
        .unwrap_or(0);
    let town = Arc::new(Town::new(made, zone)?);
    let id = machine.id.to_string();
    let mut down = false;
    loop {
        let current = cluster.machine(&id).await?;
        let up = current.phase == virtax::Phase::Running;
        if !up {
            // Whoever owns it sleeps until eight.
            let hour = (now() / 1_000_000_000 + zone).rem_euclid(DAY) / 3600;
            if current.phase == virtax::Phase::Stopped && (8..24).contains(&hour) {
                say("it is down: its owner starts it again");
                cluster.start(&machine.id).await?;
            } else if !down {
                say(&format!("it is {}", current.phase));
            }
            down = true;
        }
        let Some(address) = crate::cluster::address(&current).filter(|_| up) else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        down = false;
        // Ten minutes of them at a time, without a gap in between.
        let from = now().div_euclid(1_000_000_000) + 1;
        let (door, plan) = (Door { machine: id.clone(), address, port: PORT }, Arc::new(town.plan(from, from + 600)));
        let came = tokio::task::spawn_blocking(move || {
            night::stroll(
                &door,
                &plan,
                from * 1_000_000_000,
                (from + 599) * 1_000_000_000,
                &AtomicBool::new(false),
                |_| {},
            )
        })
        .await?;
        if let Err(error) = came {
            say(&format!("{error:#}: trying again"));
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history;

    #[test]
    fn it_is_evening_somewhere_at_any_hour() {
        let ahead = |hour: i64| evening(1_798_761_600 + hour * 3600);
        assert_eq!((ahead(7), ahead(12), ahead(21)), ("Pacific/Honolulu", "Asia/Tokyo", "Europe/London"));
        assert_eq!((ahead(9), ahead(10)), ("Pacific/Pago_Pago", "Pacific/Noumea"));
    }

    #[test]
    fn a_shop_opened_at_any_hour_has_a_close_call_ahead() {
        let midnight: i64 = 1_798_761_600;
        for minute in [29, 2 * 60 + 57, 4 * 60 + 29, 22 * 60 + 29] {
            let made = midnight + minute * 60;
            let backup = backup(made, 0);
            let town = Town::new(made, 0).unwrap();
            let aged = town.close(made, backup);
            let had: HashSet<_> =
                town.between(made - aged, made).into_iter().map(|(_, who, page)| (who, page)).collect();
            let over = town.come(made, backup, 2).into_iter().filter(|come| had.len() + come > CLOSE).count();
            assert!(
                (13..=36).contains(&over),
                "opened at minute {minute}, up for {aged} s: too many in {over} of 49 nights"
            );
        }
    }

    #[test]
    fn the_town_comes_every_day_for_ever() {
        let made = 1_798_740_000;
        let town = Town::new(made, 3600).unwrap();
        assert_eq!((made + 3600 - town.first - 3600) / DAY, TODAY);
        for ago in [-40, -3, 0, 5, 13, 14, 30] {
            let came = town.between(made - ago * DAY, made - (ago - 1) * DAY).len();
            assert!((8_000..60_000).contains(&came), "{came} came {ago} days ago");
        }
        let unseen = town.unseen(made, 41_000);
        assert_eq!((unseen.len(), unseen[0].0), (12, 0));
        assert_eq!(unseen[3].1.visits.len(), town.between(made + 3 * DAY, made + 3 * DAY + 41_000).len());
        let log = town.log(made - 3600, made, 3600);
        let mut reader = history::Reader::default();
        reader.read(&log);
        let history = reader.done();
        assert_eq!((history.visits.len(), history.unread), (town.between(made - 3600, made).len(), 0));
        assert!(history.visits.iter().zip(town.between(made - 3600, made)).all(|(read, (at, ..))| read.at == at));
        // What it would say days later is all that came by then, tomorrow's not among it.
        let known = town.known(made + 2 * DAY);
        assert_eq!(known.visits.len(), town.between(town.first.max(made - 14 * DAY), made + 2 * DAY).len());
        assert!(
            known.visits.is_sorted_by_key(|visit| visit.at)
                && known.visits.iter().all(|visit| visit.at < made + 2 * DAY)
        );
    }
}
