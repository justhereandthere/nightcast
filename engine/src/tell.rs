//! A forecast as a terminal shows it: every night is a strip of its own sky,
//! from now to the morning. It turns to embers as what the server has left
//! runs out, and is dark from where it went down.

use std::io::{IsTerminal, Write};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::cluster::Change;
use crate::forecast::{Ending, Event, Forecast, Rehearsal, Then, Told, civil, worst};
use crate::verdict::{Cause, Growth, Measure, Odds, Tipping, When};

/// Writes a line, as `println!` does, for somebody who may be gone before they
/// have read it: `head` has enough, or the terminal was closed. What is being
/// made comes to its end all the same, and clears up after itself.
macro_rules! say {
    ($($words:tt)*) => {{
        let _ = std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($words)*)));
    }};
}
pub(crate) use say;

/// Writes these words as they are, so that they are seen at once.
pub fn show(words: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(words.as_bytes()).and_then(|()| out.flush());
}

const WIDE: usize = 72;

/// The colour of the sky at each hour of the day, light enough for a dark terminal.
const SKY: [(f64, [f64; 3]); 16] = [
    (0.0, [34.0, 44.0, 98.0]),
    (4.3, [34.0, 44.0, 98.0]),
    (5.0, [62.0, 58.0, 122.0]),
    (5.6, [124.0, 84.0, 140.0]),
    (6.1, [205.0, 120.0, 116.0]),
    (6.6, [244.0, 170.0, 110.0]),
    (7.1, [255.0, 214.0, 150.0]),
    (8.2, [170.0, 200.0, 220.0]),
    (12.0, [120.0, 165.0, 205.0]),
    (16.4, [160.0, 175.0, 190.0]),
    (17.8, [240.0, 170.0, 105.0]),
    (18.5, [214.0, 110.0, 105.0]),
    (19.2, [140.0, 80.0, 130.0]),
    (20.0, [74.0, 64.0, 120.0]),
    (21.0, [36.0, 46.0, 102.0]),
    (24.0, [34.0, 44.0, 98.0]),
];
const EMBER: [f64; 3] = [255.0, 104.0, 56.0];
/// With less than this part of what it had at first, a server's sky begins to burn.
const LOW: f64 = 0.35;

pub struct Terminal {
    /// Whether what was drawn can be drawn over.
    live: bool,
    colours: bool,
    drawn: Mutex<Drawn>,
}

#[derive(Default)]
struct Drawn {
    hour: i64,
    zone: i64,
    length: u64,
    /// One for each night: how much it had left, by column, and whether it went down in it.
    nights: Vec<Strip>,
    odds: Option<Odds>,
    /// Whether the forecast stands, and is written above.
    stands: bool,
    /// How many nights are to be lived with a remedy, and how many were.
    trying: (usize, usize),
    doing: String,
    /// The lines that are to be drawn over.
    lines: Vec<String>,
    last: Option<Instant>,
    most: u64,
}

#[derive(Default, Clone)]
struct Strip {
    cells: Vec<Option<f64>>,
    fell: Option<usize>,
}

impl Terminal {
    pub fn new() -> Self {
        let live = std::io::stdout().is_terminal() && room().0 >= WIDE + 5;
        Self { live, colours: live && std::env::var_os("NO_COLOR").is_none(), drawn: Mutex::default() }
    }

    pub fn tell(&self, event: &Event) {
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        let drawn = &mut *drawn;
        match event {
            Event::Began { about, nights, .. } => {
                *drawn = Drawn {
                    nights: vec![Strip { cells: vec![None; WIDE], ..Strip::default() }; *nights],
                    ..Drawn::default()
                };
                let size =
                    format!("{} processor{}, {} MB", about.cpus, if about.cpus == 1 { "" } else { "s" }, about.memory);
                self.say(drawn, &format!("\n  {}  {}\n", self.bold(&about.name), self.faint(&size)));
            }
            Event::Doing { what } => drawn.doing.clone_from(what),
            Event::Captured { ms } => {
                self.say(
                    drawn,
                    &self.faint(&format!("  captured in {ms:.0} ms; everything from here on happens to copies")),
                );
            }
            Event::Based { basis } => {
                let visits = grouped(basis.visits as u64);
                let words = match basis.on.as_str() {
                    "nights" => {
                        format!("{visits} visits in its log: tonight is drawn from the last {} nights", basis.nights)
                    }
                    "pace" => {
                        format!("{visits} visits in its log, less than a night of them: their pace is taken to go on")
                    }
                    _ => "no visits are known of: the server is left to itself".into(),
                };
                self.say(drawn, &self.faint(&format!("  {words}")));
            }
            Event::Copied { copies, of, .. } => drawn.doing = format!("{copies} of {of} copies"),
            Event::Dusk { hour, zone, length, .. } => {
                (drawn.hour, drawn.zone, drawn.length) = (*hour, *zone, *length);
                drawn.doing = "the nights have begun".into();
                self.say(drawn, "");
            }
            Event::Left { n, at, memory, .. } => {
                // What it had at first is all it has: the rest is in use for good.
                drawn.most = drawn.most.max(*memory);
                if let Some(strip) = drawn.nights.get_mut(*n) {
                    let part = *memory as f64 / drawn.most.max(1) as f64;
                    fill(strip, column(*at, drawn.length), part);
                }
            }
            Event::Ended { night, odds } => {
                drawn.odds = Some(*odds);
                drawn.most = drawn.most.max(night.left.first().map_or(0, |(_, memory, ..)| *memory));
                if let Some(strip) = drawn.nights.get_mut(night.n) {
                    for (at, memory, ..) in &night.left {
                        fill(strip, column(*at, drawn.length), *memory as f64 / drawn.most.max(1) as f64);
                    }
                    if let Some(at) = night.at {
                        let fell = column(at, drawn.length);
                        strip.fell = Some(fell);
                        if night.end == Ending::Down {
                            strip.cells[fell + 1..].fill(None);
                        }
                    }
                }
                if !self.live {
                    say!("{}", plain(night, drawn));
                }
            }
            Event::Known { forecast } if !drawn.stands => {
                drawn.doing.clear();
                drawn.odds = None;
                self.draw(drawn, true);
                drawn.lines.clear();
                drawn.stands = true;
                say!("{}", self.standing(forecast));
                return;
            }
            Event::Trying { nights, .. } => {
                drawn.trying.0 += nights.len();
                drawn.doing = "trying what may help".into();
            }
            Event::Tried { .. } => {
                drawn.trying.1 += 1;
                drawn.doing =
                    format!("trying what may help: {} of {} nights are lived", drawn.trying.1, drawn.trying.0);
            }
            Event::Rehearsing { .. } if drawn.trying.0 == 0 => {
                drawn.doing = "having a copy live what the real one has lived meanwhile".into()
            }
            Event::After { .. } => drawn.doing = "seeing what becomes of it after that".into(),
            Event::Done { forecast } => {
                self.wipe(drawn);
                say!("{}", self.found(forecast));
                return;
            }
            // Why is said by whoever asked for it.
            Event::Failed { .. } => {
                self.wipe(drawn);
                return;
            }
            _ => {}
        }
        // The lines grow by hundreds of samples a second: a few pictures of them are enough.
        let soon =
            matches!(event, Event::Left { .. }) && drawn.last.is_some_and(|last| last.elapsed().as_millis() < 200);
        if self.live && !soon {
            self.draw(drawn, false);
            drawn.last = Some(Instant::now());
        }
    }

    /// A forecast that was made before, as it looked when it was done.
    pub fn show(&self, forecast: &Forecast) {
        let began =
            Event::Began { id: forecast.id.clone(), about: forecast.about.clone(), nights: forecast.nights.len() };
        let dusk = Event::Dusk {
            hour: forecast.hour,
            zone: forecast.zone,
            length: forecast.length,
            lanes: forecast.cost.lanes,
        };
        self.tell(&began);
        self.tell(&dusk);
        for night in &forecast.nights {
            self.tell(&Event::Ended { night: Box::new(night.clone()), odds: forecast.odds });
        }
        self.tell(&Event::Known { forecast: Box::new(forecast.clone()) });
        self.tell(&Event::Done { forecast: Box::new(forecast.clone()) });
    }

    /// Writes above what is drawn.
    fn say(&self, drawn: &mut Drawn, words: &str) {
        self.wipe(drawn);
        say!("{words}");
    }

    fn wipe(&self, drawn: &mut Drawn) {
        if self.live && !drawn.lines.is_empty() {
            // At once: an error that is said next goes another way, and must not be overtaken by this.
            show(&format!("\x1b[{}A\x1b[J", drawn.lines.len()));
        }
        drawn.lines.clear();
    }

    /// Draws the nights and what is being done: `all` of them if they are to stay,
    /// else as many as the terminal has room for.
    fn draw(&self, drawn: &mut Drawn, all: bool) {
        if !self.live {
            return;
        }
        let mut lines = Vec::new();
        if drawn.hour != 0 && !drawn.stands {
            lines.push(format!("  {}", self.faint(&hours(drawn.hour + drawn.zone, drawn.length))));
            let pairs = drawn.nights.chunks(2).collect::<Vec<_>>();
            let fit = if all { pairs.len() } else { room().1.saturating_sub(6).clamp(1, pairs.len()) };
            // The last ones that have begun, as those before them are over.
            let begun = pairs
                .iter()
                .rposition(|two| two.iter().any(|one| one.cells.iter().any(Option::is_some)))
                .map_or(0, |last| last + 1);
            for two in &pairs[begun.saturating_sub(fit)..][..fit] {
                lines.push(format!("  {}", self.strips(&two[0], two.get(1), drawn)));
            }
            if let Some(odds) = drawn.odds {
                let words = format!("goes down in {} of the {} nights that are over", odds.down, odds.of);
                lines.push(String::new());
                lines.push(format!("  {}  {words}", self.bold(&format!("{:.0}%", odds.chance() * 100.0))));
            }
        }
        if !drawn.doing.is_empty() {
            lines.push(format!("  {}", self.faint(&drawn.doing)));
        }
        show(&over(&drawn.lines, &lines));
        drawn.lines = lines;
    }

    /// Two nights in one line: the upper halves of its cells are one, the lower halves the other.
    fn strips(&self, upper: &Strip, lower: Option<&Strip>, drawn: &Drawn) -> String {
        let mut line = String::new();
        for at in 0..WIDE {
            let now = drawn.hour + drawn.zone + ((at as f64 + 0.5) / WIDE as f64 * drawn.length as f64) as i64;
            let (above, below) = (cell(upper, at, now), lower.and_then(|lower| cell(lower, at, now)));
            if !self.colours {
                line.push(match (above, below) {
                    (Some(_), Some(_)) => '█',
                    (Some(_), None) => '▀',
                    (None, Some(_)) => '▄',
                    (None, None) => ' ',
                });
                continue;
            }
            let paint = |ground: u8, [r, g, b]: [f64; 3]| format!("\x1b[{ground}8;2;{r:.0};{g:.0};{b:.0}m");
            match (above, below) {
                (Some(above), Some(below)) => line.push_str(&format!("{}{}▀\x1b[0m", paint(3, above), paint(4, below))),
                (Some(above), None) => line.push_str(&format!("{}▀\x1b[0m", paint(3, above))),
                (None, Some(below)) => line.push_str(&format!("{}▄\x1b[0m", paint(3, below))),
                (None, None) => line.push(' '),
            }
        }
        line
    }

    fn bold(&self, words: &str) -> String {
        if self.colours { format!("\x1b[1m{words}\x1b[0m") } else { words.into() }
    }

    fn faint(&self, words: &str) -> String {
        if self.colours { format!("\x1b[38;2;138;144;171m{words}\x1b[0m") } else { words.into() }
    }

    /// A paragraph with its name before it.
    fn part(&self, name: &str, words: &str) -> String {
        let mut lines = wrapped(words, room().0.clamp(60, 101) - 13).into_iter();
        let first = format!("  {}{}", self.faint(&format!("{name:<11}")), lines.next().unwrap_or_default());
        std::iter::once(first).chain(lines.map(|line| format!("{:13}{line}", ""))).collect::<Vec<_>>().join("\n")
    }

    /// Something that can be done, and what to type for it: beside it if there is room.
    fn does(&self, name: &str, what: &str, command: &str) -> String {
        let fits = 13 + what.chars().count() + 3 + command.chars().count() <= room().0;
        let (what, between) = if fits { (what, "   ".to_owned()) } else { (what.trim_end(), format!("\n{:13}", "")) };
        format!("  {}{what}{between}{}", self.faint(&format!("{name:<11}")), self.faint(command))
    }

    /// The forecast itself, in words.
    fn standing(&self, forecast: &Forecast) -> String {
        let words = words(forecast);
        let mut said = vec![String::new()];
        said.push(format!(
            "  {}",
            self.bold(&format!("{:<11}{}", format!("{:.0}%", forecast.odds.chance() * 100.0), headline(forecast)))
        ));
        said.push(self.part("", &words.sure));
        said.push(String::new());
        let last = words.last.as_ref().filter(|_| !ends_itself(forecast)).cloned();
        for (name, words) in [("Why", &words.why), ("", &words.end), ("", &words.tipping), ("", &last)] {
            said.extend(words.as_ref().map(|words| self.part(name, words)));
        }
        if words.why.is_some() {
            said.push(String::new());
        }
        if let Some(waits) = &words.waits {
            said.push(self.part("Visitors", waits));
            said.push(String::new());
        }
        if let Some(night) = to_be_walked_into(forecast) {
            let what = format!("walk into night {}, a minute before it goes down", night.n + 1);
            said.push(self.does(
                "See it",
                &format!("{what:<51}"),
                &format!("nightcast visit {} {}", forecast.id, night.n + 1),
            ));
        }
        said.join("\n")
    }

    /// What was found out after it.
    fn found(&self, forecast: &Forecast) -> String {
        let words = words(forecast);
        let mut said = Vec::new();
        if forecast.remedies.is_empty() && forecast.odds.down > 0 && forecast.kept.is_some() {
            said.push(String::new());
        }
        let mut remedies: Vec<_> = forecast.remedies.iter().zip(&words.remedies).collect();
        remedies.sort_by(|(a, _), (b, _)| a.chance.total_cmp(&b.chance));
        for (at, (remedy, name)) in remedies.into_iter().enumerate() {
            let what = format!("{name:<46} {:>3.0}%", remedy.chance * 100.0);
            let then = match remedy.done {
                Some(at) => format!("done at {}", clock(at + forecast.zone)),
                None if remedy.after < remedy.before => format!("nightcast apply {} {}", forecast.id, remedy.number),
                None => "it does not help".into(),
            };
            let line = self.does(if at == 0 { "With" } else { "" }, &what, &then);
            // Where each takes two lines, a gap parts them from the walk above.
            if at == 0 && line.contains('\n') && to_be_walked_into(forecast).is_some() {
                said.push(String::new());
            }
            said.push(line);
        }
        if !forecast.remedies.is_empty() {
            said.push(String::new());
        }
        for (name, words) in
            [("It says", words.last.as_ref().filter(|_| ends_itself(forecast))), ("And then", words.then.as_ref())]
        {
            if let Some(words) = words {
                said.push(self.part(name, words));
                said.push(String::new());
            }
        }
        if let Some(checked) = &words.checked {
            if forecast.rehearsal.as_ref().is_some_and(|rehearsal| !rehearsal.good) {
                said.push(format!("  {}", self.bold(&words.headline)));
            }
            said.push(self.part("Check", checked));
            said.push(String::new());
        }
        if let Some(missed) = &words.missed {
            said.push(self.part("Left open", missed));
            said.push(String::new());
        }
        let cost = &forecast.cost;
        said.push(self.part(
            "Took",
            &format!(
                "{}, for {} of nights with {} visitors. The server itself was only captured, in {}.",
                spent(cost.took),
                if cost.hours < 2.0 {
                    format!("{:.0} minutes", cost.hours * 60.0)
                } else {
                    format!("{:.0} hours", cost.hours)
                },
                grouped(cost.requests),
                if cost.captured_ms < 1000.0 {
                    format!("{:.0} ms", cost.captured_ms)
                } else {
                    format!("{:.1} s", cost.captured_ms / 1000.0)
                }
            ),
        ));
        said.push(String::new());
        said.join("\n")
    }
}

/// The first night that somebody can walk into, a minute before it goes down.
fn to_be_walked_into(forecast: &Forecast) -> Option<&Told> {
    // There is no minute before, in a server that is down already.
    forecast.nights.iter().find(|night| night.end == Ending::Down && forecast.kept.is_some() && !already(forecast))
}

/// Words in lines of at most so many letters.
fn wrapped(words: &str, most: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in words.split(' ') {
        let line = lines.last_mut().expect("there is always one");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > most {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}

fn plain(night: &Told, drawn: &Drawn) -> String {
    let least = night.left.iter().map(|(_, memory, ..)| *memory).min().unwrap_or_default();
    format!(
        "  night {:>2}  {} visits, least left {least} MB, lived in {:.0} s: {}",
        night.n + 1,
        night.visits,
        night.took,
        became(night, drawn.hour + drawn.zone)
    )
}

/// What a forecast comes to, in words: the same on a page as in a terminal.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Words {
    pub headline: String,
    pub sure: String,
    pub why: Option<String>,
    /// How it ends, when there is more than one way.
    pub end: Option<String>,
    /// What becomes of it after that.
    pub then: Option<String>,
    /// What the kernel or the program itself said as it went down, in a night like most.
    pub last: Option<String>,
    pub tipping: Option<String>,
    pub waits: Option<String>,
    pub remedies: Vec<String>,
    pub checked: Option<String>,
    /// What could not be found out, and why.
    pub missed: Option<String>,
    /// What became of the server in each night.
    pub nights: Vec<String>,
}

pub fn words(forecast: &Forecast) -> Words {
    let trusted = forecast.rehearsal.as_ref().is_none_or(|rehearsal| rehearsal.good);
    let hour = forecast.hour + forecast.zone;
    let fell = like_most(forecast);
    let usual = fell.get(fell.len() / 2);
    Words {
        headline: if trusted {
            headline(forecast)
        } else {
            "Do not rely on this forecast: a copy did not do what the real server did.".into()
        },
        sure: sure(forecast),
        why: usual.and_then(|night| why(night, hour)),
        end: stuck(&fell),
        then: then(forecast),
        last: fell.iter().find_map(|night| night.words.clone()),
        tipping: forecast.tipping.as_ref().map(|tipping| tipped(tipping, forecast)),
        waits: waits(forecast),
        remedies: forecast.remedies.iter().map(|remedy| capital(&named(&remedy.change))).collect(),
        checked: forecast.rehearsal.as_ref().map(checked),
        missed: (!forecast.missed.is_empty()).then(|| forecast.missed.join(" ")),
        nights: forecast.nights.iter().map(|night| capital(&became(night, hour))).collect(),
    }
}

/// Whether what it runs comes to an end by itself. What it says then is only heard later.
fn ends_itself(forecast: &Forecast) -> bool {
    matches!(forecast.causes.first(), Some((Cause::Exited, _)))
}

/// The nights in which it goes down of what it mostly goes down of, by when it does.
fn like_most(forecast: &Forecast) -> Vec<&Told> {
    let Some((most, _)) = forecast.causes.first() else { return Vec::new() };
    let mut nights: Vec<&Told> =
        worst(&forecast.nights).filter(|night| night.cause.as_ref().is_some_and(|cause| cause.like(most))).collect();
    nights.sort_by(|a, b| a.at.unwrap_or_default().total_cmp(&b.at.unwrap_or_default()));
    nights
}

/// What became of the server in a night.
pub fn became(night: &Told, hour: i64) -> String {
    let when = |at: f64| clock(hour + at as i64);
    let of = night.cause.as_ref().map(|cause| match (cause, &night.growth) {
        (Cause::Memory { killed, .. }, Some(growth)) => {
            let grew = format!("{} grows from {} MB to {} MB", growth.process, growth.from, growth.to);
            format!("{grew}, and {}", if *killed { "the kernel kills it" } else { "everything stands still" })
        }
        _ => brief(cause),
    });
    let of = of.map(|of| format!(": {of}")).unwrap_or_default();
    match (night.end, night.at) {
        (Ending::Down, Some(at)) => {
            let then = match night.then {
                Some(Then::Back { at }) => format!(". It is back by itself at {}", when(at)),
                Some(Then::Ended { at, killed: true }) => format!(". The kernel kills it at {}", when(at)),
                Some(Then::Ended { at, .. }) => format!(". It ends at {}", when(at)),
                Some(Then::Still { until }) => format!(". It is still down at {}", when(until)),
                None => String::new(),
            };
            format!("goes down at {}{of}{then}", when(at))
        }
        (Ending::Stumbled, Some(at)) => {
            format!("falls at {} and is back {:.0} s later{of}", when(at), (night.back.unwrap_or(at) - at).max(1.0))
        }
        (Ending::Dawn, _) => "stays up".into(),
        _ => format!("was lost: {}", night.words.clone().unwrap_or_default()),
    }
}

/// How sure the first number is.
fn sure(forecast: &Forecast) -> String {
    let odds = forecast.odds;
    let (low, high) = (odds.low * 100.0, odds.high * 100.0);
    let all = odds.of;
    if let Some(again) = &forecast.again {
        // Nights that were picked say nothing new about the chance.
        let alike = if again.alike == all { "All of them".into() } else { format!("{} of them", again.alike) };
        let close = match all - again.alike {
            0 => "",
            1 => " The other did not: it is that close.",
            _ => " The others did not: it is that close.",
        };
        return format!(
            "{all} new copies lived nights of this forecast once more. {alike} ended as they had before.{close}"
        );
    }
    let lived = format!(
        "{all} copies lived {}.",
        if ahead(forecast) == "the night" { "tonight".into() } else { ahead(forecast) }
    );
    let mut said = match odds.down {
        0 if forecast.stumbled > 0 => {
            format!("{lived} None stayed down. That leaves a chance of at most {high:.0}%, nine times in ten.")
        }
        0 => format!("{lived} All of them stayed up. That leaves a chance of at most {high:.0}%, nine times in ten."),
        _ if already(forecast) => format!("None of {all} copies answers anybody, from the first moment on."),
        down if down == all => {
            format!("{lived} All of them went down. The true chance is at least {low:.0}%, nine times in ten.")
        }
        down => {
            format!("{lived} {down} went down. The true chance is between {low:.0}% and {high:.0}%, nine times in ten.")
        }
    };
    if let some @ 1.. = forecast.stumbled {
        let (more, fell) = (if odds.down > 0 { " more" } else { "" }, if some == 1 { "itself" } else { "themselves" });
        said.push_str(&format!(" {some}{more} fell over and got up again by {fell}."));
    }
    said
}

/// What it has ahead: the night, or only as many hours as were asked about.
fn ahead(forecast: &Forecast) -> String {
    let (length, end) = (forecast.length, forecast.hour + forecast.zone + forecast.length as i64);
    match (length / 3600, length % 3600 / 60) {
        (4.., _) if (4..12).contains(&(end.rem_euclid(86_400) / 3600)) => "the night".into(),
        (1, 0) => "the next hour".into(),
        (hours, 0) => format!("the next {hours} hours"),
        (0 | 1, _) => format!("the next {} minutes", length / 60),
        (hours, minutes) => format!("the next {hours} hours and {minutes} minutes"),
    }
}

/// What is said first.
pub fn headline(forecast: &Forecast) -> String {
    let odds = forecast.odds;
    let when = |when: &When| at(when, forecast.hour + forecast.zone);
    if odds.down == 0 && forecast.stumbled > 0 {
        let how =
            if forecast.stumbled * 2 > odds.of { "It falls over on the way" } else { "It may fall over on the way" };
        return format!(
            "{how}{}, and gets up again by itself.",
            forecast.when.as_ref().map(|at| format!(", {}", when(at))).unwrap_or_default()
        );
    }
    if odds.down == 0 {
        return format!("It gets through {}.", ahead(forecast));
    }
    if already(forecast) {
        return "It is down already.".into();
    }
    let how = match odds.chance() {
        chance if chance >= 0.9 => "It goes down",
        chance if chance >= 0.6 => "It will probably go down",
        chance if chance >= 0.4 => "It may well go down",
        chance if chance >= 0.15 => "It could go down",
        _ => "It will probably be fine, but it could go down",
    };
    match forecast.when {
        Some(at) => format!("{how}, {}.", when(&at)),
        None => format!("{how}."),
    }
}

/// Whether nobody gets an answer from the first moment on, whatever the night is like.
fn already(forecast: &Forecast) -> bool {
    // Its watchman comes every half minute.
    forecast.odds.of > 0 && forecast.odds.down == forecast.odds.of && forecast.when.is_some_and(|when| when.last < 40)
}

/// "at 03:00", or between which hours.
pub fn at(when: &When, hour: i64) -> String {
    if when.last - when.first <= 900 {
        format!("at {}", clock(hour + when.middle as i64))
    } else {
        format!("between {} and {}", clock(hour + when.first as i64), clock(hour + when.last as i64))
    }
}

/// What a server goes down of, in few words.
fn brief(cause: &Cause) -> String {
    match cause {
        Cause::Memory { process, killed: true } => format!("it is out of memory, and the kernel kills {process}"),
        Cause::Memory { .. } => "it is out of memory, and everything stands still".into(),
        Cause::Disk { at } => format!("the disk at {at} is full"),
        Cause::Files { process } => format!("{process} may open no more files and connections"),
        Cause::Exited => "what it runs comes to an end by itself".into(),
        Cause::Silent => "it runs, but answers nobody".into(),
        Cause::Refused => "it runs, but takes no connections".into(),
        Cause::Errors { status } => format!("it answers everybody with an error ({status})"),
    }
}

/// How it came to that in one night.
fn why(night: &Told, hour: i64) -> Option<String> {
    let cause = night.cause.as_ref()?;
    let Some(Growth { process, from, to, at, over }) =
        night.growth.as_ref().filter(|_| matches!(cause, Cause::Memory { .. }))
    else {
        return Some(format!("{}.", capital(&brief(cause))));
    };
    let (begins, ends) = (clock(hour + *at as i64), clock(hour + (at + over) as i64));
    let grows = match over.round() {
        ..=1.0 => format!("At {begins} {process} grows from {from} MB to {to} MB in one second"),
        2.0..=120.0 => format!("At {begins} {process} grows from {from} MB to {to} MB in {over:.0} seconds"),
        ..=7200.0 => format!("Between {begins} and {ends} {process} grows from {from} MB to {to} MB"),
        _ => format!("{} grows all the time, from {from} MB at {begins} to {to} MB at {ends}", capital(process)),
    };
    Some(format!("{grows}. The server does not have that much."))
}

/// Whether it is killed or stands still when there is no memory left.
fn stuck(nights: &[&Told]) -> Option<String> {
    let of_memory = nights
        .iter()
        .filter_map(|night| if let Some(Cause::Memory { killed, .. }) = night.cause { Some(killed) } else { None });
    let (killed, stuck): (Vec<bool>, Vec<bool>) = of_memory.partition(|killed| *killed);
    match (killed.len(), stuck.len()) {
        (0, 0) => None,
        (_, 0) => Some("The kernel kills it at once.".into()),
        (0, _) => Some("Nothing is killed at first: the whole server stands still.".into()),
        (killed, stuck) => Some(format!(
            "In {killed} of these {} nights the kernel kills it at once. In the other {stuck} the whole server stands still.",
            killed + stuck
        )),
    }
}

/// What becomes of it after it went down, by the nights in which that was seen.
fn then(forecast: &Forecast) -> Option<String> {
    let seen: Vec<(f64, Then)> = forecast.nights.iter().filter_map(|night| Some((night.at?, night.then?))).collect();
    let within = |kind: fn(Then) -> Option<f64>| {
        let mut after: Vec<f64> = seen.iter().filter_map(|(at, then)| Some(kind(*then)? - at)).collect();
        after.sort_by(f64::total_cmp);
        Some((after.len(), lasting(*after.first()?, *after.last()?)))
    };
    let ends = [
        within(|then| if let Then::Back { at } = then { Some(at) } else { None })
            .map(|(count, after)| (count, format!("it is back by itself after {after}"))),
        within(|then| if let Then::Ended { at, killed: true } = then { Some(at) } else { None })
            .map(|(count, after)| (count, format!("the kernel kills it after {after}"))),
        within(|then| if let Then::Ended { at, killed: false } = then { Some(at) } else { None })
            .map(|(count, after)| (count, format!("it comes to an end after {after}"))),
        within(|then| if let Then::Still { until } = then { Some(until) } else { None })
            .map(|(count, after)| (count, format!("it is still down {after} later"))),
    ];
    let ends: Vec<(usize, String)> = ends.into_iter().flatten().collect();
    let of = match seen.len() {
        1 => "One of these nights was lived on".into(),
        many => format!("{many} of these nights were lived on"),
    };
    Some(match &ends[..] {
        [] => return None,
        [(1, end)] => format!("{of}: {end}."),
        [(_, end)] => format!("{of}: in each, {end}."),
        several => {
            let each: Vec<String> = several.iter().map(|(count, end)| format!("In {count} {end}.")).collect();
            format!("{of}. {}", each.join(" "))
        }
    })
}

/// Between two spans, in words, as exactly as anybody wants to know it.
fn lasting(least: f64, most: f64) -> String {
    let (size, unit) = match most {
        ..=90.0 => (1.0, "second"),
        ..=5400.0 => (60.0, "minute"),
        _ => (3600.0, "hour"),
    };
    let [least, most] = [least, most].map(|span| (span / size).round().max(1.0) as u64);
    match (least, most) {
        (1, 1) => format!("a{} {unit}", if unit == "hour" { "n" } else { "" }),
        (least, most) if least == most => format!("{most} {unit}s"),
        _ => format!("{least} to {most} {unit}s"),
    }
}

fn tipped(tipping: &Tipping, forecast: &Forecast) -> String {
    let what = match tipping.what {
        Measure::Memory => format!("{} MB of memory", tipping.needs),
        Measure::Disk => format!("{} MB of disk", tipping.needs),
        Measure::Files => format!("{} files", tipping.needs),
    };
    let falls = if forecast.odds.down > 0 { "goes down" } else { "falls over" };
    let share = |(fell, of): (usize, usize)| match (fell, of) {
        (_, 1) => format!("{fell} of 1 night"),
        (0, _) => format!("none of {of} nights"),
        _ if fell == of => format!("all {of} nights"),
        _ => format!("{fell} of {of} nights"),
    };
    format!(
        "With at least {what} left at {} it {falls} in {}. With less, in {}.",
        clock(forecast.hour + forecast.zone + tipping.at as i64),
        share(tipping.above),
        share(tipping.below)
    )
}

/// What the night is like for whoever comes, when there is something to say of it.
pub fn waits(forecast: &Forecast) -> Option<String> {
    let mut waits: Vec<(u64, f64)> = forecast
        .nights
        .iter()
        .filter(|night| night.end != Ending::Lost)
        .map(|night| (night.longest, night.longest_at))
        .collect();
    waits.sort_unstable_by_key(|(ms, _)| *ms);
    let (worst, at) = *waits.last()?;
    let long = waits.iter().filter(|(ms, _)| *ms >= 1000).count();
    // One night in four is no accident.
    (long * 4 >= waits.len()).then(|| {
        format!(
            "In {long} of {} nights somebody waits longer than a second for an answer. The longest was {:.1} s, at {}.",
            waits.len(),
            worst as f64 / 1000.0,
            clock(forecast.hour + forecast.zone + at as i64)
        )
    })
}

pub fn named(change: &Change) -> String {
    match change {
        Change::Memory { mib } => format!("{mib} MB of memory, given while it runs"),
        Change::Restart => "a restart before the night".into(),
        Change::Command { command } => format!("`{}`", shortened(command, 40)),
    }
}

pub fn checked(rehearsal: &Rehearsal) -> String {
    let span = spent(rehearsal.span);
    let answers = if rehearsal.visits == 0 {
        "nobody came".to_owned()
    } else {
        format!(
            "{} of {} visitors got the answer they really got",
            grouped(rehearsal.same as u64),
            grouped(rehearsal.visits as u64)
        )
    };
    let memory = match rehearsal.memory.0.abs_diff(rehearsal.memory.1) {
        0 => "it had as much memory left, to the megabyte".to_owned(),
        apart => format!("its memory came within {apart} MB"),
    };
    let but = if rehearsal.good { "" } else { ", but did not do the same" };
    format!("A copy lived the same {span} as the real server{but}: {answers}, and {memory}.")
}

fn column(at: f64, length: u64) -> usize {
    ((at / length.max(1) as f64 * WIDE as f64) as usize).min(WIDE - 1)
}

/// How many columns and rows the terminal has: many, if it is none.
fn room() -> (usize, usize) {
    let mut size = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the kernel writes a winsize there, which this is.
    let known = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &raw mut size) } == 0;
    if known && size.ws_col > 0 && size.ws_row > 0 { (size.ws_col.into(), size.ws_row.into()) } else { (200, 200) }
}

/// What turns the lines a terminal shows into these. Only those that are others
/// are written: nothing flickers, and little goes over a slow connection.
fn over(old: &[String], new: &[String]) -> String {
    let mut words = String::new();
    let same = old.len() == new.len();
    if !old.is_empty() {
        words.push_str(&format!("\x1b[{}A", old.len()));
        if !same {
            words.push_str("\x1b[J");
        }
    }
    for (at, line) in new.iter().enumerate() {
        if !same {
            words.push_str(line);
        } else if old[at] != *line {
            words.push_str(&format!("\x1b[2K{line}"));
        }
        words.push('\n');
    }
    words
}

/// A strip is filled up to where it is known: a column no sample fell in is as the one before.
fn fill(strip: &mut Strip, at: usize, part: f64) {
    let from = strip.cells[..at].iter().rposition(Option::is_some).map_or(0, |last| last + 1);
    let before = from.checked_sub(1).and_then(|before| strip.cells[before]).unwrap_or(part);
    strip.cells[from..at].fill(Some(before));
    strip.cells[at] = Some(strip.cells[at].map_or(part, |known| known.min(part)));
}

/// The colour of a night in one of its columns, at that hour of the server's day.
fn cell(strip: &Strip, at: usize, now: i64) -> Option<[f64; 3]> {
    if strip.fell == Some(at) {
        return Some([255.0, 214.0, 170.0]);
    }
    let left = strip.cells[at]?;
    let burns = ((LOW - left) / LOW).clamp(0.0, 1.0);
    Some(mixed(sky(now), EMBER, burns))
}

fn sky(now: i64) -> [f64; 3] {
    let hour = now.rem_euclid(86_400) as f64 / 3600.0;
    let next = SKY.iter().position(|(at, _)| *at > hour).unwrap_or(SKY.len() - 1);
    let ((from, a), (to, b)) = (SKY[next - 1], SKY[next]);
    mixed(a, b, (hour - from) / (to - from))
}

fn mixed(a: [f64; 3], b: [f64; 3], part: f64) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// The hours of a night over its columns.
fn hours(from: i64, length: u64) -> String {
    let mut line = vec![' '; WIDE + 5];
    let every = if length > 16 * 3600 {
        4
    } else if length > 6 * 3600 {
        2
    } else {
        1
    } * 3600;
    let mut at = (from + every - 1).div_euclid(every) * every;
    while at < from + length as i64 {
        let start = column((at - from) as f64, length);
        for (n, c) in clock(at).chars().enumerate() {
            line[start + n] = c;
        }
        at += every;
    }
    line.into_iter().collect::<String>().trim_end().to_owned()
}

pub fn date(at: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (_, month, day, _) = civil(at);
    let weekday = (at.div_euclid(86_400) + 4).rem_euclid(7);
    format!("{} {day} {}", DAYS[weekday as usize], MONTHS[month as usize - 1])
}

pub fn clock(at: i64) -> String {
    let (.., seconds) = civil(at);
    format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60)
}

pub fn spent(seconds: f64) -> String {
    let whole = seconds.round() as u64;
    match whole {
        1 => "1 second".into(),
        0..=99 => format!("{whole} seconds"),
        100..7200 => format!("{} min {} s", whole / 60, whole % 60),
        _ => format!("{} h {} min", whole / 3600, whole / 60 % 60),
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut said = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

fn shortened(words: &str, most: usize) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= most {
        words
    } else {
        format!("{}…", words.chars().take(most - 1).collect::<String>())
    }
}

pub fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_stand_over_their_columns() {
        let line = hours(18 * 3600, 12 * 3600);
        assert_eq!(line.find("18:00"), Some(0));
        assert_eq!(line.find("20:00"), Some(12));
        assert_eq!(line.find("04:00"), Some(60));
        assert_eq!(clock(1_798_740_000 + 3600), "19:00");
    }

    #[test]
    fn only_what_changed_is_written_again() {
        let lines = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        assert_eq!(over(&[], &lines(&["a", "b"])), "a\nb\n");
        assert_eq!(over(&lines(&["a", "b", "c"]), &lines(&["a", "B", "c"])), "\x1b[3A\n\x1b[2KB\n\n");
        assert_eq!(over(&lines(&["a", "b"]), &lines(&["a"])), "\x1b[2A\x1b[Ja\n");
    }

    #[test]
    fn a_strip_knows_no_more_than_it_was_told() {
        let mut strip = Strip { cells: vec![None; WIDE], ..Strip::default() };
        fill(&mut strip, 0, 0.9);
        fill(&mut strip, 4, 0.5);
        fill(&mut strip, 4, 0.6);
        assert_eq!(strip.cells[..6], [Some(0.9), Some(0.9), Some(0.9), Some(0.9), Some(0.5), None]);
    }

    #[test]
    fn a_server_that_is_down_is_told_so() {
        let odds = Odds::of(8, 8);
        let down = |last| Forecast { odds, when: Some(When { middle: 1, first: 0, last }), ..Forecast::default() };
        assert_eq!(headline(&down(30)), "It is down already.");
        assert_eq!(sure(&down(30)), "None of 8 copies answers anybody, from the first moment on.");
        assert!(headline(&down(600)).starts_with("It goes down"));
    }

    #[test]
    fn a_night_is_dark_and_a_morning_is_not() {
        let strip = |left| Strip { cells: vec![Some(left); WIDE], fell: None };
        let [night, morning] = [3, 7].map(|hour| cell(&strip(1.0), 0, hour * 3600).unwrap());
        assert_eq!(night, SKY[0].1);
        assert!(morning[0] > 240.0);
        assert_eq!(cell(&strip(0.0), 0, 3 * 3600), Some(EMBER));
        assert_eq!(sky(86_400 * 3 - 1).map(f64::round), sky(0));
    }

    #[test]
    fn a_night_is_told_as_it_went() {
        let growth = |at: f64, over: f64| Some(Growth { process: "node".into(), from: 243, to: 423, at, over });
        let night = |killed, growth| Told {
            end: Ending::Down,
            at: Some(25_203.0),
            cause: Some(Cause::Memory { process: "node".into(), killed }),
            growth,
            ..Told::default()
        };
        // Dusk at 20:00:00.
        let hour = 20 * 3600;
        let sudden = night(true, growth(25_200.0, 4.6));
        assert_eq!(
            became(&sudden, hour),
            "goes down at 03:00: node grows from 243 MB to 423 MB, and the kernel kills it"
        );
        assert_eq!(
            why(&sudden, hour).as_deref(),
            Some("At 03:00 node grows from 243 MB to 423 MB in 5 seconds. The server does not have that much.")
        );
        assert_eq!(
            why(&night(true, growth(0.0, 25_200.0)), hour).as_deref(),
            Some(
                "Node grows all the time, from 243 MB at 20:00 to 423 MB at 03:00. The server does not have that much."
            )
        );
        assert_eq!(why(&night(true, None), hour).as_deref(), Some("It is out of memory, and the kernel kills node."));
        let still = night(false, None);
        assert_eq!(
            stuck(&[&sudden, &still, &still]).as_deref(),
            Some("In 1 of these 3 nights the kernel kills it at once. In the other 2 the whole server stands still.")
        );
        assert_eq!(stuck(&[&Told { end: Ending::Down, cause: Some(Cause::Exited), ..Told::default() }]), None);
    }

    #[test]
    fn what_becomes_of_it_then_is_told_by_the_nights_that_show_it() {
        let told = |ends: &[Then]| {
            let night =
                |then: &Then| Told { end: Ending::Down, at: Some(25_200.0), then: Some(*then), ..Told::default() };
            then(&Forecast { nights: ends.iter().map(night).collect(), ..Forecast::default() })
        };
        let (back, killed) = (|at| Then::Back { at }, |at| Then::Ended { at, killed: true });
        assert_eq!(told(&[]), None);
        assert_eq!(
            told(&[back(25_327.0)]).as_deref(),
            Some("One of these nights was lived on: it is back by itself after 2 minutes.")
        );
        assert_eq!(
            told(&[killed(25_462.0), killed(25_456.0)]).as_deref(),
            Some("2 of these nights were lived on: in each, the kernel kills it after 4 minutes.")
        );
        assert_eq!(
            told(&[back(25_375.0), killed(25_462.0), back(25_327.0), Then::Still { until: 43_200.0 }]).as_deref(),
            Some(
                "4 of these nights were lived on. In 2 it is back by itself after 2 to 3 minutes. In 1 the kernel kills it after 4 minutes. In 1 it is still down 5 hours later."
            )
        );
        assert_eq!(
            [lasting(1.0, 1.0), lasting(31.4, 58.0), lasting(3500.0, 3700.0)],
            ["a second", "31 to 58 seconds", "58 to 62 minutes"]
        );
        let night = Told {
            end: Ending::Down,
            at: Some(25_200.0),
            cause: Some(Cause::Silent),
            then: Some(back(25_390.0)),
            ..Told::default()
        };
        assert_eq!(
            became(&night, 20 * 3600),
            "goes down at 03:00: it runs, but answers nobody. It is back by itself at 03:03"
        );
    }

    #[test]
    fn what_it_needs_is_told_of_what_there_is_to_be_afraid_of() {
        let told = |down, above, below| {
            // Dusk at 20:00.
            let forecast = Forecast { hour: 20 * 3600, odds: Odds::of(down, 24), ..Forecast::default() };
            tipped(&Tipping { what: Measure::Memory, at: 6 * 3600 + 59 * 60, needs: 218, above, below }, &forecast)
        };
        assert_eq!(
            told(14, (0, 7), (14, 17)),
            "With at least 218 MB of memory left at 02:59 it goes down in none of 7 nights. With less, in 14 of 17 nights."
        );
        assert!(told(23, (0, 1), (23, 23)).ends_with("goes down in 0 of 1 night. With less, in all 23 nights."));
        assert!(told(0, (0, 18), (5, 6)).contains("it falls over in none of 18 nights."));
    }

    #[test]
    fn what_is_ahead_is_the_night_or_less() {
        // From nine in the evening on.
        let ahead = |length| ahead(&Forecast { hour: 1_798_675_200 + 21 * 3600, length, ..Forecast::default() });
        assert_eq!(ahead(10 * 3600), "the night");
        assert_eq!(ahead(1800), "the next 30 minutes");
        assert_eq!(ahead(3600), "the next hour");
        assert_eq!(ahead(5400), "the next 90 minutes");
        assert_eq!(ahead(3 * 3600), "the next 3 hours");
        assert_eq!(ahead(5 * 3600 + 1200), "the next 5 hours and 20 minutes");
    }

    #[test]
    fn long_words_go_over_lines() {
        assert_eq!(wrapped("one two three four", 9), ["one two", "three", "four"]);
        assert_eq!(wrapped("incomprehensibilities", 9), ["incomprehensibilities"]);
    }

    #[test]
    fn numbers_and_spans_read_well() {
        assert_eq!([grouped(7), grouped(1234), grouped(1_234_567)], ["7", "1,234", "1,234,567"]);
        assert_eq!([spent(31.4), spent(250.0), spent(29_520.0)], ["31 seconds", "4 min 10 s", "8 h 12 min"]);
    }
}
