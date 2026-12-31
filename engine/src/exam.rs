//! Puts the forecasts to the test. The demo's town has a month of nights,
//! and its shop's log only knows the first two weeks of them. Each evening
//! that is left gets a forecast of its own, made of what the log says by
//! then, and one copy more lives the night that really comes. So what was
//! said can be held against what came, evening by evening.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, ensure};
use virtax::Machine;

use crate::cluster::Cluster;
use crate::demo::{self, Town};
use crate::forecast::{self, Ending, Forecast, Told};
use crate::store::Host;
use crate::tonight::{self, Future};
use crate::verdict::Odds;

pub struct Evening {
    /// When its night begins, in unix seconds.
    pub hour: i64,
    /// What the plausible nights came to, and how many visitors they had on average.
    pub said: Odds,
    pub expected: usize,
    /// The night that came.
    pub came: Told,
}

impl Evening {
    fn went_down(&self) -> f64 {
        f64::from(u8::from(self.came.end == Ending::Down))
    }
}

/// Has the server of a forecast live every evening the town has left, as it
/// was when it was captured. `say` is told of each as it is over. When it is
/// stopped, the evenings until then count.
pub async fn sit(
    cluster: &Cluster,
    host: &Host,
    machine: &Machine,
    forecast: &Forecast,
    nights: usize,
    stop: &Arc<AtomicBool>,
    say: impl Fn(&Evening),
) -> anyhow::Result<Vec<Evening>> {
    let town = Town::new(demo::made(machine), forecast.zone)?;
    let kept = forecast.kept.as_ref().context("the capture this forecast was made from was not kept")?;
    let unseen = town.unseen(forecast.hour, forecast.length);
    ensure!(!unseen.is_empty(), "the town has no nights left that the shop's log does not know");
    let work = forecast::later(cluster, host, forecast, "exam", stop.clone()).await?;
    let mut evenings = Vec::new();
    for (ahead, plan) in unseen {
        let hour = forecast.hour + ahead * 86_400;
        let (_, plausible) = tonight::futures(
            &town.known(hour),
            hour,
            Duration::from_secs(forecast.length),
            nights,
            &kept.check,
            &kept.host,
            kept.seed.wrapping_add(ahead as u64),
        );
        let expected = plausible.iter().map(|future| future.plan.visits.len()).sum::<usize>() / plausible.len().max(1);
        let real = Future { plan, ago: -ahead, scale: 1.0 };
        let futures: Vec<Future> = std::iter::once(real).chain(plausible).collect();
        let mut lived = forecast::live_these(&work, &futures).await;
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let came = lived.remove(0);
        if came.end == Ending::Lost {
            continue;
        }
        let evening = Evening { hour, said: forecast::odds(&lived), expected, came };
        say(&evening);
        evenings.push(evening);
    }
    Ok(evenings)
}

/// How far what was said was from what came, squared and on average: 0 is
/// perfect, and whoever always says 50% gets 0.25.
pub fn error(evenings: &[Evening]) -> f64 {
    let far = evenings.iter().map(|evening| (evening.said.chance() - evening.went_down()).powi(2));
    far.sum::<f64>() / evenings.len().max(1) as f64
}

/// In how many nights it went down, and in how many the forecasts added up said it would.
pub fn came_and_said(evenings: &[Evening]) -> (f64, f64) {
    evenings.iter().fold((0.0, 0.0), |(came, said), evening| (came + evening.went_down(), said + evening.said.chance()))
}
