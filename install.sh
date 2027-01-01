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

# The virtax that Nightcast was made and tried with: v0.1.29 and v0.1.30.
readonly TRIED="9b72aa87b587c453deee2bed14985a1e7dbb6124 ffa62d95155b3dc170f036f0379750c07e4de904"
readonly WORKER=/usr/local/bin/virtax-worker
readonly MONITOR=/usr/local/bin/virtax-vmm
readonly SOCKETS=/run/virtax/vmm
readonly WORK=${NIGHTCAST_BUILD:-$HOME/.cache/nightcast}
readonly SOURCE=$WORK/virtax

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }
fail() { printf '\n%s\n' "$*" >&2; exit 1; }
root() { if [ "$(id -u)" -eq 0 ]; then "$@"; else sudo "$@"; fi; }

# Has the worker's spare monitors, which hold no machine, start anew: from then
# on it hands out the installed one. Machines that run keep the one they have.
renew() {
    local pid held
    for pid in $(pgrep -f "^$MONITOR " || true); do
        # Read as a whole, and left alone when it cannot be read: this must never end one that holds a machine.
        held=$(root ls -l "/proc/$pid/fd" 2>/dev/null) || continue
        [[ $held == *kvm-vm* ]] || root kill -TERM "$pid" || true
    done
}

# How many monitors that run can lapse time: one that was ended leaves its socket behind.
knowing() { root sh -c 'for one in "$0"/*.lapse; do if [ -S "${one%.lapse}.sock" ]; then echo one; fi; done | wc -l' "$SOCKETS"; }

# Whether this monitor can lapse time: its threads for that have a name.
ours() { root grep -aq virtax-lapse "$1"; }

# Has what follows be built with this Rust, which is fetched if need be.
rust() {
    command -v rustup >/dev/null || return 0
    export RUSTUP_TOOLCHAIN=$1
    rustup toolchain list | grep -q "^$1-" || rustup toolchain install --profile minimal "$1"
}

[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || fail "Nightcast runs on the servers that virtax runs machines on, and only knows the clocks of x86-64."
root test -d "$SOCKETS" -a -x "$MONITOR" -a -x "$WORKER" || fail "This is no virtax worker. How to make one: https://docs.virtax.dev/setup/install/one-server"

# Every worker carries the commit of virtax it was built from. Its monitor has to be of the same one.
commit=$(root grep -aoE 'vcs\.revision=[0-9a-f]{40}' "$WORKER" | cut -d= -f2 | sort -u || true)
[ "$(wc -w <<<"$commit")" -eq 1 ] || fail "This worker does not say which commit of virtax it was built from, and its monitor has to be built from the same one."

if [ "${1:-}" = --undo ]; then
    ours "$MONITOR" || fail "The monitor in place is virtax's own."
    root grep -aqs "${commit:0:12}" "$MONITOR.stock" || fail "There is no $MONITOR.stock of the virtax that runs here. Its installer brings its monitor back."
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
mkdir -p "$WORK"

if [ "${1:-}" != --nightcast ]; then
    if [ ! -d "$SOURCE/.git" ]; then
        git init --quiet "$SOURCE"
        git -C "$SOURCE" remote add origin https://github.com/boxd-sh/virtax
    fi
    if ! git -C "$SOURCE" cat-file -e "$commit" 2>/dev/null; then
        say "Fetching virtax, as it was when this worker was built"
        git -C "$SOURCE" fetch --quiet --depth 1 origin "$commit"
    fi
    # Whatever an earlier run made of it, it is virtax's own again before it is changed.
    git -C "$SOURCE" checkout --quiet --force --detach "$commit"
    git -C "$SOURCE" clean --quiet -fd -- worker/vmm
    fits=
    for patch in "$PWD"/patch/*.patch; do
        if git -C "$SOURCE" apply --check "$patch" 2>/dev/null; then fits=$patch; break; fi
    done
    [ -n "$fits" ] || fail "The time lapse does not fit the virtax that runs here, ${commit:0:12}: the monitor has changed too much since v0.1.30.
A new cluster gets that release with  version = \"0.1.30\"  under [release] in its cluster.toml."
    git -C "$SOURCE" apply "$fits"

    # virtax says itself which Zig and which Rust it is built with.
    zig_version=$(sed -n 's/^zig_version=//p' "$SOURCE/setup")
    zig_sum=$(sed -n '/^x86_64)/,/;;/s/^ *zig_sha256=//p' "$SOURCE/setup")
    zig=zig-x86_64-linux-$zig_version
    if [ ! -x "$WORK/$zig/zig" ]; then
        say "Fetching Zig $zig_version, which virtax is built with"
        curl -fsSL --retry 3 -o "$WORK/zig.tar.xz" "https://ziglang.org/download/$zig_version/$zig.tar.xz"
        echo "$zig_sum  $WORK/zig.tar.xz" | sha256sum --check --quiet
        tar -xJf "$WORK/zig.tar.xz" -C "$WORK"
        rm "$WORK/zig.tar.xz"
    fi
    rust "$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$SOURCE/rust-toolchain.toml")"
    monitor() { (cd "$SOURCE" && PATH="$WORK/$zig:$PATH" VIRTAX_KERNEL_HEADERS="/lib/modules/$(uname -r)/build" cargo "$1" --package virtax-vmm "${@:2}"); }

    if [[ " $TRIED " != *" $commit "* ]]; then
        say "This is another virtax than v0.1.29 and v0.1.30, which Nightcast was tried with. The time lapse fits it, and now its tests are run"
        monitor test --lib -- lapse
    fi
    say "Building the monitor that can lapse time: about two minutes on 8 processors"
    monitor build --release

    say "Putting it in place, virtax's own beside it as $MONITOR.stock"
    # After an upgrade virtax's own is there again, and the one that was kept is of the release before.
    ours "$MONITOR" || root cp -p "$MONITOR" "$MONITOR.stock"
    root install -m 755 "$SOURCE/target/release/virtax-vmm" "$MONITOR.new"
    root mv "$MONITOR.new" "$MONITOR"
    renew
    for _ in $(seq 60); do
        [ "$(knowing)" -eq 0 ] || break
        sleep 0.5
    done
    [ "$(knowing)" -gt 0 ] || fail "The worker has not started the new monitor. Its log says why; ./install.sh --undo puts the old one back."
fi

say "Building nightcast"
rust 1.100
(cd engine && CARGO_TARGET_DIR="$WORK/engine" cargo build --release --locked)
root install -m 755 "$WORK/engine/release/nightcast" /usr/local/bin/nightcast

say "Done. With VIRTAX_API and VIRTAX_API_KEY set, as for vx:"
cat <<'WORDS'
  sudo -E nightcast doctor           whether all is there
  sudo -E nightcast demo             opens a small shop that has a problem tonight
  sudo -E nightcast forecast shop    how its night will go
  sudo -E nightcast serve            the same, in a browser
WORDS
