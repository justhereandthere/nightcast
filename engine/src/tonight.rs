//! Plausible tonights, made from the nights there were.
//!
//! Every night of the last two weeks is asked what tonight would bring if it
//! were like that one: the same visitors at the same hours, more or fewer of
//! them as today was busier or quieter so far, and by a chance that is
//! anybody's. Not all are asked as often. Those that brought about as many as
//! this weekday did last week and the week before count most, so that a Friday
//! is not taken for a Tuesday, whichever days a country rests on.
//!
//! How far to trust today over the past (`TRUST`), how much chance to allow
//! (`SPREAD`) and what is alike (`ALIKE`) were chosen on two months of one
//! server's log, and tried on seven months of another's: see
//! `docs/how-well-it-forecasts.md`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::chance::Chance;
use crate::crowd::{Plan, Visit};
use crate::history::{History, Past};

const DAY: i64 = 86_400;
/// How much of today's difference from a past day is taken to last.
const TRUST: f64 = 0.4;
/// The width of what chance adds, in the logarithm of how many come.
const SPREAD: f64 = 0.1;
/// How far a night may be from what its weekday usually brings and still be
/// much like it, in the same logarithm.
const ALIKE: f64 = 0.3;
/// What a night counts that is nothing like it: tonight may be the exception.
const UNLIKE: f64 = 0.02;
/// The same as `SPREAD`, for a server that has not had a whole night yet. In
/// the log the rule was chosen on, the next twelve hours are this far from the
/// pace of the last three.
const STRANGE: f64 = 0.6;
/// The hours before now that say how busy today is.
const LATELY: i64 = 3 * 3600;
/// How many days back are asked.
const DAYS: i64 = 14;
/// For how long nobody may come to a server that many come to.
const SILENCE: i64 = 1800;
/// How far a visitor who is a second one of somebody comes before or after.
const APART: f64 = 900.0;

/// One plausible tonight.
#[derive(Debug, Clone)]
pub struct Future {
    pub plan: Arc<Plan>,
    /// The day it is like: how many days ago.
    pub ago: i64,
    /// How many visitors come for each that came then.
    pub scale: f64,
}

/// What the past allows to be said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// So many whole nights of a log.
    Nights(usize),
    /// Less than a night: the pace of these last seconds goes on.
    Pace(i64),
    /// Nobody came, or no log was given: the server is left to itself.
    Nobody,
}

/// The visits from `from` up to `until`.
fn between(visits: &[Past], from: i64, until: i64) -> &[Past] {
    let first = visits.partition_point(|visit| visit.at < from);
    let last = visits.partition_point(|visit| visit.at < until);
    &visits[first..last.max(first)]
}

/// The past days a log tells whole nights of, as days before `now`, and how
/// many came in each of those nights.
fn days(history: &History, now: i64, length: i64) -> Vec<(i64, usize)> {
    let Some((first, last)) = history.visits.first().zip(history.visits.last()) else { return Vec::new() };
    let told: Vec<(i64, usize, i64)> = (1..=DAYS)
        .filter(|ago| {
            let at = now - ago * DAY;
            at - LATELY >= first.at - 600 && at + length <= last.at + 600
        })
        .map(|ago| {
            let night = between(&history.visits, now - ago * DAY, now - ago * DAY + length);
            let gap = night.windows(2).map(|two| two[1].at - two[0].at).max().unwrap_or(length);
            (ago, night.len(), gap)
        })
        .collect();
    let mut counts: Vec<usize> = told.iter().map(|(_, count, _)| *count).collect();
    counts.sort_unstable();
    let usual = counts.get(counts.len() / 2).copied().unwrap_or_default() as i64;
    // Half an hour of silence in which a hundred would usually have come is a log that was not kept.
    let kept = |gap: i64| gap <= SILENCE || gap * usual / length.max(1) < 100;
    told.into_iter().filter(|(_, _, gap)| kept(*gap)).map(|(ago, came, _)| (ago, came)).collect()
}

/// How much each of these nights counts.
fn weights(days: &[(i64, usize)]) -> Vec<f64> {
    let many = |came: usize| (came as f64 + 1.0).ln();
    let same: Vec<f64> = days.iter().filter(|(ago, _)| ago % 7 == 0).map(|(_, came)| many(*came)).collect();
    if same.is_empty() {
        return vec![1.0; days.len()];
    }
    let usual = same.iter().sum::<f64>() / same.len() as f64;
    days.iter().map(|(_, came)| UNLIKE + (-((many(*came) - usual) / ALIKE).powi(2) / 2.0).exp()).collect()
}

/// `count` of the days, each as often as its weight has it, in any order.
fn drawn(days: &[(i64, usize)], count: usize, chance: &mut Chance) -> Vec<i64> {
    let weights = weights(days);
    let all: f64 = weights.iter().sum();
    let (first, mut upto) = (chance.part(), 0.0);
    let mut drawn = Vec::with_capacity(count);
    for ((ago, _), weight) in days.iter().zip(weights) {
        upto += weight / all * count as f64;
        while drawn.len() < count && drawn.len() as f64 + first < upto {
            drawn.push(*ago);
        }
    }
    // What rounding left out.
    drawn.resize(count, days[days.len() - 1].0);
    chance.shuffle(&mut drawn);
    drawn
}

/// `count` plausible nights of `length` from `now` on, and what they rest on.
pub fn futures(
    history: &History,
    now: i64,
    length: Duration,
    count: usize,
    check: &str,
    host: &str,
    seed: u64,
) -> (Basis, Vec<Future>) {
    let length = length.as_secs() as i64;
    let mut chance = Chance::new(seed);
    let pages = Arc::new(history.pages.clone());
    let plan =
        |visits: Vec<Visit>| Arc::new(Plan { visits, pages: pages.clone(), check: check.into(), host: host.into() });
    let days = days(history, now, length);
    if days.is_empty() {
        return paced(history, now, length, count, &plan, &mut chance);
    }
    let level = between(&history.visits, now - LATELY, now).len() as f64;
    let futures = drawn(&days, count, &mut chance)
        .into_iter()
        .map(|ago| {
            let then = now - ago * DAY;
            let past = between(&history.visits, then - LATELY, then).len() as f64;
            // A log that ends before now says nothing of today.
            let today = if history.visits.last().is_some_and(|last| last.at < now - LATELY) { past } else { level };
            let scale = ((today + 5.0) / (past + 5.0)).powf(TRUST) * (SPREAD * chance.bell()).exp();
            let scale = scale.clamp(0.1, 10.0);
            let visits = scaled(between(&history.visits, then, then + length), then, length, scale, &mut chance);
            Future { plan: plan(visits), ago, scale }
        })
        .collect();
    (Basis::Nights(days.len()), futures)
}

/// Whoever has more than one in so many of a night's visits, and more than a few, is not one person.
const SHARE: usize = 10;
const FEW: usize = 30;

/// A past night with `scale` visitors for each that came: each comes with all
/// of their visits, or not at all. Behind a proxy everybody has the same
/// address. Those come one visit at a time, or whole nights would be empty.
fn scaled(night: &[Past], then: i64, length: i64, scale: f64, chance: &mut Chance) -> Vec<Visit> {
    let last = length * 1000 - 1;
    // For each visitor: as whom they come, and how much later.
    let mut comes: HashMap<u32, Vec<(u32, i64)>> = HashMap::new();
    let mut second = u32::MAX;
    let mut visits = Vec::with_capacity((night.len() as f64 * scale) as usize + 16);
    let mut many: HashMap<u32, usize> = HashMap::new();
    night.iter().for_each(|past| *many.entry(past.who).or_default() += 1);
    for past in night {
        if many[&past.who] > FEW.max(night.len() / SHARE) {
            comes.remove(&past.who);
        }
        let as_whom = comes.entry(past.who).or_insert_with(|| {
            let times = scale.floor() as usize + usize::from(chance.part() < scale.fract());
            (0..times)
                .map(|time| {
                    if time == 0 {
                        return (past.who, 0);
                    }
                    second -= 1;
                    (second, ((chance.part() * 2.0 - 1.0) * APART * 1000.0) as i64)
                })
                .collect()
        });
        // A log tells the second: within it anybody may be first.
        let within = (chance.part() * 1000.0) as i64;
        for (who, later) in as_whom {
            // Who would come before the night or after it comes at its other end: nobody waits at its edge.
            let at = ((past.at - then) * 1000 + within + *later).rem_euclid(last + 1);
            visits.push(Visit { at: at as u32, who: *who, page: past.page });
        }
    }
    visits.sort_by_key(|visit| visit.at);
    visits
}

/// Nights of a server with less than a day of history: what came lately goes
/// on, ten minutes of it at a time, in any order.
fn paced(
    history: &History,
    now: i64,
    length: i64,
    count: usize,
    plan: &dyn Fn(Vec<Visit>) -> Arc<Plan>,
    chance: &mut Chance,
) -> (Basis, Vec<Future>) {
    const PIECE: i64 = 600;
    let first = history.visits.first().map_or(now, |visit| visit.at).max(now - DAY);
    let told = now - first;
    let whole = told / PIECE;
    let lately = between(&history.visits, now - whole * PIECE, now);
    let nobody = |chance: &mut Chance| {
        let _ = chance.any();
        Future { plan: plan(Vec::new()), ago: 0, scale: 0.0 }
    };
    if whole == 0 || lately.is_empty() {
        return (Basis::Nobody, (0..count).map(|_| nobody(chance)).collect());
    }
    let futures = (0..count)
        .map(|_| {
            let scale = (STRANGE * chance.bell()).exp().clamp(0.1, 10.0);
            let mut visits = Vec::new();
            for at in 0..length.div_euclid(PIECE) + 1 {
                let piece = now - (chance.below(whole as usize) as i64 + 1) * PIECE;
                for mut visit in scaled(between(lately, piece, piece + PIECE), piece, PIECE, scale, chance) {
                    let when = at * PIECE * 1000 + i64::from(visit.at);
                    if when < length * 1000 {
                        visit.at = when as u32;
                        visits.push(visit);
                    }
                }
            }
            visits.sort_by_key(|visit| visit.at);
            Future { plan: plan(visits), ago: 0, scale }
        })
        .collect();
    (Basis::Pace(told), futures)
}

/// What really came between two moments, to be lived again.
pub fn again(history: &History, from: i64, until: i64, check: &str, host: &str) -> Plan {
    let visits = between(&history.visits, from, until)
        .iter()
        .map(|past| Visit { at: ((past.at - from) * 1000) as u32, who: past.who, page: past.page })
        .collect();
    Plan { visits, pages: Arc::new(history.pages.clone()), check: check.into(), host: host.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_740_000;
    const NIGHT: Duration = Duration::from_secs(12 * 3600);

    /// `days` whole days before now, `an_hour` visits in each hour, today `today` times as many.
    fn past(days: i64, an_hour: i64, today: i64) -> History {
        let mut history = History { pages: vec!["/".into(), "/b".into()], ..History::default() };
        for at in (NOW - days * DAY..NOW).step_by((3600 / an_hour) as usize) {
            for copy in 0..if at >= NOW - LATELY { today } else { 1 } {
                history.visits.push(Past {
                    at,
                    who: (at / 60 % 500 + copy * 1000) as u32,
                    page: (at % 2) as u32,
                    status: 200,
                });
            }
        }
        history
    }

    #[test]
    fn every_past_night_is_asked_as_often() {
        let (basis, futures) = futures(&past(10, 60, 1), NOW, NIGHT, 27, "/", "shop", 1);
        assert_eq!(basis, Basis::Nights(9));
        for ago in 1..=9 {
            assert_eq!(futures.iter().filter(|future| future.ago == ago).count(), 3, "{ago} days ago");
        }
        for future in &futures {
            let came = future.plan.visits.len() as f64 / 720.0;
            assert!((came / future.scale - 1.0).abs() < 0.12, "{came} for {}", future.scale);
            assert!(future.plan.visits.is_sorted_by_key(|visit| visit.at));
            assert!(future.plan.visits.iter().all(|visit| u64::from(visit.at) < NIGHT.as_millis() as u64));
        }
    }

    #[test]
    fn behind_a_proxy_no_night_is_empty() {
        let mut history = past(10, 60, 1);
        history.visits.iter_mut().for_each(|visit| visit.who = 0);
        let (_, futures) = futures(&history, NOW, NIGHT, 27, "/", "shop", 1);
        for future in &futures {
            let came = future.plan.visits.len() as f64 / 720.0;
            assert!((came / future.scale - 1.0).abs() < 0.15, "{came} for {}", future.scale);
        }
    }

    #[test]
    fn a_quiet_hour_is_no_hole_in_the_log() {
        let told = |quiet: i64| {
            let mut history = past(10, 900, 1);
            history.visits.retain(|visit| !(0..quiet).contains(&((visit.at - NOW).rem_euclid(DAY) - 4 * 3600)));
            futures(&history, NOW, NIGHT, 5, "/", "shop", 1).0
        };
        assert_eq!(told(25 * 60), Basis::Nights(9));
        assert!(matches!(told(3 * 3600), Basis::Pace(_)));
    }

    #[test]
    fn a_night_counts_as_it_is_like_this_weekday() {
        // Two days in seven bring a third as many, and tonight is one of them.
        let days: Vec<(i64, usize)> =
            (1..=14).map(|ago| (ago, if matches!(ago % 7, 0 | 1) { 200 } else { 600 })).collect();
        let mut counts = [0; 15];
        let mut chance = Chance::new(3);
        for _ in 0..100 {
            let drawn = drawn(&days, 24, &mut chance);
            assert_eq!(drawn.len(), 24);
            for ago in drawn {
                counts[ago as usize] += 1;
            }
        }
        let quiet: i32 = [1, 7, 8, 14].map(|ago| counts[ago]).iter().sum();
        assert!((2_250..2_350).contains(&quiet), "{counts:?}");
        assert!(counts[1..].iter().all(|count| *count > 0), "none is out of the question: {counts:?}");
        // Without a week of nights nobody knows what is usual.
        assert_eq!(weights(&days[..6]), [1.0; 6]);
    }

    #[test]
    fn a_busy_day_is_followed_by_a_busier_night() {
        let middle = |today| {
            let (_, futures) = futures(&past(14, 60, today), NOW, NIGHT, 200, "/", "shop", 5);
            futures.iter().map(|future| future.scale.ln()).sum::<f64>() / 200.0
        };
        assert!(middle(1).abs() < 0.05);
        let expected = TRUST * (4.0f64).ln();
        assert!((middle(4) - expected).abs() < 0.08, "{} for {expected}", middle(4));
    }

    #[test]
    fn a_log_with_a_hole_in_it_is_not_a_quiet_night() {
        let mut history = past(6, 60, 1);
        history.visits.retain(|visit| !(NOW - 3 * DAY + 7200..NOW - 3 * DAY + 20000).contains(&visit.at));
        assert_eq!(days(&history, NOW, 43_200).iter().map(|(ago, _)| *ago).collect::<Vec<_>>(), [1, 2, 4, 5]);
    }

    #[test]
    fn a_young_server_goes_on_as_it_does() {
        let mut history = past(1, 60, 1);
        history.visits.retain(|visit| visit.at > NOW - 7200);
        let (basis, futures) = futures(&history, NOW, NIGHT, 200, "/", "shop", 1);
        assert!(matches!(basis, Basis::Pace(7000..7200)));
        let mut came: Vec<f64> = futures.iter().map(|future| future.plan.visits.len() as f64 / 720.0).collect();
        came.sort_by(f64::total_cmp);
        assert!((came[100] - 1.0).abs() < 0.15, "{came:?}");
        assert!(came[20] < 0.6 && came[180] > 1.7, "nobody knows yet how its nights are: {came:?}");
        let (basis, futures) = super::futures(&History::default(), NOW, NIGHT, 3, "/", "shop", 1);
        assert_eq!((basis, futures.len(), futures[0].plan.visits.len()), (Basis::Nobody, 3, 0));
    }
}
