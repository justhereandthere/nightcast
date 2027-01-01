# How it works inside

## What it asks of virtax

One worker, its stock API and the Rust SDK. The only change is in the machine
monitor, and the cluster never sees it.

| virtax | What it is for here |
| --- | --- |
| `capture` | A point of the running server: memory, processors, disks. One to forecast from, and one later to check the forecast against. Nothing else touches the server |
| `disk copy`, `create_from_point` | Every copy, eight at a time: 24 running machines in two seconds |
| A network, and `Egress::Nothing` | Where copies live: they reach nobody, and not each other |
| `fs`, `exec` | Puts the [probe](../engine/probe/probe.c) in a copy, reads the access log, runs a remedy |
| `resize` of a running machine | The remedy "more memory", on the copy and later on the real server |
| `stop`, `start` | The remedy "a restart", with the machine's own disk |
| `pause` | Where a copy waits, and where the time lapse takes over |
| Labels | Everything of a forecast is found again and removed. If it was killed in the middle, the next one does that |

A paused copy is then asked for a time lapse on a socket of its own monitor. To
the cluster it stays paused until its night is over.

## One night

Each night is one thread. It holds the copy's network card by hand (a packet
socket on its tap) and a page of memory that it shares with the monitor.

```text
  the night's thread                              the copy's monitor
  ------------------                              ------------------
  next = 21:14:07.250   -- shared page -->        runs the copy at full speed
                                                  every processor halts
                                                  nothing under way on a disk or a card
                                                  first due: a timer at 21:14:05.000
                                                  leaps 1.8 s; the timer fires; it runs, halts
                                                  first due: next, at 21:14:07.250
                        <-- bell --               leaps there, and rings
  a visitor knocks      -- frame, sent += 1 -->   waits until the copy has the frame
                                                  runs: accept, read, answer
                        <-- frames --
  handled += n, next = 21:14:07.253  -->          free to leap again
```

- **The visitors are in the same time.** [`crowd.rs`](../engine/src/crowd.rs) is a
  TCP and HTTP/1.1 stack that never reads a clock: it is handed what arrived and
  the copy's own counter, and says when it next has something to do. A visitor who
  gives up after 20 seconds gives up after 20 of the copy's.
- **Nothing is leapt over.** `next` is on the page before a leap can be made. The
  packets on their way are counted by both sides, and the clock runs with ours
  until the counts meet.
- **A watchman asks for one page every 30 seconds.** Two rounds missed are "down",
  since the first visitor who got nothing. Whatever answers again before that has
  stumbled, and is counted apart.
- **The probe says how it is** once a minute, and several times a second while
  something is going on: memory, disks, the process nearest its limit of files, and
  every line of the kernel's log. It needs no library, is locked in memory and
  spared by the kernel, so it still speaks when the copy is choking.

## What a night says

| | How it is found |
| --- | --- |
| Down, stumbled, or up | What visitors and watchman got. Nothing in the server is asked |
| What becomes of it then | Up to four copies that went down but still stand are left as they are. When all else is done they live on, five minutes at most: until somebody gets an answer or the machine ends |
| Of what | The kernel's own words, then what ran out by the last sample, then what visitors heard |
| Its last words | The server's log, asked after the night. A program that ends by itself takes its log with it: so one more copy lives that night up to 12 seconds before, is let go at the pace of the world, and is listened to |
| Since when a process grew | The probe's samples, read back from the fall |
| The tipping point | A minute before the first falls: the amount that best parts the nights it goes down in from the others. Told with how it went on either side of it, and only if it says clearly more than a guess would |
| The range beside the odds | Wilson's interval, 90% |
| A night we lost | Told as such, and counted as neither |

## Remedies

More memory, a restart, or a command. Each is tried in fresh copies on eight
nights: those that went wrong first, and two that did not, since a remedy can do
harm too. A copy with a remedy has to start its night at the same second as the
others did. That took some care:

- **A command** is run after the copy's clock is set back: a program that it starts
  sets its timers by the clock it finds.
- **A restart** happens at the hour it really is, and the copy joins its night there.
  When a server was last started can decide the night: a program that backs up "every 24
  hours" counts from then.
- Nobody is sent to a copy before it takes connections on all the ports it had.

## The rehearsal

A forecast takes some minutes, and the real server has lived them too. One more
copy starts from the same point and lives exactly those minutes, with the visitors
the real access log has for them, each at their second. Then both are held against
each other: every answer, the memory and the disk they have left. If they differ,
the forecast's first sentence is that it is not to be relied on.

## Things that were harder than they look

- **KVM tells nobody that a processor has halted.** It keeps the halt to itself, for
  good reasons. The kernel can signal a thread when it gives up its processor, though,
  and a halt does just that.
- **There are two ways to run out of memory.** In one the kernel kills the program at
  once. In the other the server stands still: with two or three megabytes left it throws
  out the pages of its own programs and reads them back from disk. It answers nobody,
  and no rule that starts a dead program again would notice. In the shop's nights that
  lasts from one minute to more than fourteen. Then it is back by itself, or the kernel
  kills it after all. A forecast lives some of these nights on, and says which.
- **A TCP connection does not survive a leap.** Its other end lives in our time. That is
  true for virtax's own channel into the machine as well: its two ends greet each other
  every ten seconds. So a copy is asked for its log only after its night, when it is
  let go.
- **An idle server is rarely idle.** Between two visitors node.js wakes for its own
  reasons several times a second. One forecast of the shop takes 12 to 18 million leaps.

## Where the time goes

A forecast of the demo's shop at 23:15, until 07:00, on 8 processors:

| | |
| --- | ---: |
| The server is captured | 0.1 s |
| 24 copies run | 1.9 s |
| 24 nights are lived, six at a time: the forecast is out | 5 min 27 s |
| 16 more nights with remedies, and the rehearsal | 3 min |
| Four nights that went down are lived on | 5 min |
| Lived in all | 262 hours |

This server had been captured before. The first time took 1.5 seconds. A night costs
what its visitors and the program do in it: 75 seconds in the shop, on average, and a
few where hardly anything happens.

Copies stand back for everything else on the host, and a night only begins when
there is room for its memory.
