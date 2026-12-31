// How good are odds that are made from a log alone? This asks real logs of two
// servers. The rule was chosen on NASA's, at the Kennedy Space Center, July and
// August 1995. The exam is the University of Saskatchewan's, June to December
// 1995, which nobody had looked at before the rule was fixed.
//
//   curl -O https://ita.ee.lbl.gov/traces/NASA_access_log_Jul95.gz
//   curl -O https://ita.ee.lbl.gov/traces/NASA_access_log_Aug95.gz
//   curl -O https://ita.ee.lbl.gov/traces/usask_access_log.gz
//   node docs/exam.js
//
// At four hours of every day it does what Nightcast does (engine/src/tonight.rs):
// makes 24 plausible next twelve hours out of the last two weeks, and counts in
// how many a server goes down. Then it looks at what really came.
//
// The servers are only models here, of the two ways to go down that depend on
// who comes. One does so much work a second, and is down once half a minute of
// work waits. The other loses a little memory to every visitor, and is down when
// there is none left. Each comes in four sizes.
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const zlib = require('node:zlib');

const NIGHTS = 24;
const TRUST = 0.4; // how much of today's difference from a past day is taken to last
const SPREAD = 0.1; // the width of what chance adds, in the logarithm of how many come
const ALIKE = 0.3; // how far a night may be from what its weekday usually brings and still be much like it
const UNLIKE = 0.02; // what a night counts that is nothing like it

const STEP = 5; // seconds
const MINUTE = 60 / STEP;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const LENGTH = 12 * HOUR;
const LATELY = 3 * HOUR;
const MONTHS = 'Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec'.split(' ');

/** Logs as what came in every five seconds: how many, and how much work. */
async function read(files, first, days) {
  const log = { came: new Float64Array(days * DAY), work: new Float64Array(days * DAY), read: 0 };
  for (const file of files) {
    for await (const line of readline.createInterface({ input: fs.createReadStream(file).pipe(zlib.createGunzip()), crlfDelay: Infinity })) {
      const when = line.match(/\[(\d\d)\/(\w{3})\/(\d{4}):(\d\d):(\d\d):(\d\d)/);
      if (!when) continue;
      const [, day, month, year, hour, minute, second] = when;
      const step = Math.floor((Date.UTC(year, MONTHS.indexOf(month), day, hour, minute, second) - first) / 1000 / STEP);
      if (step < 0 || step >= log.came.length) continue;
      log.came[step]++;
      log.work[step] += 1 + (Number(line.slice(line.lastIndexOf(' ') + 1)) || 0) / 20000; // 1 more for every 20 kB
      log.read++;
    }
  }
  const sums = (of) => of.reduce((all, one, at) => ((all[at + 1] = all[at] + one), all), new Float64Array(of.length + 1));
  Object.assign(log, { days, cameUntil: sums(log.came), workUntil: sums(log.work), silentUntil: sums(silences(log)) });
  return log;
}

/** Where nobody came for half an hour, though a hundred usually would have, no log was kept. */
function silences({ came, read }) {
  const silent = new Uint8Array(came.length);
  let quiet = 0;
  for (let at = 0; at <= came.length; at++) {
    if (at < came.length && came[at] === 0) quiet++;
    else {
      if (quiet > 30 * MINUTE && (quiet * read) / came.length > 100) silent.fill(1, at - quiet, at);
      quiet = 0;
    }
  }
  return silent;
}

let seed = 7;
const chance = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const bell = () => Math.sqrt(-2 * Math.log(chance())) * Math.cos(2 * Math.PI * chance());
const mean = (some, of) => some.reduce((all, one) => all + of(one), 0) / some.length;

/** The least work a step that a server has to be able to do to get through these twelve hours. */
function needed(work, at) {
  const goesDown = (strength) => {
    let waiting = 0;
    for (let step = at; step < at + LENGTH; step++) {
      waiting = Math.max(0, waiting + work[step] - strength);
      if (waiting > (strength * 30) / STEP) return true;
    }
    return false;
  };
  let [little, much] = [0, work.subarray(at, at + LENGTH).reduce((most, one) => Math.max(most, one), 1e-6)];
  for (let n = 0; n < 22; n++) {
    const middle = (little + much) / 2;
    if (goesDown(middle)) little = middle;
    else much = middle;
  }
  return much;
}

/** 24 of the past nights, each as often as it is like this weekday, and how many come for each that came. */
function tonight(past, today) {
  const many = (night) => Math.log(night.came + 1);
  const same = past.filter((night) => night.ago % 7 === 0);
  const usual = same.length ? mean(same, many) : 0;
  const counts = past.map((night) => (same.length ? UNLIKE + Math.exp(-(((many(night) - usual) / ALIKE) ** 2) / 2) : 1));
  const all = counts.reduce((sum, one) => sum + one, 0);
  const nights = [];
  let [upto, first] = [0, chance()];
  past.forEach((night, n) => {
    upto += (counts[n] / all) * NIGHTS;
    while (nights.length < NIGHTS && nights.length + first < upto) {
      nights.push({ night, scale: ((today + 5) / (night.before + 5)) ** TRUST * Math.exp(SPREAD * bell()) });
    }
  });
  return nights;
}

/** Every forecast that can be made in a log, and what came. */
function forecasts(log) {
  const hole = (from, to) => log.silentUntil[to] > log.silentUntil[from];
  const known = new Map();
  const night = (at, ago) => {
    if (!known.has(at)) {
      known.set(at, {
        came: log.cameUntil[at + LENGTH] - log.cameUntil[at],
        before: log.cameUntil[at] - log.cameUntil[at - LATELY],
        needs: needed(log.work, at),
      });
    }
    return { ago, ...known.get(at) };
  };
  const made = [];
  for (let day = 8; day < log.days; day++) {
    for (const hour of [0, 6, 12, 18]) {
      const now = day * DAY + hour * HOUR;
      if (now + LENGTH > log.came.length || hole(now - DAY, now + LENGTH)) continue;
      const past = [];
      for (let ago = 1; ago <= 14; ago++) {
        const then = now - ago * DAY;
        if (then >= DAY && !hole(then - DAY, then + LENGTH)) past.push(night(then, ago));
      }
      if (past.length < 5) continue;
      const real = night(now, 0);
      const nights = tonight(past, real.before);
      const down = (limit, of) => ({
        said: mean(nights, ({ night, scale }) => Number(of(night) * scale > limit)),
        asTheyWere: mean(past, (night) => Number(of(night) > limit)),
        yesterday: Number(of(past[0]) > limit),
        came: Number(of(real) > limit),
      });
      // Servers are made for their busiest minutes: these for 1 to 2 times what the busiest hundredth of last week's had.
      const minutes = [];
      for (let at = now - 7 * DAY; at < now; at += MINUTE) if (!hole(at, at + MINUTE)) minutes.push(log.workUntil[at + MINUTE] - log.workUntil[at]);
      const busy = minutes.sort((a, b) => a - b)[Math.floor(minutes.length * 0.99)] / MINUTE;
      for (const size of [1, 1.25, 1.5, 2]) made.push({ kind: 'work', ...down(busy * size, (night) => night.needs) });
      // And these have memory for 0.75 to 1.5 times as many visitors as an ordinary night brings.
      const usual = past.map((night) => night.came).sort((a, b) => a - b)[Math.floor(past.length / 2)];
      for (const size of [0.75, 1, 1.25, 1.5]) made.push({ kind: 'memory', ...down(usual * size, (night) => night.came) });
    }
  }
  return made;
}

function mark(name, made, usual) {
  console.log(`\n${name}: ${made.length} forecasts, and the server went down in ${made.filter((one) => one.came).length}\n`);
  console.log('  said         times   on average   it really went down');
  for (const [from, to] of [[0, 10], [10, 30], [30, 50], [50, 70], [70, 90], [90, 101]]) {
    const some = made.filter((one) => one.said * 100 >= from && one.said * 100 < to);
    if (!some.length) continue;
    const percent = (of) => `${(100 * mean(some, of)).toFixed(0)}%`;
    console.log(`  ${`${from} to ${Math.min(to, 100)}%`.padEnd(12)} ${String(some.length).padStart(5)}   ${percent((one) => one.said).padStart(10)}   ${percent((one) => one.came).padStart(19)}`);
  }
  console.log('\n  error, 0 being perfect           of work   of memory   both');
  const errors = (what, guess) => {
    const error = (some) => mean(some, (one) => (guess(one) - one.came) ** 2).toFixed(3);
    const of = (kind) => error(made.filter((one) => one.kind === kind));
    console.log(`  ${what.padEnd(32)} ${of('work').padStart(7)} ${of('memory').padStart(11)} ${error(made).padStart(6)}`);
  };
  errors('Nightcast', (one) => one.said);
  errors('the past nights as they were', (one) => one.asTheyWere);
  errors('what came the day before', (one) => one.yesterday);
  errors("always NASA's rate", (one) => usual[one.kind]);
}

(async () => {
  const from = process.argv[2] || '.';
  const files = ['NASA_access_log_Jul95.gz', 'NASA_access_log_Aug95.gz', 'usask_access_log.gz'].map((name) => path.join(from, name));
  if (!files.every((file) => fs.existsSync(file))) {
    console.error('It needs the three logs named at the top of this file: node docs/exam.js DIRECTORY');
    process.exit(2);
  }
  const nasa = await read(files.slice(0, 2), Date.UTC(1995, 6, 1), 62);
  const sask = await read(files.slice(2), Date.UTC(1995, 5, 1), 214);
  console.log(`${(nasa.read / 1e6).toFixed(2)} and ${(sask.read / 1e6).toFixed(2)} million requests`);
  const chosen = forecasts(nasa);
  const usual = Object.fromEntries(['work', 'memory'].map((kind) => [kind, mean(chosen.filter((one) => one.kind === kind), (one) => one.came)]));
  mark('NASA, on which the rule was chosen', chosen, usual);
  mark('Saskatchewan, the exam', forecasts(sask), usual);
})();
