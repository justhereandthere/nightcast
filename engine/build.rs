//! Builds the probe: a freestanding program of one C file, made with whatever C compiler the system has.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=probe/probe.c");
    println!("cargo::rerun-if-env-changed=CC");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("probe");
    let compiler = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(&compiler)
        .args(["-Os", "-Wall", "-Wextra", "-Werror", "-static", "-nostdlib", "-ffreestanding", "-fno-builtin"])
        .args(["-fno-stack-protector", "-fno-asynchronous-unwind-tables"])
        .args(["-Wl,--build-id=none", "-Wl,-z,noseparate-code", "-s", "-o"])
        .arg(&out)
        .arg("probe/probe.c")
        .status()
        .unwrap_or_else(|error| panic!("{compiler} could not be started to build the probe: {error}"));
    assert!(status.success(), "{compiler} could not build the probe");
}
