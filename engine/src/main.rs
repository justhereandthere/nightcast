//! Nightcast: a weather forecast for your server.

mod card;
mod chance;
mod cluster;
mod crowd;
mod demo;
mod exam;
mod fit;
mod forecast;
mod history;
mod lapse;
mod night;
mod post;
mod probe;
mod serve;
mod store;
mod tell;
mod tonight;
mod verdict;
mod visit;

use std::ffi::{CStr, CString};
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, ensure};
use clap::{Parser, Subcommand};
use tokio::signal::unix::{SignalKind, signal};

use crate::cluster::{Change, Cluster};
use crate::store::Store;
use crate::tell::{Terminal, say};

/// A weather forecast for your server: copies of it live tonight before it does.
#[derive(Parser)]
#[command(version, about, max_term_width = 100)]
struct Given {
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Forecast how a machine's night will go.
    Forecast(Forecast),
    /// Show a forecast that was made: the latest, or that of an id or a machine.
    Show { forecast: Option<String> },
    /// The forecasts that were made.
    List,
    /// Walk into a night of a forecast, a moment before it goes down.
    Visit {
        /// The forecast, or the machine whose latest it is.
        forecast: String,
        /// The night, by its number.
        night: usize,
        /// How long before it goes down.
        #[arg(long, default_value = "60s", value_parser = span)]
        before: Duration,
        /// How long after the night began, instead.
        #[arg(long, value_parser = span)]
        after: Option<Duration>,
    },
    /// Do to the real machine what helped its copies.
    Apply {
        /// The forecast, or the machine whose latest it is.
        forecast: String,
        /// The remedy, by its number.
        remedy: usize,
        /// Do it without asking again.
        #[arg(long)]
        yes: bool,
    },
    /// Show forecasts in a browser, as they are made.
    Serve {
        /// Where to listen.
        #[arg(long, default_value = "127.0.0.1:8700")]
        listen: SocketAddr,
        /// Lets anybody who sees the page have the nights of a kept forecast lived once more. That takes
        /// copies of its capture: no server is touched, and all else still takes the key.
        #[arg(long)]
        public: bool,
        /// The forecast it opens with. Otherwise that is the newest.
        #[arg(long, value_name = "FORECAST")]
        first: Option<String>,
    },
    /// Make a small server with a past and a fault, to have something to forecast.
    Demo {
        /// What to call it.
        #[arg(default_value = "shop")]
        name: String,
        /// What is wrong with it.
        #[arg(long, value_enum, default_value = "backup")]
        fault: demo::Fault,
        /// The time zone it is in, such as Africa/Lagos. Where it is evening by now when not given.
        #[arg(long)]
        zone: Option<String>,
        /// How long it has been up, with visitors. As long as makes its next backup a close call when not given.
        #[arg(long, value_parser = span)]
        aged: Option<Duration>,
        /// How many orders the shop has had before: its backup at three reads them all.
        #[arg(long, default_value_t = 42_500)]
        orders: u32,
    },
    /// Send a demo's server its visitors, for as long as this runs.
    Town {
        #[arg(default_value = "shop")]
        name: String,
    },
    /// Forecast every evening a demo's town has left, live the nights that come, and compare.
    Exam {
        /// The forecast whose capture lives them, or the server whose latest it is.
        #[arg(default_value = "shop")]
        forecast: String,
        /// How many plausible nights each evening's forecast is made of.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u16).range(1..=200))]
        nights: u16,
    },
    /// Have a copy live all that a machine has really lived since its forecast, and compare the two.
    Check {
        /// The forecast, or the machine whose latest it is.
        forecast: String,
    },
    /// See whether this host has what forecasts need.
    Doctor,
    /// Remove whatever forecasts have left in the cluster, the captures kept for visits too.
    Clear,
}

#[derive(clap::Args)]
struct Forecast {
    /// The machine, by its name or id.
    machine: String,
    /// Its access log, as a path inside it, or - for what its command writes. Looked for when not given.
    #[arg(long = "log")]
    logs: Vec<String>,
    /// How far ahead to look, such as 12h or 45m. Until seven in the morning, where the machine is, when not given.
    #[arg(long = "for", value_parser = span)]
    length: Option<Duration>,
    /// How many plausible nights to live through.
    #[arg(long, default_value_t = 24)]
    nights: usize,
    /// The port its visitors come to. Looked for when not given.
    #[arg(long)]
    port: Option<u16>,
    /// The page that says whether it is up.
    #[arg(long, default_value = "/")]
    check: String,
    /// The name its visitors call it by.
    #[arg(long)]
    host: Option<String>,
    /// How many nights to live at once.
    #[arg(long)]
    lanes: Option<usize>,
    /// The seed of chance: the same one gives the same nights.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// A command to try as a remedy, run in the machine before the night. May be given several times.
    #[arg(long = "try")]
    remedies: Vec<String>,
    /// Look for no remedies.
    #[arg(long)]
    no_remedies: bool,
    /// Do not see what becomes of it after it went down.
    #[arg(long)]
    no_after: bool,
    /// Do not check the copies against what really happens meanwhile.
    #[arg(long)]
    no_check: bool,
    /// Do not keep the capture. Its nights cannot be walked into then.
    #[arg(long)]
    no_keep: bool,
    /// Post the forecast to this address when it is done, as Slack and Discord take it.
    #[arg(long = "tell", value_name = "URL")]
    post: Option<String>,
    /// Speak up only from this chance on: with less, nothing is posted. With as much or more, this ends with status 2.
    #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u8).range(0..=100))]
    above: Option<u8>,
    /// Print each event as a line of JSON.
    #[arg(long)]
    json: bool,
}

fn span(said: &str) -> Result<Duration, String> {
    let (count, unit) = said.split_at(said.find(|c: char| !c.is_ascii_digit()).unwrap_or(said.len()));
    let wrong = || format!("{said} is no span: say it as 12h or 45m");
    let count: u64 = count.parse().map_err(|_| wrong())?;
    let unit = match unit {
        "d" => 86_400,
        "h" => 3600,
        "m" => 60,
        "s" | "" => 1,
        _ => return Err(wrong()),
    };
    count.checked_mul(unit).map(Duration::from_secs).ok_or_else(wrong)
}

/// Now, in unix nanoseconds.
fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as i64)
}

/// Set once somebody wants this to end: by Ctrl-C, by `kill`, or as they
/// close their terminal. It ends in good order then, and at once if they
/// press Ctrl-C after that.
fn stopped() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    for kind in [SignalKind::interrupt(), SignalKind::terminate(), SignalKind::hangup()] {
        let Ok(mut signals) = signal(kind) else { continue };
        let set = stop.clone();
        tokio::spawn(async move {
            while signals.recv().await.is_some() {
                if set.swap(true, Ordering::Relaxed) && kind == SignalKind::interrupt() {
                    std::process::exit(130);
                }
            }
        });
    }
    stop
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nightcast: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let store = Store::open();
    match Given::parse().what {
        What::Forecast(asked) => forecasts(&store, asked).await,
        What::Show { forecast } => {
            let latest = || store.all().first().map(|short| short.id.clone());
            let named = forecast.or_else(latest).context("no forecast was made yet")?;
            Terminal::new().show(&store.get(&named)?);
            Ok(())
        }
        What::List => {
            let all = store.all();
            let wide = all.iter().map(|short| short.id.len()).max().unwrap_or(0);
            for short in all {
                let dusk = short.hour + short.zone;
                let until = dusk + short.length as i64;
                let went = format!("{} of {}", short.odds.down, short.odds.of);
                let when = format!("{}, {} to {}", tell::date(dusk), tell::clock(dusk), tell::clock(until));
                say!("{:<wide$}  {when:<27} {:>3.0}%   {went} nights", short.id, short.odds.chance() * 100.0);
            }
            Ok(())
        }
        What::Visit { forecast, night, before, after } => visits(&store.get(&forecast)?, night, before, after).await,
        What::Apply { forecast, remedy, yes } => applies(&store, &store.get(&forecast)?, remedy, yes).await,
        What::Serve { listen, public, first } => {
            let guests = serve::Guests { public, first };
            serve::serve(Cluster::connect().await?, store, listen, guests, stopped(), |at| say!("{at}")).await
        }
        What::Demo { name, fault, zone, aged, orders } => {
            let cluster = Cluster::connect().await?;
            let zone = zone.unwrap_or_else(|| demo::evening(now() / 1_000_000_000).into());
            say!("{name} is to be in {zone}");
            let live = std::io::stdout().is_terminal();
            let far = |lived: u64, of: u64| {
                if live {
                    tell::show(&format!("\r\x1b[2K  {} of {} hours", lived / 3600, of / 3600));
                }
            };
            demo::open(
                &cluster,
                &demo::Wanted { name: name.clone(), fault, zone, aged, orders },
                &stopped(),
                |step| say!("{step}"),
                far,
            )
            .await?;
            if live {
                tell::show("\r\x1b[2K");
            }
            say!("{name} is open. Its visitors come while `nightcast town {name}` runs.");
            Ok(())
        }
        What::Town { name } => demo::visit(&Cluster::connect().await?, &name, |said| eprintln!("{said}")).await,
        What::Exam { forecast, nights } => exam(&store.hold()?, &store.get(&forecast)?, usize::from(nights)).await,
        What::Check { forecast } => {
            let host = store.hold()?;
            let mut forecast = store.get(&forecast)?;
            let found = forecast::check(&Cluster::connect().await?, &host, &forecast, stopped()).await?;
            say!("  {}", tell::checked(&found));
            // The longer a copy kept to it, the more it says.
            if forecast.rehearsal.as_ref().is_none_or(|known| known.span <= found.span) {
                forecast.rehearsal = Some(found);
                store.keep(&forecast)?;
            }
            Ok(())
        }
        What::Doctor => {
            let next = fit::look(|what, how| say!("  {what:<11} {how}")).await?;
            say!("\n  All is there. {next}");
            Ok(())
        }
        What::Clear => {
            ensure!(!store.busy(), "a forecast is being made: wait until it is done");
            let cluster = Cluster::connect().await?;
            for forecast in cluster.left().await? {
                say!("{forecast}: {} things removed", cluster.clear(&forecast, None, None).await);
            }
            Ok(())
        }
    }
}

async fn forecasts(store: &Store, asked: Forecast) -> anyhow::Result<()> {
    let options = forecast::Options {
        machine: asked.machine,
        logs: asked.logs,
        length: asked.length,
        nights: asked.nights.max(1),
        port: asked.port,
        check: asked.check,
        host: asked.host,
        lanes: asked.lanes,
        seed: asked.seed,
        remedies: asked.remedies.into_iter().map(|command| Change::Command { command }).collect(),
        heal: !asked.no_remedies,
        linger: !asked.no_after,
        rehearse: !asked.no_check,
        keep: !asked.no_keep,
    };
    let (name, post) = (options.machine.clone(), asked.post);
    let tell: forecast::Tell = if asked.json {
        Arc::new(|event| say!("{}", serde_json::to_string(&event).unwrap_or_default()))
    } else {
        let terminal = Terminal::new();
        Arc::new(move |event| terminal.tell(&event))
    };
    let stop = stopped();
    let made = async { forecast::make(Cluster::connect().await?, store, options, tell, stop.clone()).await }.await;
    let made = match (made, &post) {
        (Ok(made), _) => made,
        (Err(why), Some(url)) if !stop.load(std::sync::atomic::Ordering::Relaxed) => {
            // Whoever hears nothing takes the night to be a quiet one.
            post::post(url, &post::none(&name, &why)).await?;
            return Err(why);
        }
        (Err(why), _) => return Err(why),
    };
    let high = asked.above.is_none_or(|above| made.odds.chance() * 100.0 >= f64::from(above));
    if let Some(url) = post.filter(|_| high) {
        post::post(&url, &post::message(&made)).await?;
    }
    if high && asked.above.is_some() {
        std::process::exit(2);
    }
    Ok(())
}

async fn visits(
    forecast: &forecast::Forecast,
    night: usize,
    before: Duration,
    after: Option<Duration>,
) -> anyhow::Result<()> {
    let told = night
        .checked_sub(1)
        .and_then(|n| forecast.nights.get(n))
        .with_context(|| format!("its nights are 1 to {}", forecast.nights.len()))?;
    let until = match (after, told.at) {
        (Some(after), _) => after,
        (None, Some(at)) => Duration::from_secs_f64(at).saturating_sub(before),
        (None, None) => anyhow::bail!("night {night} does not go down: say with --after how far into it to walk"),
    };
    let (cluster, stop) = (Cluster::connect().await?, stopped());
    let (dusk, live) = (forecast.hour + forecast.zone, std::io::stdout().is_terminal());
    let far = move |at: Duration| {
        if live {
            tell::show(&format!("\r\x1b[2K  it is {} in there", tell::clock(dusk + at.as_secs() as i64)));
        }
    };
    let inside = visit::walk_in(&cluster, forecast, night - 1, until, &stop, |step| say!("  {step}"), far).await;
    if live {
        tell::show("\r\x1b[2K");
    }
    let inside = inside?;
    let clock = |after: f64| tell::clock(dusk + after as i64);
    say!("\n  Night {night} of {}. It is {} in there.", forecast.about.name, clock(until.as_secs_f64()));
    match told.at {
        Some(at) if at > until.as_secs_f64() => {
            say!("  It goes down at {}, in {}.", clock(at), tell::spent(at - until.as_secs_f64()))
        }
        Some(at) => say!("  It has been down since {}.", clock(at)),
        None => {}
    }
    say!("  This is a copy: whatever you do in it happens to nobody.\n");
    let began = std::time::Instant::now();
    let ended = async {
        inside.let_go(&cluster, stop.clone()).await?;
        // It gives the shell a terminal by itself, when there is one here.
        let shell = [
            "machine",
            "exec",
            "--user",
            "root",
            inside.machine.as_ref(),
            "--",
            "sh",
            "-c",
            "command -v bash >/dev/null && exec bash || exec sh",
        ]
        .map(str::to_owned);
        match tokio::process::Command::new(vx()).args(&shell).status().await {
            // It may have been the machine that ended, and the shell with it.
            Ok(status) if !status.success() => tokio::time::sleep(Duration::from_millis(500)).await,
            Ok(_) => {}
            Err(_) => {
                say!("  vx machine exec {} -- sh\n\n  Ctrl-C ends the night.", inside.machine);
                while !stop.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
        anyhow::Ok(())
    };
    let ended = ended.await;
    let there = until + began.elapsed();
    let (how, silent) = (cluster.ending(&inside.machine).await, inside.silent());
    stop.store(true, Ordering::Relaxed);
    cluster.remove(&inside.machine).await?;
    if let Some(how) = how {
        say!(
            "\n  It is {} in there, and the machine is gone: {how}. Your shell went with it.",
            clock(there.as_secs_f64())
        );
    } else if let Some(silent) = silent {
        say!("\n  Since {} nobody has had an answer.", clock(there.saturating_sub(silent).as_secs_f64()));
    }
    say!("\n  The night is over and the copy is gone.");
    ended
}

/// virtax's own command. It is put into the home of whoever installs it, where
/// root, whom sudo makes of them, does not look.
fn vx() -> PathBuf {
    let whose = std::env::var("SUDO_USER").ok().and_then(|name| CString::new(name).ok());
    let home = whose.and_then(|name| {
        // SAFETY: the name ends with a zero, and what comes back is read at once, before anybody asks again.
        let who = unsafe { libc::getpwnam(name.as_ptr()).as_ref() }?;
        // SAFETY: a home that is there is a string that ends with a zero.
        (!who.pw_dir.is_null()).then(|| unsafe { CStr::from_ptr(who.pw_dir) }.to_string_lossy().into_owned())
    });
    home.map(|home| PathBuf::from(home).join(".local/bin/vx")).filter(|vx| vx.exists()).unwrap_or_else(|| "vx".into())
}

async fn exam(host: &store::Host, forecast: &forecast::Forecast, nights: usize) -> anyhow::Result<()> {
    use forecast::Ending;
    let cluster = Cluster::connect().await?;
    let machine = cluster.machine(&forecast.about.id).await?;
    let zone = forecast.zone;
    say!("  {:<12} {:>8}   {:<22} {:>9} {:>9}", "evening", "it said", "what came", "expected", "came");
    let evenings = exam::sit(&cluster, host, &machine, forecast, nights, &stopped(), move |evening| {
        let came = &evening.came;
        let what = match (came.end, came.at) {
            (Ending::Down, Some(at)) => format!("goes down at {}", tell::clock(evening.hour + zone + at as i64)),
            (Ending::Stumbled, _) => "falls and gets up again".into(),
            _ => "stays up".to_owned(),
        };
        let said = evening.said.chance() * 100.0;
        let day = tell::date(evening.hour + zone);
        say!("  {day:<12} {said:>7.0}%   {what:<22} {:>9} {:>9}", evening.expected, came.visits);
    })
    .await?;
    ensure!(!evenings.is_empty(), "no evening came to an end");
    let (down, said) = exam::came_and_said(&evenings);
    let (of, rate) = (evenings.len(), down / evenings.len() as f64);
    say!("\n  It went down in {down:.0} of {of} nights. The forecasts, added up, said {said:.1}.");
    let always = if rate > 0.0 && rate < 1.0 {
        format!(" Always saying {:.0}%, which nobody could know, has {:.3}.", rate * 100.0, rate * (1.0 - rate))
    } else {
        String::new()
    };
    say!("  Their error is {:.3}, where 0 is perfect.{always}", exam::error(&evenings));
    Ok(())
}

async fn applies(store: &Store, forecast: &forecast::Forecast, remedy: usize, yes: bool) -> anyhow::Result<()> {
    let remedy = forecast
        .remedies
        .iter()
        .find(|one| one.number == remedy)
        .with_context(|| format!("the forecast has no remedy {remedy}"))?;
    let cluster = Cluster::connect().await?;
    let machine = cluster.machine(&forecast.about.id).await?;
    say!("  {} ({}): {}", forecast.about.name, machine.id, tell::named(&remedy.change));
    say!("  This is the real machine, not a copy.");
    if !yes {
        ensure!(std::io::stdin().is_terminal(), "say --yes to do it without being asked");
        tell::show("  Do it? [y/N] ");
        let mut said = String::new();
        std::io::stdin().read_line(&mut said)?;
        if !matches!(said.trim(), "y" | "Y" | "yes") {
            say!("  Nothing was done.");
            return Ok(());
        }
    }
    // From here on Ctrl-C does not end it at once: a server that is being restarted is started again first.
    let _stop = stopped();
    cluster.apply(&machine.id, &remedy.change).await?;
    store.done(&forecast.id, remedy.number)?;
    say!("  Done. It is another server now: a new forecast says how its night will go.");
    Ok(())
}
