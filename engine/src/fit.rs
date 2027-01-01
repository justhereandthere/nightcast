//! Whether everything is in place for a forecast here, said before anything
//! is begun and in words that say what to do about it.

use anyhow::{Context, ensure};

use crate::cluster::Cluster;
use crate::lapse;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("Nightcast runs on the servers virtax runs on, and only knows the clocks of x86-64");

/// What of it can be known without asking the cluster.
pub fn here() -> anyhow::Result<String> {
    // SAFETY: takes nothing and cannot fail.
    let root = unsafe { libc::geteuid() } == 0;
    ensure!(
        root,
        "Nightcast has to run as root: it holds the clocks and the network cards of the copies. \
         Try sudo --preserve-env=VIRTAX_API,VIRTAX_API_KEY"
    );
    let (all, knowing) =
        lapse::known().context("this is no virtax worker: Nightcast runs on the server that the machines run on")?;
    ensure!(
        knowing > 0 && lapse::installed() != Some(false),
        "the machine monitor that is installed here cannot lapse time: \
         install.sh builds the one that can, see patch/README.md"
    );
    Ok(format!("{knowing} of {all} machine monitors can lapse time"))
}

/// Says one thing after another that a forecast needs, until one is missing.
/// If none is, this gives what to do next.
pub async fn look(say: impl Fn(&str, &str)) -> anyhow::Result<&'static str> {
    say("Time lapse", &here()?);
    let cluster = Cluster::connect().await?;
    let machines = cluster.machines().await?;
    let run = machines.iter().filter(|machine| machine.phase == virtax::Phase::Running);
    let names: Vec<&str> =
        run.map(|machine| if machine.name.is_empty() { "one without a name" } else { &machine.name }).collect();
    say(
        "virtax",
        &match names.len() {
            0 => "it answers, and no machine runs in it yet".to_owned(),
            1 => format!("one machine runs in it: {}", names[0]),
            many => format!("{many} machines run in it: {}", names.join(", ")),
        },
    );
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    let room = free() / 1024;
    say(
        "Room",
        &format!(
            "{processors} processors and {room} GB of memory free: {} nights of a small server at once",
            processors.saturating_sub(2).max(1)
        ),
    );
    Ok(if names.is_empty() {
        "`nightcast demo` opens a small shop that has a problem tonight."
    } else {
        "`nightcast forecast MACHINE` makes a forecast."
    })
}

/// MiB of this host's memory that are free.
pub fn free() -> u64 {
    memory("MemAvailable:")
}

pub fn memory(name: &str) -> u64 {
    told(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default(), name).unwrap_or_default()
}

/// The same, out of that file of whatever system.
pub fn told(meminfo: &str, name: &str) -> Option<u64> {
    let kib = |line: &str| line.strip_prefix(name)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok();
    meminfo.lines().find_map(kib).map(|kib| kib / 1024)
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_a_system_says_of_its_memory_is_read() {
        let said = "MemTotal:         494420 kB\nMemFree:           12 kB\nHugePages_Total:       0\n";
        assert_eq!(super::told(said, "MemTotal:"), Some(482));
        assert_eq!([super::told(said, "MemFree:"), super::told(said, "SwapTotal:")], [Some(0), None]);
    }
}
