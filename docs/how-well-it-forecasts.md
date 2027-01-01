# How well it forecasts

A forecast is only worth what it gets right. There are three things to get right,
and each has its own test here.

| The question | The test |
| --- | --- |
| Does a copy do what the real server would? | It lives what the real server has lived, and the two are compared. |
| Are the nights it lives like the nights to come? | A rule chosen on one server's log is tried on seven months of another's. |
| Do both together give the right odds? | Evening after evening, copies live the nights that were forecast and then the one that comes. |

## Does a copy do what the real server would?

Every forecast ends with this test. While the copies live tonight, the real server
goes on for some minutes. Then one more copy is made from the first capture. It
lives those same minutes in time lapse, with the visitors who really came at the
second they really came, and is held against the real server.

Eight of them, on 31 December 2026:

| | Lived again | Visitors who got the same answer | Memory left: real, copy | Disk left: real, copy |
| --- | ---: | ---: | ---: | ---: |
| The shop, with 40,000 orders | 11&nbsp;min&nbsp;19&nbsp;s | 77 of 77 | 239,&nbsp;239&nbsp;MB | 9,590,&nbsp;9,590&nbsp;MB |
| The shop, with 41,000 | 6&nbsp;min&nbsp;59&nbsp;s | 117 of 117 | 238,&nbsp;238&nbsp;MB | 9,588,&nbsp;9,588&nbsp;MB |
| The same, later | 6&nbsp;min&nbsp;24&nbsp;s | 71 of 71 | 235,&nbsp;235&nbsp;MB | 9,588,&nbsp;9,588&nbsp;MB |
| The shop, with 42,500 | 6&nbsp;min&nbsp;21&nbsp;s | 116 of 116 | 233,&nbsp;233&nbsp;MB | 9,585,&nbsp;9,585&nbsp;MB |
| The same, later | 5&nbsp;min&nbsp;48&nbsp;s | 69 of 69 | 231,&nbsp;231&nbsp;MB | 9,585,&nbsp;9,585&nbsp;MB |
| The same, later still | 5&nbsp;min&nbsp;27&nbsp;s | 70 of 70 | 228,&nbsp;229&nbsp;MB | 9,585,&nbsp;9,585&nbsp;MB |
| The till | 3&nbsp;min&nbsp;40&nbsp;s | 50 of 50 | 389,&nbsp;389&nbsp;MB | 9,731,&nbsp;9,731&nbsp;MB |
| The same, later | 3&nbsp;min&nbsp;34&nbsp;s | 82 of 82 | 389,&nbsp;389&nbsp;MB | 9,731,&nbsp;9,731&nbsp;MB |

A forecast whose copy did something else says so first of all: "Do not rely on
this forecast."

`nightcast check shop` does it again at any later time, for all the hours since. So
the longest test was a whole night. One shop was captured at 21:33 and given 29%. It
then lived its night in real time, with its backup at three, and stayed up. In the
morning a copy lived the same 8 hours and 26 minutes in about a minute and a half:

| | Lived again | Visitors who got the same answer | Memory left |
| --- | ---: | ---: | --- |
| The shop, a whole night | 8&nbsp;h&nbsp;26&nbsp;min | 4,192 of 4,192 | within 1&nbsp;MB |
| The till | 3&nbsp;h&nbsp;7&nbsp;min | 2,504 of 2,504 | within 1&nbsp;MB |

## Are the nights like those to come?

Nightcast makes tonight from the last two weeks. Each past night is one that tonight
may be like. It is scaled by how busy today has been compared with that day, and by
some chance. And it is asked the more often, the closer it came to what the same
weekday brought last week and the week before: a Friday night is told by nights like
Fridays, without anybody saying which days are the weekend.
[`tonight.rs`](../engine/src/tonight.rs) has the whole rule, on two pages.

Three numbers in it could be chosen freely. They were chosen on the log of NASA's web
server at the Kennedy Space Center, July and August 1995. Then the rule was fixed and
tried once on a log it had never seen: that of the University of Saskatchewan's
server, June to December 1995, 2.4 million requests.

The servers in this test are models, of the two ways to go down that depend on who
comes. One does so much work a second and is down once 30 seconds of work wait. The
other loses a little memory to every visitor. Each comes in four sizes, some of them
too small. A forecast is made at four hours of every day, for the twelve hours after.

On the log it had never seen, that makes 6,320 forecasts, and the server went down in
2,223 of them:

| It said | How often | On average | The server really went down in |
| --- | ---: | ---: | ---: |
| 0 to 10% | 2,253 | 3% | 4% |
| 10 to 30% | 1,219 | 20% | 19% |
| 30 to 50% | 688 | 39% | 37% |
| 50 to 70% | 740 | 58% | 56% |
| 70 to 90% | 651 | 79% | 79% |
| 90 to 100% | 769 | 97% | 95% |

So when it says 39%, that is about what it is. The mean squared error, where 0 is
perfect:

| | too much work | too little memory | both |
| --- | ---: | ---: | ---: |
| Nightcast's rule | 0.167 | 0.066 | 0.117 |
| The last two weeks as they were, all alike | 0.187 | 0.121 | 0.154 |
| What came at the same hour the day before | 0.337 | 0.163 | 0.250 |
| Always the rate of NASA's log | 0.279 | 0.222 | 0.250 |

On NASA's own log, on which it was chosen, the rule is a little too worried in the
middle: of the nights it gives 57%, 43 in a hundred go down.

This is the second rule. The first took all past nights alike and allowed more chance,
and was too worried: of the nights it gave 38%, 22 in a hundred went down. The demo
showed it too. Its shop was given 29%, and none of the twelve nights after went down.

[`exam.js`](exam.js) does all of this again in ten seconds, from the public logs.

## Do both together give the right odds?

The demo's shop has two weeks of visitors in its log, and its town has twelve more
evenings. `nightcast exam shop` goes through them one by one. Each gets a forecast of
its own, made of what the log would say by then. Then one more copy lives the night
that really comes, in full.

The shop with 44,000 orders is close to the edge, and mostly over it:

| Evening | It said | What came | Visitors expected | Visitors who came |
| --- | ---: | --- | ---: | ---: |
| Thu 31 Dec | 92% | goes down at 03:00 | 6,075 | 4,867 |
| Fri 1 Jan | 88% | goes down at 03:00 | 7,020 | 5,609 |
| Sat 2 Jan | 92% | goes down at 03:00 | 6,624 | 5,491 |
| Sun 3 Jan | 92% | goes down at 03:00 | 6,418 | 5,937 |
| Mon 4 Jan | 92% | goes down at 03:00 | 7,472 | 5,315 |
| Tue 5 Jan | 92% | goes down at 03:00 | 5,768 | 5,005 |
| Wed 6 Jan | 83% | goes down at 03:00 | 4,911 | 4,591 |
| Thu 7 Jan | 75% | falls and gets up again | 4,325 | 3,753 |
| Fri 8 Jan | 88% | goes down at 03:00 | 4,683 | 5,277 |
| Sat 9 Jan | 88% | goes down at 03:00 | 5,184 | 4,841 |
| Sun 10 Jan | 88% | goes down at 03:00 | 5,615 | 4,144 |
| Mon 11 Jan | 88% | goes down at 03:00 | 6,571 | 5,630 |

It went down in 11 of 12 nights. The forecasts, added up, said 10.5. They gave the one
night it got through the lowest odds of all. Their error is 0.059, where 0 is perfect.
Always saying 92%, which nobody could know beforehand, has 0.076.

The shop with 43,000 orders leaves more room for doubt:

| Evening | It said | What came | Visitors expected | Visitors who came |
| --- | ---: | --- | ---: | ---: |
| Thu 31 Dec | 71% | goes down at 03:00 | 4,570 | 3,904 |
| Fri 1 Jan | 88% | goes down at 03:00 | 5,438 | 4,193 |
| Sat 2 Jan | 83% | goes down at 03:00 | 5,258 | 3,890 |
| Sun 3 Jan | 88% | goes down at 03:00 | 5,178 | 4,630 |
| Mon 4 Jan | 96% | goes down at 03:00 | 5,870 | 4,212 |
| Tue 5 Jan | 83% | goes down at 03:00 | 4,706 | 3,918 |
| Wed 6 Jan | 62% | stays up | 3,923 | 3,588 |
| Thu 7 Jan | 25% | goes down at 03:00 | 3,431 | 3,160 |
| Fri 8 Jan | 62% | goes down at 03:00 | 4,016 | 4,166 |
| Sat 9 Jan | 50% | falls and gets up again | 3,924 | 3,682 |
| Sun 10 Jan | 54% | stays up | 4,069 | 3,160 |
| Mon 11 Jan | 83% | goes down at 03:00 | 5,283 | 4,381 |

It went down in 9 of 12 nights, and the forecasts, added up, said 8.5. The three nights
it got through were all given 62% or less. Once it was wrong the other way: at 25%, it
went down. Their error is 0.153. Always saying 75% has 0.188.

On every evening but Friday the 8th, fewer came than were expected. The two weeks that
the log knows are those in which a space shuttle was launched, on 13 July 1995. The
nights after were a third quieter.

## What all this does not say

- The demo's visitors are real people of 1995 and its shop is a small program. A
  forecast of a large system with a database on another machine has been tried by
  nobody yet.
- Copies have no way out of their network. A server that has to ask somebody
  outside in the night is forecast as if nobody answered.
- What has never happened is not foreseen: a link on the front page of the news, a
  deployment at midnight. The odds are those of an ordinary night.
