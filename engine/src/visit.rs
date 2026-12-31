//! Walking into a night: a copy lives it up to a moment before it goes down,
//! in time lapse, and is then let go at the pace of the world. Its clock says
//! three in the morning, its visitors go on coming, and whoever is in it can
//! look around while it happens.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use virtax::MachineId;

use crate::cluster::{Cluster, Waiting};
use crate::crowd::Plan;
use crate::forecast::{self, Forecast};
use crate::night::{self, Asked, Door, End, News, Over, Watch};
use crate::{now, tonight};

/// A copy that is in the middle of its night.
pub struct Inside {
    pub machine: MachineId,
    door: Door,
    /// Who comes from here on.
    plan: Arc<Plan>,
    /// What they get.
    watch: Arc<Mutex<Watch>>,
}

/// Has a copy live a night of a forecast up to `until`. It is left paused.
/// `far` is told as it goes how far into the night it is.
pub async fn walk_in(
    cluster: &Cluster,
    forecast: &Forecast,
    n: usize,
    until: Duration,
    stop: &Arc<AtomicBool>,
    say: impl Fn(&str),
    far: impl Fn(Duration) + Send + 'static,
) -> anyhow::Result<Inside> {
    let night = forecast.nights.get(n).with_context(|| format!("the forecast has {} nights", forecast.nights.len()))?;
    let kept = forecast.kept.as_ref().context("the capture this forecast was made from was not kept")?;
    let point = cluster.point(&kept.point).await.context(
        "the capture this forecast was made from is gone: \
         a later forecast of the machine, or `nightcast clear`, has removed it",
    )?;
    let network = cluster.network().await?;
    // Not the forecast's own name: whoever clears up after that one leaves this alone.
    let made_for = format!("{}-visit", forecast.id);

    say("reading its past again");
    let scout = cluster.copy(&point, &network, &made_for, "visit-scout", None, None).await?;
    let history = async {
        cluster.resume(&scout.id).await?;
        forecast::past(cluster, &scout.id, &kept.logs).await
    };
    let history = history.await;
    let _ = cluster.remove(&scout.id).await;
    let (_, futures) = tonight::futures(
        &history?,
        forecast.hour,
        Duration::from_secs(forecast.length),
        forecast.nights.len(),
        &kept.check,
        &kept.host,
        kept.seed,
    );
    let plan = futures.get(n).context("the forecast has fewer nights than it says")?.plan.clone();
    ensure!(
        plan.visits.len() == night.visits,
        "night {} cannot be made again: it had {} visits, and this version of nightcast makes {} of the same log",
        n + 1,
        night.visits,
        plan.visits.len()
    );

    ensure!(!stop.load(Ordering::Relaxed), "stopped");
    say("living the night up to there");
    let hour = forecast.hour * 1_000_000_000;
    let copy = cluster
        .copy(&point, &network, &made_for, &format!("visit-{}", n + 1), Some(hour - 1_000_000_000), None)
        .await?;
    let door = Door { machine: copy.id.to_string(), address: copy.address, port: forecast.basis.port };
    let inside = enter(&copy, door, plan, hour, until, stop, far).await;
    if inside.is_err() {
        let _ = cluster.remove(&copy.id).await;
    }
    inside
}

/// Has a copy that waits live a night that begins at `hour`, up to `until`,
/// and leaves it paused there.
pub async fn enter(
    copy: &Waiting,
    door: Door,
    plan: Arc<Plan>,
    hour: i64,
    until: Duration,
    stop: &Arc<AtomicBool>,
    far: impl Fn(Duration) + Send + 'static,
) -> anyhow::Result<Inside> {
    let night = {
        let (door, paused, plan, stop) = (door.clone(), copy.hour, plan.clone(), stop.clone());
        tokio::task::spawn_blocking(move || -> anyhow::Result<night::Night> {
            let copy = night::Copy::join(&door, paused)?;
            let asked =
                Asked { plan, hour, length: until, budget: Duration::from_secs(900), over: Over::Never, keep: false };
            Ok(copy.live(&asked, &stop, |news| {
                if let News::Sample(at, _) = news {
                    far(at);
                }
            }))
        })
        .await??
    };
    ensure!(!stop.load(Ordering::Relaxed), "stopped");
    match night.end {
        End::Dawn => {}
        End::Down { at, .. } => bail!("the copy went down before that, {at:.0?} into its night"),
        End::Unknown(why) => bail!("the copy did not get there: {why}"),
    }
    let from = until.as_millis() as u32;
    let visits = plan
        .visits
        .iter()
        .filter(|visit| visit.at >= from)
        .map(|visit| crate::crowd::Visit { at: visit.at - from, ..*visit })
        .collect();
    let plan = Arc::new(Plan { visits, pages: plan.pages.clone(), check: plan.check.clone(), host: plan.host.clone() });
    Ok(Inside { machine: copy.id.clone(), door, plan, watch: Arc::default() })
}

impl Inside {
    /// Lets it go: from now on its clock goes as fast as ours, and its
    /// visitors come at their hours until `stop`.
    pub async fn let_go(&self, cluster: &Cluster, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
        cluster.resume(&self.machine).await?;
        let (door, plan, watch, began) = (self.door.clone(), self.plan.clone(), self.watch.clone(), now());
        tokio::task::spawn_blocking(move || {
            // It ends with the machine: then there is nobody left to visit.
            let hears = |reply: &_| watch.lock().unwrap_or_else(PoisonError::into_inner).hears(reply);
            let _ = night::stroll(&door, &plan, began, i64::MAX, &stop, hears);
        });
        Ok(())
    }

    /// For how long nobody has had an answer from it, if nobody has.
    pub fn silent(&self) -> Option<Duration> {
        let since = self.watch.lock().unwrap_or_else(PoisonError::into_inner).since()?;
        Some(Duration::from_nanos((now() as u64).saturating_sub(since)))
    }
}
