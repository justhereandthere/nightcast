# The time lapse in virtax's machine monitor

The patch changes one part of virtax: the program that runs a single machine,
`worker/vmm`. With it, a machine that is held paused can live on for whoever asks,
and the time in which nothing of it runs is leapt over. Twelve quiet hours pass in
about a minute.

`virtax-v0.1.29-time-lapse.patch` is for that release, and fits the two before it.
`virtax-v0.1.30-time-lapse.patch` is the same change for the release of 1 January
2027, where all of these tests pass too.

Nothing else in virtax changes. The worker, the API and `vx` are the stock
ones, and to them the machine is paused from beginning to end.

## How it works

1. **Seeing a halt.** KVM keeps a halted processor asleep inside the kernel and
   tells the monitor nothing. So each processor's thread asks the kernel, through
   a `perf` event on its own context switches, to signal it the moment it gives
   up its host processor. The halt then comes back to the monitor as it begins.
2. **Knowing that nothing is left to do.** Halted is not idle: a disk request may
   be under way, or a packet. The monitor reads both sides' counts of every
   virtio queue in the machine's memory. As long as a request waits for its
   answer, an answer for its driver, or a packet for either end, the clocks run
   at the host's pace.
3. **Leaping.** Then the first thing due is found: the earliest timer a processor
   set itself, or the next thing whoever asks has for the machine from outside.
   Every processor's TSC offset is moved on to it, and KVM's own clock with
   them. The timer fires at the hour it was set for.
4. **Not leaping too far.** Whoever asks says beforehand when the next packet
   comes, on a page of memory both share, and counts what it sends and has seen.
   A leap never passes a packet.

The processors run at their own speed throughout. Work takes as long as it
takes; only waiting is gone.

Inside, the TSC, KVM's clock and every timer agree on the hour. Two clocks of a
PC do not follow: the battery-backed one (CMOS) and the ACPI timer still go with
the host. Linux reads the first when it starts and the second only when it has
nothing better, so a guest that runs does not come across them.

## Where it is

| File | What |
| --- | --- |
| `src/vm/lapse.rs` | The lapse: halts, queues, the shared page, the leaps |
| `src/vm/arch/x86_64/pace.rs` | Moving all of a machine's clocks at once |
| `src/orders/lapses.rs` | The socket it is asked for on, `vmm.<id>.lapse` beside the monitor's own |
| `src/vm/lapse_tests.rs` | Tests of its parts |
| `tests/lapse.rs` | Tests of whole machines: a Linux that ticks once a second lives an hour and misses no tick |
| `src/vm/vcpu.rs`, `mod.rs`, `virtio/mod.rs`, `pci.rs`, `refill.rs`, `orders.rs`, `main.rs` | Where it is let in: about 270 lines |

It is for x86-64 hosts. A host whose kernel does not let the monitor see its
own context switches is told so when a lapse is asked for, and everything else
works as before.

## Building it

```sh
git clone --depth 1 --branch v0.1.29 https://github.com/boxd-sh/virtax
cd virtax
git apply path/to/virtax-v0.1.29-time-lapse.patch
cargo build --release -p virtax-vmm
```

It needs Zig 0.17.1 on the path and the kernel's headers.

[`install.sh`](../install.sh) does all of this and what follows. It reads in the
worker which commit of virtax it was built from, takes the patch that fits that
one, and runs the tests of the time lapse if it is a virtax it was not tried with.

Then put `target/release/virtax-vmm` where the worker finds its monitor
(`/usr/local/bin/virtax-vmm` in a standard installation) and keep the old one
beside it. The worker holds a few spare monitors ready that it started earlier:
end those, and it starts new ones. Machines that run keep the monitor they have.
That is fine for the ones you want to forecast: they are only captured, and their
copies get the new one.

## Trying it

All of the monitor's own tests pass with the change: 300 that run anywhere and 102
that need KVM and root. Three new ones boot a whole Linux, the one virtax's own
tests boot, in which a program writes down the time once a second:

| | Took | Ticks | Between two ticks |
| --- | --- | --- | --- |
| An hour, 1 processor | 8.1 s | 3,599 | 1.00 to 1.01 s |
| An hour, 2 processors | 21.9 s | 3,597 | 1.00 to 1.01 s |
| Saved in the middle of a lapse, and carried on from there | | none lost | 1.00 to 1.01 s |

```sh
guest=$(worker/vmm/try/guest target/virtax-try/guest | tail -n 1)
cargo test -p virtax-vmm --test lapse --no-run   # names the program it builds
sudo env VIRTAX_TRY_KERNEL="${guest% *}" VIRTAX_TRY_ROOT="${guest#* }" THE_PROGRAM --ignored --test-threads=1
```

## Its licence

The patch is a change to virtax's core and stays under virtax's own licence for
it: the PolyForm Noncommercial License 1.0.0 with virtax's Small Company
Exception, both in [LICENSES](LICENSES).

> Required Notice: Copyright (c) 2026 Azin Tech Operating Company B.V.

The rest of this repository is new work, under Apache-2.0.
