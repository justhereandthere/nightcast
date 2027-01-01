# Nightcast

**A weather forecast for your server.**

![Twenty-four copies of one running server live tonight. At three in the morning twelve of them go down, twelve see the sun rise, and the forecast says 50%.](docs/tonight.webp)

It is a quarter past eleven and your server is fine. At three in the morning it goes down.
All your graphs are green, because nothing has happened yet.

Nightcast goes and looks. It copies your running [virtax](https://virtax.dev) machine 24
times, memory and all, and every copy lives a different tonight: the same programs with
whatever they have been leaking all week, and visitors who come as they came on your real
nights. A copy gets through the whole night in about a minute and a half. Then you know how
many of them went down, when, of what, and what would have saved them.

**[Watch it happen](https://nightcast.boxd.sh)**: press "Watch it live", and six new copies
of a server live their night in front of you. No account, nothing to install. (If its server
sleeps, boxd first asks whether you are human.)

- **12 hours in 65 seconds.** Our change to virtax's machine monitor leaps over the time in
  which nothing happens. Of 43,200 one-second timers in those hours all 43,200 fired, and
  none too early.
- **Where it said 39%, it was 37%.** Where it said 97%, it was 95%. That is from 6,320
  forecasts on a log it had never seen: seven months of real visitors, on model servers.
- **Your server is left alone.** Nothing is installed in it and nothing in it is changed.
  It is captured, which takes about a second, and goes on.

## What it says

```text
$ sudo -E nightcast forecast shop

  50%        It may well go down, at 03:00.
             24 copies lived tonight. 12 went down. The true chance is between 34% and 66%, nine
             times in ten. 6 more fell over and got up again by themselves.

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

So you know

- **how likely** the server is to go down before morning, and how sure that is,
- **when**, and what of, down to the error message its log will have,
- **what then**: whether it gets up again by itself, or stays down until you come,
- **the tipping point**: with so much memory left at 02:59, it stays up,
- **what would help**, tried on fresh copies in the same nights, and one command that does
  it to the real server,
- **whether to believe it**: one more copy lives what the real server has lived meanwhile,
  and the two are compared. For that the server is captured once more; `--no-check` leaves
  it out.

The same in a browser, with `nightcast serve`:

![The same forecast as a page: every line is a copy of the server living tonight](docs/page.jpg)

## Why not an alert?

An alert goes off when something has happened, or when a number that you thought of gets
too high. The second demo is a till. All night it has at least 388 MB of memory left, its
disk is empty, and everybody gets an answer. No graph points anywhere. But the certificate
it asks the bank with runs out tonight:

```text
$ sudo -E nightcast forecast till

  100%       It goes down, at 02:14.
             24 copies lived tonight. All of them went down. The true chance is at least 90%, nine
             times in ten.

  Why        It answers everybody with an error (502).
             the bank cannot be asked: certificate has expired

  With       `node /app/till.js renew`                        0%   nightcast apply till-1231-201645 2
             A restart before the night                     100%   it does not help
```

Nobody told Nightcast to look for certificates. The copies lived until 02:14, and there it
was. The remedy is a command of yours, tried on copies before it touches the server.

## A program we did not write

The shop and the till are ours, and made to fail. [Gitea](https://about.gitea.com) is not.
This is version 29 from its own image on 512 MB, with the repositories of git, redis and curl
in it. Its access log is switched on and it keeps its data in SQLite; all else is as it comes.

```text
$ sudo -E nightcast forecast gitea

  0%         It may fall over on the way, at 00:00, and gets up again by itself.
             24 copies lived tonight. None stayed down. That leaves a chance of at most 10%, nine
             times in ten. 7 fell over and got up again by themselves.

  Why        It runs, but answers nobody.

  Visitors   In 24 of 24 nights somebody waits longer than a second for an answer. The longest was
             19.8 s, at 00:00.

  Check      A copy lived the same 34 min 14 s as the real server: 171 of 171 visitors got the
             answer they really got, and it had as much memory left, to the megabyte.
```

At midnight Gitea has `git fsck` go through all its repositories. That is its default, and on
a server this small hardly anybody else gets through in the meantime, for up to half a minute.
Nightcast knows nothing of Gitea. It found the port and the log by looking at what the
program has open, and the rest by living the night.
## Walk into the night

A forecast that says "at three" can be looked at from inside. This is a shell in a
copy of the shop, a minute before it goes down. Its clock says so, its visitors keep
coming, and whatever you do there happens to nobody.

```text
$ sudo -E nightcast visit shop 12

  Night 12 of shop. It is 02:59 in there.
  It goes down at 03:00, in 60 seconds.
  This is a copy: whatever you do in it happens to nobody.

root@visit-12:~# date +%T; grep MemAvailable /proc/meminfo
02:59:04
MemAvailable:     220280 kB
root@visit-12:~# tail -1 /data/access.log
::ffff:198.18.0.2 - - [01/Jan/2027:02:59:04 +0100] "GET / HTTP/1.1" 200 2098 "-" "nightcast"
root@visit-12:~# date +%T; grep MemAvailable /proc/meminfo
03:00:58
MemAvailable:       7764 kB
root@visit-12:~# exit

  Since 03:00 nobody has had an answer.

  The night is over and the copy is gone.
```

## How it works

1. **Capture.** One virtax point of the running machine: memory, processors, disks.
   Everything after this happens to copies.
2. **Tonight, 24 times.** Its own access log says who came on each of the last 14
   nights. Every one of them is a night that tonight may be like, those like this
   weekday the most, with more or fewer people as today was busier or quieter so far.
3. **Live them.** 24 machines start from the point, on a network that leads nowhere.
   Each lives its night in time lapse, with its visitors, until morning or until it
   is down.
4. **Look at what happened.** A tiny program in each copy says what is left of memory,
   disk and files, and what the kernel says. That gives the cause, and the amount that
   tells the nights that end well from those that do not. Some of the copies that went
   down live on, to see whether they get up again.
5. **Try what may help** on the nights that went wrong: more memory, a restart, or a
   command of yours.
6. **Check.** A copy lives what the real server has lived in the meantime.

[How it works inside](docs/inside.md) goes further.

## What is new

### A night in ninety seconds

virtax copies a running machine in a moment, but a copy lives no faster than anybody
else, and tonight takes all night. So Nightcast comes with a change to virtax's
machine monitor: [**time lapse**](patch/README.md), 2,720 lines of Rust, its tests
among them.

A server mostly waits. While something in the copy runs, it runs at full speed on the
real processor. The moment every processor has halted and no disk or packet is under
way, all clocks of the machine leap to whatever comes first: a timer of its own, or
the next visitor. Then the timer fires at exactly the hour it was set for.

| 12 hours in a machine with one processor | |
| --- | ---: |
| Took | 64.5 s, 670 times as fast |
| One-second timers that fired | 43,200 of 43,200 |
| Too early | 0 |
| Late | 0.06 ms on average, 0.18 ms at worst |

Simulators do this too, but they emulate the processor. Here a machine under KVM does
it, with its own kernel and its own programs, at the speed of the hardware.

### Visitors who live in the server's time

The copy's clock jumps by minutes. A normal network connection to it would time out
at the first leap. So the visitors are [a small TCP and HTTP stack of our
own](engine/src/crowd.rs) that writes packets straight onto the copy's network card
and goes by the copy's clock. It tells the monitor when the next visitor comes, and
no leap passes that moment.

### Odds that are held to account

The rule that makes tonight out of past nights was chosen on the log of one server.
Then it was fixed and tried once on seven months of another's, which it had never
seen. The visitors in this exam are real, and the servers are models, since what a real one
does is for the copies to find out. That made 6,320 forecasts:

| It said, on average | 3% | 20% | 39% | 58% | 79% | 97% |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| The server then went down in | 4% | 19% | 37% | 56% | 79% | 95% |

And every forecast checks itself against the real server before you act on it. The
longest check was a whole night: the shop lived 8 hours and 26 minutes for real, and a
copy lived them again. All 4,192 visitors got the answer they really got, and its memory
came within 1 MB. [How well it forecasts](docs/how-well-it-forecasts.md) has all the numbers and how to get
them again.

## Try it

You need a server with virtax on it, x86-64: [one
server](https://docs.virtax.dev/setup/install/one-server) is enough. It works with
v0.1.30, the newest as of 1 January 2027, and with v0.1.29, with which all of this was
measured. On another one, the installer looks whether the time lapse fits it, and runs
its tests. `version = "0.1.30"` under `[release]` in `cluster.toml` gets that release.

```sh
git clone https://github.com/justhereandthere/nightcast
cd nightcast
./install.sh
```

This builds the machine monitor with time lapse, puts it in place of the installed
one, and builds `nightcast`. It takes about four minutes on 8 processors.
`./install.sh --undo` puts the monitor that was there before back. Then, with
`VIRTAX_API` and `VIRTAX_API_KEY` set as for `vx`:

```sh
sudo -E nightcast doctor             # is all there?
sudo -E nightcast demo               # opens a small shop that has a problem tonight: 3 minutes
sudo -E nightcast town &             # its visitors
sudo -E nightcast forecast shop      # how will its night go? 7 minutes, and 8 for what would help
sudo -E nightcast serve              # the same in a browser
```

The demo is a real shop with a real past: it is set back by up to a day and a half
and lives all of it, visited by people who came to NASA's web server in July 1995.
Every night at three it backs up all its orders, and for that it reads them all into
memory. At whatever hour you open it, the shop is in a time zone where it is evening by
then, and its next backup is a close call. `nightcast demo till --fault certificate` opens
the till.

### Your own server

```sh
sudo -E nightcast forecast my-server
```

It finds the port by itself, and the access log that its programs have open, with the parts
of it that were put away each night. If it does not, or if you want more:

| | |
| --- | --- |
| `--log /var/log/app/access.log` | where the log is, in the common or combined format; `-` for what the command writes |
| `--port 8080`, `--check /health` | where visitors come in, and the page that says it is up |
| `--try 'systemctl restart worker'` | a remedy of yours, run in copies only |
| `--for 6h`, `--nights 48` | how far to look, and how many nights to live |
| `--tell https://hooks.slack.com/…` | posts the forecast to Slack, Discord or anything that takes JSON |
| `--above 20` | posts only from this chance on, and ends with status 2 |

Every evening at six, and only when there is something to worry about:

```cron
0 18 * * *  root  set -a; . /etc/nightcast.env; nightcast forecast my-server --above 20 --tell "$HOOK"
```

### Afterwards

| | |
| --- | --- |
| `nightcast visit shop 12` | walks into night 12, a minute before it goes down |
| `nightcast apply shop 1` | does what helped to the real server; asks first |
| `nightcast check shop` | has a copy live all that the real one has lived since, and compares them |
| `nightcast show`, `list` | forecasts that were made |
| `nightcast clear` | removes the captures that are kept for visits |
| `nightcast serve --public` | a page for everybody: guests may look, and have some nights lived once more on copies, 20 times an hour. They cannot start, change or stop anything |

## What it cannot do

- **Copies reach nobody.** They have no way out and no other machines beside them. A
  server that needs a database elsewhere is forecast as if that were away.
- **Only what a log tells comes again.** Visitors ask for the same pages. What they
  sent in a form is not in a log, so nothing is posted.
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
| [`demo/`](demo) | The shop, the till, and their visitors |
| [`docs/`](docs) | How it works inside, and how well it forecasts, with the exam to run again |

## Licence

Apache-2.0, except for the patch: it changes virtax's core and stays under virtax's
own licence for it, see [`patch/`](patch/README.md#its-licence). The fonts are B612
and Ysabeau, under the [Open Font License](web/fonts). The visitors come from the
[Internet Traffic Archive](https://ita.ee.lbl.gov/html/contrib/NASA-HTTP.html), a log
collected by Jim Dumoulin of the Kennedy Space Center.
