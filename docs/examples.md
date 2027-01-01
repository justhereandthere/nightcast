# Three examples

All of these are what Nightcast really said.

## A cash register: nothing looks wrong

One of the two demos is a cash register, called `till`. All night it has at least 388 MB of memory left, its disk is empty,
and everybody gets an answer. But the certificate it asks the bank with runs out tonight:

```text
$ sudo -E nightcast forecast till

  100%       It goes down, at 02:14.
             24 copies lived tonight. All of them went down. The true chance is at least 90%,
             nine times in ten.

  Why        It answers everybody with an error (502).
             the bank cannot be asked: certificate has expired

  With       `node /app/till.js renew`                        0%   nightcast apply till-1231-201645 2
             A restart before the night                     100%   it does not help
```

Nobody told Nightcast to look for certificates. The copies lived until 02:14, and there it
was. The fix is a command of ours, `--try 'node /app/till.js renew'`, tried on copies before it
touches the server.

## Gitea: a program we did not write

The shop and the cash register are ours, and made to fail. [Gitea](https://about.gitea.com) is not. This
is version 29 from its own image on 512 MB, with the repositories of git, redis and curl in it.
Its access log is switched on and it keeps its data in SQLite; all else is as it comes. Its
visitors are made up: who comes when is from the log of NASA's web server, and what they ask for
are Gitea's pages of these repositories.

```text
$ sudo -E nightcast forecast gitea

  0%         It may fall over on the way, at 00:00, and gets up again by itself.
             24 copies lived tonight. None stayed down. That leaves a chance of at most 10%,
             nine times in ten. 7 fell over and got up again by themselves.

  Why        It runs, but answers nobody.

  Visitors   In 24 of 24 nights somebody waits longer than a second for an answer. The longest
             was 19.8 s, at 00:00.

  Check      A copy lived the same 34 min 14 s as the real server: 171 of 171 visitors got the
             answer they really got, and it had as much memory left, to the megabyte.
```

At midnight Gitea has `git fsck` go through all its repositories. That is its default. On a
server this small it means that nobody gets through for 8 to 34 seconds in 7 of 24 nights, and
that in all 24 somebody waits longer than a second. Nightcast knows nothing of Gitea. It
found the port and the log by looking at what the program has open, and the rest by living the
night.

## Walk into the night

A forecast that says "at three" can be looked at from inside. This is a shell in a copy of the
shop, a minute before it goes down. Its clock says so, its visitors keep coming, and whatever
you do there happens to nobody.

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
