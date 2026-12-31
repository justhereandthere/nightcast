//! What Nightcast asks of virtax: a point of the machine, copies of it on a
//! network of their own that leads nowhere, and their removal afterwards.
//! The machine itself is only ever captured and read.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use tokio_stream::StreamExt;
use virtax::{
    Arrival, Block, Bytes, Client, DiskId, DiskState, Egress, Ended, Exec, Machine, MachineId, Net, NetworkId, Point,
    PointId, Written,
};

use crate::{now, probe};

/// The label on everything Nightcast makes: the forecast it was made for.
pub const LABEL: &str = "nightcast";
/// The label on a capture: the machine it is of.
const OF: &str = "nightcast-of";
const NETWORK: &str = "nightcast";
/// The label on what belongs to a demo: which one.
const DEMO: &str = "nightcast-demo";
/// Where the probe may be put, the first place that takes it: a file system
/// in memory rather than the copy's disk.
const PLACES: [&str; 3] = ["/run/nightcast-probe", "/tmp/nightcast-probe", "/nightcast-probe"];

#[derive(Clone)]
pub struct Cluster {
    client: Client,
}

/// A copy that waits, paused, for its night.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub id: MachineId,
    pub address: Ipv4Addr,
    /// What its clock said when it was paused, as near as we know, in unix nanoseconds.
    pub hour: i64,
}

/// What a command said, and how it ended.
#[derive(Debug, Clone)]
pub struct Said {
    pub code: i32,
    pub words: String,
}

/// What is done to a copy before its night.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Change {
    /// It is given this much memory, in MiB, while it runs.
    Memory { mib: u64 },
    /// It is started anew.
    Restart,
    /// A command is run in it.
    Command { command: String },
}

fn arrived(arrival: Arrival) -> anyhow::Result<Machine> {
    match arrival {
        Arrival::Arrived(machine) => Ok(machine),
        Arrival::CalledOff { why, doing, .. } => bail!("its {doing} was called off: {why}"),
        Arrival::Overtaken(machine) => bail!("somebody wanted {} {} meanwhile", machine.id, machine.wanted),
    }
}

/// Where a machine is on its network.
pub fn address(machine: &Machine) -> Option<Ipv4Addr> {
    machine.shape.nets().find_map(|net| net.address.as_deref()?.split('/').next()?.parse().ok())
}

impl Cluster {
    pub async fn connect() -> anyhow::Result<Self> {
        let client = Client::from_env()
            .await
            .context("virtax cannot be reached: set VIRTAX_API and VIRTAX_API_KEY, as for vx")?;
        Ok(Self { client })
    }

    /// A machine, by its id or its name.
    pub async fn machine(&self, named: &str) -> anyhow::Result<Machine> {
        if named.starts_with("mch_") {
            return Ok(self.client.machines().get(named.parse::<MachineId>()?).await?);
        }
        let all = self.client.machines().list().await?;
        let mut found = all.into_iter().filter(|machine| machine.name == named && !machine.labels.contains_key(LABEL));
        let first = found.next().with_context(|| format!("there is no machine named {named}"))?;
        ensure!(found.next().is_none(), "several machines are named {named}: give the id of the one you mean");
        Ok(first)
    }

    /// The machines somebody may want a forecast of: every one that runs and is not a copy of ours.
    pub async fn machines(&self) -> anyhow::Result<Vec<Machine>> {
        let all = self.client.machines().list().await?;
        Ok(all.into_iter().filter(|machine| !machine.labels.contains_key(LABEL)).collect())
    }

    pub async fn capture(&self, machine: &MachineId, forecast: &str) -> anyhow::Result<(Point, i64, Duration)> {
        let start = Instant::now();
        let at = now();
        let point = self
            .client
            .machine(machine)
            .capture()
            .name(format!("nightcast {forecast}"))
            .label(LABEL, forecast)
            .label(OF, machine.to_string())
            .await?;
        let point = self.client.point(&point.id).ready().await?;
        if let virtax::PointState::Failed { why } = &point.state {
            bail!("the machine could not be captured: {why}");
        }
        Ok((point, at, start.elapsed()))
    }

    /// The network copies live on. Nothing leaves it, and nothing of the
    /// cluster's own is on it.
    pub async fn network(&self) -> anyhow::Result<NetworkId> {
        let known = self.client.networks().list().label(LABEL, NETWORK).await?;
        if let Some(network) = known.into_iter().next() {
            return Ok(network.id);
        }
        Ok(self.client.networks().create().name(NETWORK).label(LABEL, NETWORK).await?.id)
    }

    /// Makes a copy that carries on from the point, puts the probe in it, and
    /// pauses it. `hour` is the hour it is to take itself to be at, if not now.
    pub async fn copy(
        &self,
        point: &Point,
        network: &NetworkId,
        forecast: &str,
        name: &str,
        hour: Option<i64>,
        change: Option<&Change>,
    ) -> anyhow::Result<Waiting> {
        let mut disks = BTreeMap::new();
        let result = self.copied(point, network, forecast, name, hour, change, &mut disks).await;
        match result {
            Ok((id, address, hour)) => Ok(Waiting { id, address, hour }),
            Err(error) => {
                // Nothing of a copy that did not come to be is left behind.
                self.clear(forecast, Some(name), None).await;
                for disk in disks.into_values() {
                    let _ = self.client.disk(&disk).remove().await;
                }
                Err(error.context(format!("the copy {name} could not be made")))
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "what one copy is")]
    async fn copied(
        &self,
        point: &Point,
        network: &NetworkId,
        forecast: &str,
        name: &str,
        hour: Option<i64>,
        change: Option<&Change>,
        disks: &mut BTreeMap<String, DiskId>,
    ) -> anyhow::Result<(MachineId, Ipv4Addr, i64)> {
        for disk in &point.disks {
            let copy = self.client.disk(&disk.disk).copy().name(name).label(LABEL, forecast).wait().await?;
            disks.insert(disk.name.clone(), copy.id);
        }
        let boot = disks.get("boot").context("the point has no boot disk")?;
        let mut create = self.client.machines().create_from_point(&point.id, boot).name(name).label(LABEL, forecast);
        for block in point.shape.blocks().filter(|block| !block.is_boot()) {
            let disk = disks.get(&block.name).context("a disk of the point's is missing")?;
            let mut copy = Block::new(&block.name, disk);
            if let Some(at) = &block.mount_at {
                copy = copy.mount_at(at);
            }
            create = create.block(copy);
        }
        let nets: Vec<_> = point.shape.nets().collect();
        ensure!(!nets.is_empty(), "the machine is on no network, so nobody can visit it");
        for net in nets {
            create = create.net(Net::new(&net.name, network).egress(Egress::Nothing));
        }
        let mut machine = arrived(create.wait().await?)?;
        let handle = self.client.machine(&machine.id);
        // What starts anew has to be there again before anybody is sent to it.
        let open = match change {
            Some(Change::Restart | Change::Command { .. }) => self.ports(&machine.id).await?,
            _ => BTreeMap::new(),
        };
        match change {
            Some(Change::Memory { mib }) => machine = self.grow(&machine, *mib).await?,
            Some(Change::Restart) => {
                arrived(handle.stop().grace(Duration::from_secs(10)).wait().await?)?;
                machine = arrived(handle.start().wait().await?)?;
                self.opened(&machine.id, &open).await?;
            }
            Some(Change::Command { .. }) | None => {}
        }
        let address = address(&machine).context("the copy has no address")?;
        // A program that starts sets its timers by the clock it finds. So the
        // clock is set before a command starts anything, and the clock of a
        // machine that was started anew is left as it is.
        let hour = hour.filter(|_| change != Some(&Change::Restart));
        self.probed(&machine.id, hour).await?;
        let set = Instant::now();
        if let Some(Change::Command { command }) = change {
            let said = self.command(&machine.id, command).await?;
            ensure!(said.code == 0, "`{command}` ended with {}: {}", said.code, said.words.trim());
            self.opened(&machine.id, &open).await?;
        }
        arrived(handle.pause().wait().await?)?;
        Ok((machine.id, address, hour.map_or_else(now, |hour| hour + set.elapsed().as_nanos() as i64)))
    }

    /// Gives a running machine this much memory in all, and waits until its
    /// system has it: the cluster says yes as soon as it has noted it down.
    async fn grow(&self, machine: &Machine, mib: u64) -> anyhow::Result<Machine> {
        const MOST: Duration = Duration::from_secs(30);
        let had = machine.shape.memory.get() >> 20;
        ensure!(mib > had, "it has {had} MB of memory already");
        let has = async || {
            let said = self.command(&machine.id, "cat /proc/meminfo").await?;
            crate::fit::told(&said.words, "MemTotal:").context("it does not say how much memory it has")
        };
        // A little of what it is given goes into keeping track of it.
        let enough = has().await? + (mib - had) * 9 / 10;
        let start = Instant::now();
        let given = self.client.machine(&machine.id).resize().memory(Bytes::mib(mib)).await?;
        while has().await? < enough {
            ensure!(start.elapsed() < MOST, "it was given {mib} MB of memory, and its system has not taken them in");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(given)
    }

    /// The ports a machine takes connections on, and whether from anybody.
    pub async fn ports(&self, machine: &MachineId) -> anyhow::Result<BTreeMap<u16, bool>> {
        let said = self.command(machine, "cat /proc/net/tcp /proc/net/tcp6 2>/dev/null; true").await?;
        Ok(listening(&said.words))
    }

    /// Waits until a machine takes connections on these ports again.
    async fn opened(&self, machine: &MachineId, ports: &BTreeMap<u16, bool>) -> anyhow::Result<()> {
        const MOST: Duration = Duration::from_secs(60);
        let start = Instant::now();
        loop {
            let open = self.ports(machine).await.unwrap_or_default();
            let Some(missing) = ports.keys().find(|port| !open.contains_key(port)) else { return Ok(()) };
            ensure!(start.elapsed() < MOST, "a minute later nothing takes connections on port {missing} again");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Starts the probe in a machine that runs, and waits until it speaks.
    async fn probed(&self, machine: &MachineId, hour: Option<i64>) -> anyhow::Result<()> {
        let handle = self.client.machine(machine);
        let mut refused = None;
        for place in PLACES {
            let program = tokio_stream::once(probe::PROGRAM.to_vec());
            if let Err(error) = handle.fs().user("root").write(place, program, Some(0o755), None).await {
                refused = Some(anyhow::Error::from(error));
                continue;
            }
            let mut command = vec![place.to_owned()];
            if let Some(hour) = hour {
                command.extend(["--hour".to_owned(), hour.to_string()]);
            }
            let said = handle.exec(Exec::new(command).user("root").keep(), tokio_stream::empty()).await;
            let mut said = match said {
                Ok(said) => said,
                Err(error) => {
                    refused = Some(error.into());
                    continue;
                }
            };
            let ready = tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(words) = said.next().await {
                    match words? {
                        Written::Output(words) if words.starts_with(b"ready") => return Ok(()),
                        Written::Output(words) | Written::Errors(words) => {
                            bail!("the probe said: {}", String::from_utf8_lossy(&words).trim())
                        }
                        Written::Exited(how) => bail!("the probe ended at once: {how:?}"),
                        _ => {}
                    }
                }
                bail!("the probe said nothing")
            });
            match ready.await.context("the probe did not start in ten seconds").and_then(|ready| ready) {
                Ok(()) => return Ok(()),
                Err(error) => refused = Some(error),
            }
        }
        Err(refused.unwrap_or_else(|| anyhow::anyhow!("the probe has no place")))
            .context("the probe could not be started in the copy")
    }

    /// The disk that every demo's machine is copied from, made by the first.
    async fn image(&self) -> anyhow::Result<DiskId> {
        // Docker Hub turns away servers whose neighbours asked it for too much. Its mirror does not.
        let mut places = ["mirror.gcr.io/library/node:24-slim", "docker.io/library/node:24-slim"].into_iter();
        let mut known = self.client.disks().list().label(DEMO, "image").await?.into_iter().next();
        let mut why = String::new();
        loop {
            let id = if let Some(disk) = known.take() {
                disk.id
            } else {
                let Some(place) = places.next() else { bail!("the demo's image, node:24-slim, cannot be had: {why}") };
                self.client.disks().from_image(place).name("nightcast demo image").label(DEMO, "image").await?.id
            };
            let (disk, began) = (self.client.disk(&id), Instant::now());
            why = loop {
                let waits = match disk.get().await?.state {
                    DiskState::Ready => return Ok(id),
                    DiskState::Failed { why } => break why,
                    DiskState::Making { waiting } => waiting.unwrap_or_default(),
                };
                // A registry that turned us away goes on doing so for hours.
                let refused = !waits.is_empty() && !waits.starts_with("fetching");
                if began.elapsed() > Duration::from_secs(if refused { 15 } else { 300 }) {
                    break waits;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            };
            disk.remove().await?;
        }
    }

    /// Makes a demo's machine, which waits for its program to be written to `file`.
    pub async fn demo(&self, name: &str, file: &str, env: &[(&str, &str)]) -> anyhow::Result<MachineId> {
        let boot = self.client.disk(&self.image().await?).copy().name(name).label(DEMO, name).wait().await?;
        let network = self.client.networks().list().label(DEMO, "network").await?.into_iter().next();
        let network = match network {
            Some(network) => network.id,
            None => self.client.networks().create().name("nightcast demo").label(DEMO, "network").await?.id,
        };
        let size = virtax::Size::new(1, Bytes::mib(512)).most(virtax::Most::new().memory(Bytes::gib(2)));
        let mut create = self
            .client
            .machines()
            .create_oci(&boot.id, size)
            .name(name)
            .label(DEMO, name)
            .args([
                "sh".to_owned(),
                "-c".to_owned(),
                format!("until [ -s {file} ]; do sleep 0.1; done; exec node {file}"),
            ])
            .net(Net::new("eth0", &network).egress(Egress::Nothing));
        for (name, value) in env {
            create = create.env(*name, *value);
        }
        Ok(arrived(create.wait().await?)?.id)
    }

    /// Writes a file in a machine.
    pub async fn write(&self, machine: &MachineId, path: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        let pieces: Vec<Vec<u8>> = bytes.chunks(1 << 20).map(<[u8]>::to_vec).collect();
        self.client.machine(machine).fs().user("root").write(path, tokio_stream::iter(pieces), None, None).await?;
        Ok(())
    }

    /// Sets a machine's clock back, with the probe in it, and pauses it.
    pub async fn set_back(&self, machine: &MachineId, hour: i64) -> anyhow::Result<Ipv4Addr> {
        self.probed(machine, Some(hour)).await?;
        let paused = arrived(self.client.machine(machine).pause().wait().await?)?;
        address(&paused).context("the machine has no address")
    }

    /// Ends the probe in a machine that goes on without it.
    pub async fn unprobe(&self, machine: &MachineId) -> anyhow::Result<()> {
        let ends = "for one in /proc/[0-9]*; do \
                    case $(readlink $one/exe) in */nightcast-probe*) kill ${one#/proc/};; esac; done; \
                    rm -f /run/nightcast-probe /tmp/nightcast-probe /nightcast-probe";
        self.command(machine, ends).await?;
        Ok(())
    }

    /// Runs a command in a machine and has what it said.
    pub async fn command(&self, machine: &MachineId, command: &str) -> anyhow::Result<Said> {
        let run = Exec::new(["/bin/sh", "-c", command]).timeout(Duration::from_secs(60));
        let mut said = self.client.machine(machine).exec(run, tokio_stream::empty()).await?;
        let mut words = Vec::new();
        while let Some(part) = said.next().await {
            match part? {
                Written::Output(more) | Written::Errors(more) => words.extend(more),
                Written::Exited(virtax::Ended::Code(code)) => {
                    return Ok(Said { code, words: String::from_utf8_lossy(&words).into_owned() });
                }
                Written::Exited(virtax::Ended::Signal(signal)) => bail!("`{command}` was ended by {signal}"),
                _ => {}
            }
        }
        bail!("`{command}` never said how it ended")
    }

    /// Hands over what a file in a machine holds: the last `most` bytes of it.
    /// Says whether that was the whole.
    pub async fn read(
        &self,
        machine: &MachineId,
        path: &str,
        most: u64,
        mut take: impl FnMut(&[u8], bool),
    ) -> anyhow::Result<()> {
        let files = self.client.machine(machine).fs().user("root");
        let size = files.stat(path).await.with_context(|| format!("{path} cannot be read in the machine"))?.size.get();
        let from = size.saturating_sub(most);
        let mut parts = files.read(path, Some(Bytes::new(from)), None).await?;
        while let Some(part) = parts.next().await {
            if let virtax::Read::Chunk(bytes) = part? {
                take(&bytes, from == 0);
            }
        }
        Ok(())
    }

    /// What the machine's command wrote since it started.
    pub async fn written(&self, machine: &MachineId, mut take: impl FnMut(&[u8], bool)) -> anyhow::Result<()> {
        let mut lines = self.client.machine(machine).logs(false, None).await?;
        while let Some(line) = lines.next().await {
            let mut line = line?.line;
            line.push('\n');
            take(line.as_bytes(), true);
        }
        Ok(())
    }

    /// What a copy that went down but still stands has to say of it, now that
    /// its night is over. Its log is in its own memory: it is let go for a
    /// moment to be asked for it.
    pub async fn last_words(&self, copy: &MachineId) -> Option<String> {
        const MOST: Duration = Duration::from_secs(8);
        let asked = async {
            self.resume(copy).await.ok()?;
            let mut lines = self.client.machine(copy).logs(false, Some(200)).await.ok()?;
            let mut said = Vec::new();
            while let Some(Ok(line)) = lines.next().await {
                said.push(uncoloured(line.line.trim()));
            }
            telling(&said)
        };
        tokio::time::timeout(MOST, asked).await.ok().flatten()
    }

    /// Listens to a machine that is about to end by itself until it has: what
    /// it says that tells why, and how it ended. None if it goes on for `most`.
    pub async fn overhear(&self, machine: &MachineId, most: Duration) -> Option<String> {
        let mut lines = self.client.machine(machine).logs(true, Some(0)).await.ok()?;
        let said = Mutex::new(Vec::new());
        let hears = async {
            while let Some(Ok(line)) = lines.next().await {
                said.lock().unwrap_or_else(PoisonError::into_inner).push(uncoloured(line.line.trim()));
            }
            std::future::pending::<String>().await
        };
        let ends = async {
            loop {
                let how = self.ending(machine).await;
                // What it said last may still be on its way.
                tokio::time::sleep(Duration::from_millis(400)).await;
                if let Some(how) = how {
                    return how;
                }
            }
        };
        let how = tokio::select! {
            how = hears => how,
            how = ends => how,
            () = tokio::time::sleep(most) => return None,
        };
        let said = said.into_inner().unwrap_or_else(PoisonError::into_inner);
        Some(telling(&said).map_or(how.clone(), |words| format!("{words} ({how})")))
    }

    /// How a machine whose command has ended says that it did.
    pub async fn ending(&self, machine: &MachineId) -> Option<String> {
        Some(match self.client.machines().get(machine.clone()).await.ok()?.ended? {
            Ended::Code(code) => format!("it ended with code {code}"),
            Ended::Signal(signal) => format!("it was ended by the signal {signal}"),
        })
    }

    pub async fn pause(&self, machine: &MachineId) -> anyhow::Result<()> {
        arrived(self.client.machine(machine).pause().wait().await?)?;
        Ok(())
    }

    pub async fn resume(&self, machine: &MachineId) -> anyhow::Result<()> {
        arrived(self.client.machine(machine).resume().wait().await?)?;
        Ok(())
    }

    pub async fn start(&self, machine: &MachineId) -> anyhow::Result<()> {
        arrived(self.client.machine(machine).start().wait().await?)?;
        Ok(())
    }

    /// Makes a change to the real machine, asked for by whoever it belongs to.
    pub async fn apply(&self, machine: &MachineId, change: &Change) -> anyhow::Result<()> {
        let handle = self.client.machine(machine);
        match change {
            Change::Memory { mib } => {
                self.grow(&self.machine(machine.as_ref()).await?, *mib).await?;
            }
            Change::Restart => {
                arrived(handle.stop().grace(Duration::from_secs(30)).wait().await?)?;
                arrived(handle.start().wait().await?)?;
            }
            Change::Command { command } => {
                let said = self.command(machine, command).await?;
                ensure!(said.code == 0, "`{command}` ended with {}: {}", said.code, said.words.trim());
            }
        }
        Ok(())
    }

    /// Removes a copy and its disks.
    pub async fn remove(&self, copy: &MachineId) -> anyhow::Result<()> {
        let handle = self.client.machine(copy);
        // One that ended by itself is stopped already.
        let _ = handle.stop().force().wait().await;
        handle.remove().disks(virtax::RemoveDisks::All).await?;
        Ok(())
    }

    /// A capture that was kept.
    pub async fn point(&self, id: &str) -> anyhow::Result<Point> {
        Ok(self.client.points().get(id.parse::<PointId>()?).await?)
    }

    /// Removes the captures of a machine that were kept for older forecasts than this.
    pub async fn forget_older(&self, machine: &MachineId, forecast: &str) {
        let Ok(points) = self.client.points().list().label(OF, machine.to_string()).await else { return };
        for point in points.iter().filter(|point| point.labels.get(LABEL).is_some_and(|made_for| made_for != forecast))
        {
            let _ = self.client.point(&point.id).remove().await;
        }
    }

    /// Removes what a forecast left, or one copy of it: whatever carries its
    /// label, but for a capture that is to stay.
    pub async fn clear(&self, forecast: &str, name: Option<&str>, but: Option<&str>) -> usize {
        let mut gone = 0;
        let ours = |found: &str| name.is_none_or(|name| name == found);
        if let Ok(machines) = self.client.machines().list().label(LABEL, forecast).await {
            for machine in machines.into_iter().filter(|machine| ours(&machine.name)) {
                gone += usize::from(self.remove(&machine.id).await.is_ok());
            }
        }
        if name.is_none() {
            if let Ok(points) = self.client.points().list().label(LABEL, forecast).await {
                for point in points.into_iter().filter(|point| but != Some(point.id.as_ref())) {
                    gone += usize::from(self.client.point(&point.id).remove().await.is_ok());
                }
            }
            if let Ok(disks) = self.client.disks().list().label(LABEL, forecast).await {
                for disk in disks {
                    gone += usize::from(self.client.disk(&disk.id).remove().await.is_ok());
                }
            }
        }
        gone
    }

    /// The forecasts something is left of.
    pub async fn left(&self) -> anyhow::Result<Vec<String>> {
        let mut forecasts: Vec<String> = Vec::new();
        for machine in self.client.machines().list().await? {
            forecasts.extend(machine.labels.get(LABEL).cloned());
        }
        for point in self.client.points().list().await? {
            forecasts.extend(point.labels.get(LABEL).cloned());
        }
        for disk in self.client.disks().list().await? {
            forecasts.extend(disk.labels.get(LABEL).cloned());
        }
        forecasts.sort();
        forecasts.dedup();
        Ok(forecasts)
    }
}

/// What `/proc/net/tcp` says of who listens. Ports that are picked by chance,
/// at every start another, are left out.
fn listening(said: &str) -> BTreeMap<u16, bool> {
    const CHANCE: u16 = 32_768;
    let mut ports = BTreeMap::new();
    for line in said.lines() {
        let mut parts = line.split_whitespace().skip(1);
        let (Some((address, port)), _, Some("0A")) =
            (parts.next().and_then(|local| local.split_once(':')), parts.next(), parts.next())
        else {
            continue;
        };
        if let Ok(port) = u16::from_str_radix(port, 16)
            && port < CHANCE
        {
            *ports.entry(port).or_default() |= address.bytes().all(|digit| digit == b'0');
        }
    }
    ports
}

/// A line as it reads without the colours a terminal would have shown it in.
fn uncoloured(line: &str) -> String {
    let mut words = String::with_capacity(line.len());
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match letter {
            // An escape goes on to the first letter after its numbers.
            '\x1b' => _ = letters.find(char::is_ascii_alphabetic),
            '\t' => words.push(' '),
            letter if letter.is_control() => {}
            letter => words.push(letter),
        }
    }
    words
}

/// Of the last lines a program wrote, the one that says why it ended: the last
/// that begins with the name of an error, as `TypeError: no such price` does,
/// the first that sounds like an end, or else the last there is.
fn telling(said: &[String]) -> Option<String> {
    let names = |line: &&String| {
        line.split_once(": ").is_some_and(|(name, _)| {
            let name = name.to_ascii_lowercase();
            ["error", "exception", "panic"].iter().any(|end| name.ends_with(end)) && !name.contains(['"', '(', '='])
        })
    };
    const ENDS: [&str; 9] =
        ["fatal", "panic", "out of memory", "segmentation fault", "uncaught", "exception", "error", "cannot", "failed"];
    let sounds = |end: &str| said.iter().find(|line| line.to_ascii_lowercase().contains(end));
    let named = || said.iter().rev().find(names);
    let line = named()
        .or_else(|| ENDS.into_iter().find_map(sounds))
        .or_else(|| said.iter().rev().find(|line| !line.is_empty()))?;
    Some(line.chars().take(300).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_listens_is_who_can_be_visited() {
        let said = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid
   0: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4242 1
   1: 0100007F:0CEA 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4243 1
   2: 0500400A:1F90 0100400A:D431 01 00000000:00000000 00:00000000 00000000     0        0 4244 1
   3: 00000000:9C41 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4245 1
  sl  local_address                         remote_address                        st
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000";
        assert_eq!(listening(said), BTreeMap::from([(8080, true), (3306, false), (80, true)]));
        assert!(listening("").is_empty());
    }

    #[test]
    fn a_program_says_why_it_ends_among_much_else() {
        let said = [
            "<--- Last few GCs --->",
            "",
            "[1:0x7f] 40 ms: Mark-Compact (reduce) 255.1 -> 254.9 MB",
            "FATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory",
            "----- Native stack trace -----",
            " 1: 0xe16044 node::OOMErrorHandler",
            "",
        ]
        .map(str::to_owned);
        assert!(telling(&said).is_some_and(|line| line.starts_with("FATAL ERROR")));
        assert_eq!(telling(&["the shop is open".to_owned(), String::new()]).as_deref(), Some("the shop is open"));
        // Not the line of its source that it shows first.
        let said = [
            r#"setTimeout(() => { throw new Error("cannot find: the price list") })"#,
            "                   ^",
            "Error: cannot find: the price list",
            "    at Timeout._onTimeout (/app/shop.js:4:26)",
            "Node.js v24.24.0",
        ]
        .map(str::to_owned);
        assert_eq!(telling(&said).as_deref(), Some("Error: cannot find: the price list"));
        assert_eq!(telling(&[]), None);
        assert_eq!(uncoloured("\x1b[31mERROR\x1b[0m\tthe bank\x1b[2K is shut"), "ERROR the bank is shut");
    }
}
