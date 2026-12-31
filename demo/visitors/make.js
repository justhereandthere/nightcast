// Makes visitors.gz, the people who visit the demo: a third of those who came
// to NASA's web server in the first 27 days of July 1995, with the moments
// they came at and which page each asked for, as numbers. Who they were is
// not in it.
//
//   curl -O https://ita.ee.lbl.gov/traces/NASA_access_log_Jul95.gz
//   node make.js NASA_access_log_Jul95.gz visitors.gz
//
// The log is the Internet Traffic Archive's, collected by Jim Dumoulin of
// the Kennedy Space Center; it may be freely redistributed.
const fs = require('node:fs');
const readline = require('node:readline');
const zlib = require('node:zlib');

const [from, to] = process.argv.slice(2);
const DAYS = 27;
const visits = [];
const people = new Map();
const pages = new Map();

function third(name) {
  let hash = 2166136261;
  for (const c of name) hash = Math.imul(hash ^ c.charCodeAt(0), 16777619) >>> 0;
  return hash % 3 === 0;
}

async function make() {
  const lines = readline.createInterface({ input: fs.createReadStream(from).pipe(zlib.createGunzip()), crlfDelay: Infinity });
  for await (const line of lines) {
    const found = line.match(/^(\S+) .*?\[(\d\d)\/Jul\/1995:(\d\d):(\d\d):(\d\d) [^\]]*\] "GET (\/\S*)/);
    if (!found) continue;
    const [, who, day, hour, minute, second, page] = found;
    if (Number(day) > DAYS || !third(who)) continue;
    visits.push([(Number(day) - 1) * 86400 + hour * 3600 + minute * 60 + Number(second), who, page]);
  }
  visits.sort((a, b) => a[0] - b[0]);
  const counts = new Map();
  for (const [, , page] of visits) counts.set(page, (counts.get(page) || 0) + 1);
  [...counts].sort((a, b) => b[1] - a[1]).forEach(([page], rank) => pages.set(page, rank));
  let last = 0;
  const text = visits.map(([at, who, page]) => {
    if (!people.has(who)) people.set(who, people.size);
    const line = `${at - last} ${people.get(who)} ${pages.get(page)}`;
    last = at;
    return line;
  });
  fs.writeFileSync(to, zlib.gzipSync(`${text.join('\n')}\n`, { level: 9 }));
  console.log(`${visits.length} visits of ${people.size} people to ${pages.size} pages in ${DAYS} days: ${fs.statSync(to).size} bytes`);
}

make();
