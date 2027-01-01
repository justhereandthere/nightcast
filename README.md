# Nightcast

**A weather forecast for your server.** In the evening it tells you whether the server will
go down before morning: how likely that is, when, why, and what prevents it.

![Twenty-four copies of one running server live tonight. At three in the morning twelve of them go down, twelve see the sun rise, and the forecast says 50%.](docs/tonight.webp)

## What it is

Nightcast is a command line tool for servers that run on [virtax](https://virtax.dev), boxd's
platform for virtual machines. You type

```sh
nightcast forecast my-server
```

and it makes 24 copies of that server while it runs, with everything it has in memory. Every
copy lives through the coming night in fast-forward, which takes a small shop little more than
a minute, with visitors like those of your real nights. Then Nightcast counts. If 12 of the 24
copies went down at 03:00, the chance that yours does is 50%. You read what brought them down,
and which fix kept fresh copies up.

The real server goes on meanwhile. Nothing is installed in it and nothing in it is changed.

## What makes it different

| | What it can tell you |
| --- | --- |
| An alert | That it is happening, or that a number you once chose is too high |
| A trend line | When the disk is full, if all goes on as it did |
| A load test | How a test server takes visitors that you made up |
| **Nightcast** | What this very server does tonight, with what is in its memory right now. Its copies have already been there |

An example: one of our two demos is a cash register, called `till`. All night it has 388 MB of
memory free, an empty disk and happy visitors. No graph shows that anything is wrong. In all 24
copies it goes down at 02:14, because the certificate that it asks the bank with runs out then.
Nobody told Nightcast to look for certificates. [That forecast, and two more](docs/examples.md)

## See for yourself

| You have | |
| --- | --- |
| A minute and a half | Watch **[the film](https://x.com/mcgrodeth/status/2138929257157972240)** |
| Three minutes | Open **[nightcast.boxd.sh](https://nightcast.boxd.sh)** and press "Watch it live". Six copies of a small shop start on our server and live its night while you look. No account. If our server sleeps, boxd first asks whether you are human |
| Half an hour | [Run it](#run-it) on a server of your own. On a new one, by these steps, it took 3 min 20 s to install, 3 min to open the demo's shop, 7 min 30 s to the odds and 8 min more for the fixes |
| An evening | Read [how it works inside](docs/inside.md), [the change to virtax](patch/README.md) and [how well it forecasts](docs/how-well-it-forecasts.md) |

## What it says

This is the forecast from the picture above, word for word. It is about the other demo, a small
web shop that backs up all its orders at three every night:

```text
$ sudo -E nightcast forecast shop

  50%        It may well go down, at 03:00.
             24 copies lived tonight. 12 went down. The true chance is between 34% and 66%,
             nine times in ten. 6 more fell over and got up again by themselves.

  Why        At 03:00 node grows from 254 MB to 412 MB in 53 seconds. The server does not have
             that much.
             Nothing is killed at first: the whole server stands still.
             With at least 217 MB of memory left at 02:59 it goes down in none of 9 nights.
             With less, in 12 of 15 nights.

  See it     walk into night 2, a minute before it goes down
             nightcast visit shop-1231-221530 2

  With       768 MB of memory, given while it runs            0%
             nightcast apply shop-1231-221530 1
             A restart before the night                       0%
             nightcast apply shop-1231-221530 2

  And then   4 of these nights were lived on. In 3 it is back by itself after 1 to 3 minutes.
             In 1 it is still down 6 minutes later.

  Check      A copy lived the same 5 min 27 s as the real server: 70 of 70 visitors got the
             answer they really got, and its memory came within 1 MB.

  Took       13 min 15 s, for 262 hours of nights with 132,266 visitors. The server itself was
             only captured, in 111 ms.
```

"Down" means that for a minute it answers nobody, or everybody with an error. What gets up
again sooner is counted apart. The same forecast in a browser, with `nightcast serve`:

![The same forecast as a page: every line is a copy of the server living tonight](docs/page.jpg)

## How it works

1. **Capture.** virtax saves the running server at one moment: memory, processors, disks.
   Everything from here on happens to copies.
2. **Copy.** 24 virtual machines start from that moment, in two seconds. Their network leads
   nowhere, so they can do no harm.
3. **Live tonight.** The server's own access log says who came on each of the last 14 nights.
   Every copy gets visitors like those of one of these nights, and lives until morning or
   until it is down.
4. **Count.** How many went down, when, and of what. And how much memory would have been
   enough.
5. **Try the fixes** on fresh copies, in the nights that went wrong: more memory, a restart,
   or a command of yours. `nightcast apply` then does to the real server what helped.
6. **Check.** One more copy lives what the real server has lived meanwhile. If the two differ,
   the forecast says first of all that it is not to be relied on.

## What was hard

**A copy has to be faster than the night.** virtax copies a running machine in a moment, but
then the copy lives no faster than anybody else. So we changed virtax's machine monitor:
[**time lapse**](patch/README.md), 2,720 lines of Rust, tests among them. While something in
the copy runs, it runs at full speed on the real processor. As soon as everything in it waits,
all its clocks leap to what comes next, a timer or a visitor.

| 12 hours in a machine with one processor | |
| --- | ---: |
| Took | 64.5 s, 670 times as fast |
| One-second timers that fired | 43,200 of 43,200 |
| Too early | 0 |
| Late | 0.06 ms on average, 0.18 ms at worst |

**The visitors have to live in the copy's time.** A normal connection would time out at the
first leap. So the visitors are [a small TCP and HTTP stack of our own](engine/src/crowd.rs).
It writes packets straight onto the copy's network card, goes by the copy's clock, and tells
the monitor when the next visitor is due, so that no leap passes one by.

**The odds have to be right.** The rule that makes tonight out of past nights was chosen on
one server's log, then fixed, and tried once on seven months of another's. The visitors in
this exam are real, the servers are models. Of 6,320 forecasts:

| It said, on average | 3% | 20% | 39% | 58% | 79% | 97% |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| It went down in | 4% | 19% | 37% | 56% | 79% | 95% |

And against a real server, the longest check was a whole night. The shop lived 8 hours and
26 minutes, and a copy lived them again: 4,192 of 4,192 visitors got the answer they really
got, and its memory came within 1 MB. [All the numbers](docs/how-well-it-forecasts.md)

## What it does with virtax

- **Captures** of a running machine with its memory: one to copy, one to check against.
- **24 machines out of one capture**, and more for every fix that is tried.
- **Networks that lead nowhere**, so that copies reach nobody, and not each other.
- **Commands and files** in running machines: for the access log, for the fixes, and for the
  tiny program that says how much memory, disk and files a copy has left.
- **More memory for a running machine**, tried on copies first and then given to the real one.
- **A changed machine monitor** for the time lapse. virtax itself notices nothing of it: to
  the cluster such a copy is paused.

## What is new

Everything in this repository. All of it was written during the virtax Holiday Hackathon, and
no code of ours from before went into it:

- **The time lapse**: our change to virtax's machine monitor, 2,720 lines of Rust with its tests.
- **The command line tool**: the copies, the visitors with their own TCP and HTTP, the verdicts,
  the fixes, and the check of every forecast against the real server. Rust.
- **The page, the two demo servers, and the exam** that measures how well it forecasts.

Not ours are virtax itself, the Rust libraries named in [`engine/Cargo.toml`](engine/Cargo.toml),
the Node image that the demos run on, two fonts, and the public access log that the visitors
come from ([licences](#licence)).

## Questions

**Is this a simulation?** No. The copies are real virtual machines under KVM, with the
server's own kernel, its own programs and the memory they had at that moment. Only who comes
to visit is drawn, and that from the log of its real nights.

**Is it a website?** No, a command line tool. [nightcast.boxd.sh](https://nightcast.boxd.sh)
is one installation of it, on a server of ours, with its page open to everybody.

**Is "Watch it live" live?** Yes. Every press starts six new virtual machines behind that
page, out of the saved capture of the demo's shop. They live the night in about two minutes
and are removed. What you see before you press is a recording of the forecast above.

**Does an AI make the forecast?** No. The copies live the night, and what happens to them is
counted.

**What happens to my server?** It is captured twice, at the beginning and for the check at the
end, which took 0.1 to 1.5 seconds each time. All else happens to copies, on your own virtax.
Nothing is sent anywhere, unless you ask for a message with `--tell`.

**Can it be wrong?** Yes, and it says how sure it is: 12 of 24 means between 34% and 66%, nine
times in ten. With `--nights 48` it gets narrower. It knows ordinary nights only, see below.

**Does it work with other programs than your demos?** With whatever answers over HTTP and
writes an access log. It looks at the machine from outside and need not know the program. We
tried [Gitea](docs/examples.md#gitea-a-program-we-did-not-write), and it found that on a small
server Gitea can answer nobody for up to 34 seconds at midnight.

## Run it

You need a server with virtax on it, x86-64: [one
server](https://docs.virtax.dev/setup/install/one-server) is enough. It works with v0.1.30, the
newest as of 1 January 2027, and with v0.1.29, with which the numbers here were measured.

```sh
git clone https://github.com/justhereandthere/nightcast
cd nightcast
./install.sh
```

This builds virtax's machine monitor with the time lapse, puts it in place of the installed
one, and builds `nightcast`. If your release of virtax is one that we have not tried, it runs
the monitor's tests first.
`./install.sh --undo` puts the one that was there before back. Then, with `VIRTAX_API` and
`VIRTAX_API_KEY` set as for virtax's own `vx`:

```sh
sudo -E nightcast doctor             # is all there?
sudo -E nightcast demo               # opens a small shop that has a problem tonight
sudo -E nightcast town &             # its visitors
sudo -E nightcast forecast shop      # how will its night go?
sudo -E nightcast serve              # the same in a browser
```

The shop is a real program with a real past. It lives its last day and a half in time lapse,
visited by people who came to NASA's web server in July 1995. Every night at three it backs up
all its orders, and for that it reads them all into memory. Whenever you open it, its next
backup is a close call. `nightcast demo till --fault certificate` opens the cash register.

For a server of your own it is one line. Nightcast finds the port and the access log by itself:

```sh
sudo -E nightcast forecast my-server
```

[All commands](docs/commands.md): other logs and ports, fixes of your own, a message every
evening when there is something to worry about, and a shell inside a copy one minute before it
goes down.

## What it cannot do

- **Copies reach nobody.** They have no way out and no other machines beside them. A
  server that needs a database elsewhere is forecast as if that were away.
- **Only what a log tells comes again.** Visitors ask for the same pages. What they
  sent in a form is not in a log, so nothing is posted.
- **Visitors speak plain HTTP.** Where something in front of the server does the encryption,
  that is what arrives at it anyway. A port that takes HTTPS only cannot be forecast.
- **An ordinary night is what it knows.** Not the deployment at midnight, nor the
  attack.
- **It works on one server.** The copies live on the virtax worker that Nightcast runs
  on, and take what its other machines leave.
- **x86-64 only.** The time lapse moves the clocks of that processor.
- **A server that is never idle is not much faster in a copy.** Work takes as long as
  it takes.

## In here

| | |
| --- | --- |
| [`engine/`](engine/src) | The program: forecasts, visitors, verdicts, the page's server. Rust. Its 62 tests need no virtax: `cargo test` |
| [`engine/probe/`](engine/probe/probe.c) | What runs in a copy and says how it is. C, without a library |
| [`patch/`](patch) | Time lapse for virtax's machine monitor. Rust |
| [`web/`](web) | The page. No framework and nothing loaded from elsewhere |
| [`demo/`](demo) | The shop, the cash register, and their visitors |
| [`docs/`](docs) | [Examples](docs/examples.md), [all commands](docs/commands.md), [how it works inside](docs/inside.md), and [how well it forecasts](docs/how-well-it-forecasts.md) with the exam to run again |

## Licence

Apache-2.0, except for the patch: it changes virtax's core and stays under virtax's
own licence for it, see [`patch/`](patch/README.md#its-licence). The fonts are B612
and Ysabeau, under the [Open Font License](web/fonts). The visitors come from the
[Internet Traffic Archive](https://ita.ee.lbl.gov/html/contrib/NASA-HTTP.html), a log
collected by Jim Dumoulin of the Kennedy Space Center.
