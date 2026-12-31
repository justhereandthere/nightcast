#!/bin/bash
# Installs Nightcast on a virtax worker: builds the machine monitor that can
# lapse time and puts it in place of the installed one, which is kept beside
# it, then builds and installs nightcast itself. Running it again is fine.
#
#   ./install.sh              everything
#   ./install.sh --undo       puts the monitor that was there before back
#   ./install.sh --nightcast  only nightcast, once the monitor is there
set -euo pipefail
cd "$(dirname "$0")"

readonly VIRTAX=v0.1.29
# Every program of virtax carries the commit it was built from: this is that release's.
readonly COMMIT=9b72aa87b587
readonly MONITOR=/usr/local/bin/virtax-vmm
readonly SOCKETS=/run/virtax/vmm
readonly PATCH=$PWD/patch/virtax-$VIRTAX-time-lapse.patch
readonly WORK=${NIGHTCAST_BUILD:-$HOME/.cache/nightcast}
# The Zig that virtax's own setup takes for this release, and its checksum there.
readonly ZIG=zig-x86_64-linux-0.17.1
readonly ZIG_SUM=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
fail() { printf '\n%s\n' "$*" >&2; exit 1; }
root() { if [ "$(id -u)" -eq 0 ]; then "$@"; else sudo "$@"; fi; }

# Has the worker's spare monitors, which hold no machine, start anew: from then
# on it hands out the installed one. Machines that run keep the one they have.
renew() {
    local pid
    for pid in $(pgrep -f "^$MONITOR " || true); do
        root ls -l "/proc/$pid/fd" 2>/dev/null | grep -q kvm-vm || root kill -TERM "$pid" || true
    done
}

# How many monitors that run can lapse time: one that was ended leaves its socket behind.
knowing() { root sh -c 'for one in "$0"/*.lapse; do if [ -S "${one%.lapse}.sock" ]; then echo one; fi; done | wc -l' "$SOCKETS"; }

[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || fail "Nightcast runs on the servers that virtax runs machines on, and only knows the clocks of x86-64."
root test -d "$SOCKETS" -a -x "$MONITOR" || fail "This is no virtax worker. How to make one: https://docs.virtax.dev/setup/install/one-server"
root grep -aq "$COMMIT" /usr/local/bin/virtax-worker || fail "This worker runs another release of virtax than $VIRTAX, which the time lapse is made for.
A new cluster gets that one with  version = \"${VIRTAX#v}\"  under [release] in its cluster.toml."

if [ "${1:-}" = --undo ]; then
    root test -e "$MONITOR.stock" || fail "There is no $MONITOR.stock to put back."
    root cp -p "$MONITOR.stock" "$MONITOR.new"
    root mv "$MONITOR.new" "$MONITOR"
    renew
    say "The monitor that virtax came with is back."
    exit
fi

need=()
for tool in cc:build-essential git:git curl:curl xz:xz-utils; do
    command -v "${tool%%:*}" >/dev/null || need+=("${tool##*:}")
done
[ -e "/lib/modules/$(uname -r)/build" ] || need+=("linux-headers-$(uname -r)")
if [ ${#need[@]} -gt 0 ]; then
    say "Installing ${need[*]}"
    root apt-get update -qq
    root apt-get install -y -qq "${need[@]}"
fi
if ! command -v cargo >/dev/null && [ ! -e "$HOME/.cargo/env" ]; then
    say "Installing Rust, with rustup"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.100
fi
# shellcheck disable=SC1091
[ ! -e "$HOME/.cargo/env" ] || . "$HOME/.cargo/env"
# virtax names the Rust it is built with; nightcast takes the same one.
if command -v rustup >/dev/null; then
    export RUSTUP_TOOLCHAIN=1.100
    rustup toolchain list | grep -q "^$RUSTUP_TOOLCHAIN" || rustup toolchain install --profile minimal "$RUSTUP_TOOLCHAIN"
fi
mkdir -p "$WORK"

if [ "${1:-}" != --nightcast ]; then
    if [ ! -x "$WORK/$ZIG/zig" ]; then
        say "Fetching Zig, which virtax is built with"
        curl -fsSL --retry 3 -o "$WORK/zig.tar.xz" "https://ziglang.org/download/0.17.1/$ZIG.tar.xz"
        echo "$ZIG_SUM  $WORK/zig.tar.xz" | sha256sum --check --quiet
        tar -xJf "$WORK/zig.tar.xz" -C "$WORK"
        rm "$WORK/zig.tar.xz"
    fi
    if [ ! -d "$WORK/virtax/.git" ]; then
        say "Fetching virtax $VIRTAX"
        git clone --quiet --depth 1 --branch "$VIRTAX" https://github.com/boxd-sh/virtax "$WORK/virtax"
    fi
    # Whatever an earlier run made of it, it is virtax's own again before it is changed.
    git -C "$WORK/virtax" reset --quiet --hard
    git -C "$WORK/virtax" clean --quiet -fd -- worker/vmm
    git -C "$WORK/virtax" apply "$PATCH"
    say "Building the monitor that can lapse time: about two minutes on 8 processors"
    (cd "$WORK/virtax" && PATH="$WORK/$ZIG:$PATH" VIRTAX_KERNEL_HEADERS="/lib/modules/$(uname -r)/build" cargo build --release --package virtax-vmm)

    say "Putting it in place, the one that was there beside it as $MONITOR.stock"
    root test -e "$MONITOR.stock" || root cp -p "$MONITOR" "$MONITOR.stock"
    root install -m 755 "$WORK/virtax/target/release/virtax-vmm" "$MONITOR.new"
    root mv "$MONITOR.new" "$MONITOR"
    renew
    for _ in $(seq 60); do
        [ "$(knowing)" -eq 0 ] || break
        sleep 0.5
    done
    [ "$(knowing)" -gt 0 ] || fail "The worker has not started the new monitor. Its log says why; ./install.sh --undo puts the old one back."
fi

say "Building nightcast"
(cd engine && CARGO_TARGET_DIR="$WORK/engine" cargo build --release --locked)
root install -m 755 "$WORK/engine/release/nightcast" /usr/local/bin/nightcast

say "Done. With VIRTAX_API and VIRTAX_API_KEY set, as for vx:"
cat <<'WORDS'
  sudo -E nightcast doctor           whether all is there
  sudo -E nightcast demo             opens a small shop that has a problem tonight
  sudo -E nightcast forecast shop    how its night will go
  sudo -E nightcast serve            the same, in a browser
WORDS
