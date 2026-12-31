// The Night Shop: a small real store. One file, no dependencies, a real
// database on its disk, and two ordinary mistakes that no test of it finds,
// because each is harmless until the other has had a long day.
//
//   1. It keeps every page it makes, so that nobody waits for one twice. The
//      key has the visitor in it, and nothing is ever let go of.
//   2. Every night at three it backs its orders up, all of them in memory at once.
const fs = require('node:fs');
const http = require('node:http');
const zlib = require('node:zlib');
const { DatabaseSync } = require('node:sqlite');

const DATA = process.env.DATA || '/data';
const PORT = Number(process.env.PORT || 8080);
const PAST = Number(process.env.ORDERS || 42500);
const NOTE = 'Please leave it at the back door, the bell wakes the dog. '.repeat(15);
fs.mkdirSync(DATA, { recursive: true });

const db = new DatabaseSync(`${DATA}/shop.db`);
db.exec(`pragma journal_mode = wal; pragma synchronous = normal;
  create table if not exists item (id integer primary key, name text, price int, about text);
  create table if not exists orders (id integer primary key, visitor text, item int, price int, at int, note text)`);
if (!db.prepare('select count(*) n from item').get().n) stock();

const item = db.prepare('select * from item where id = ?');
const some = db.prepare('select * from item where id between ? and ?');
const order = db.prepare('insert into orders (visitor, item, price, at, note) values (?, ?, ?, ?, ?)');
const log = fs.createWriteStream(`${DATA}/access.log`, { flags: 'a' });
const sessions = new Map();
const pages = new Map();

http.createServer((ask, answer) => {
  const visitor = String(ask.headers['x-forwarded-for'] || ask.socket.remoteAddress).split(',')[0].trim();
  const url = new URL(ask.url, 'http://shop');
  const thing = url.pathname.match(/^\/item\/(\d+)$/);
  let status = 200;
  let type = 'text/html; charset=utf-8';
  let body;
  if (url.pathname === '/up') {
    type = 'text/plain';
    body = Buffer.from('up\n');
  } else if (url.pathname === '/') {
    remember(visitor);
    body = kept(`${visitor} /`, front);
  } else if (thing) {
    const id = (Number(thing[1]) % 5000) + 1;
    const session = remember(visitor);
    body = kept(`${visitor} ${id}`, () => about(item.get(id)));
    if (id % 9 === 0) { // every ninth thing is one that people buy
      session.bought.push(id);
      order.run(visitor, id, item.get(id).price, Date.now(), NOTE);
    }
  } else {
    status = 404;
    body = Buffer.from(frame('Not here', '<p>There is nothing on this shelf.</p>'));
  }
  answer.writeHead(status, { 'content-type': type, 'content-length': body.length });
  answer.end(ask.method === 'HEAD' ? undefined : body);
  if (url.pathname !== '/up') log.write(line(visitor, ask, status, body.length));
}).listen(PORT, () => console.log(`the shop is open on ${PORT}`));
// The first program of a machine is only stopped by a signal that it listens to.
process.on('SIGTERM', () => process.exit());

function remember(visitor) {
  let session = sessions.get(visitor);
  if (!session) {
    session = { bought: [], since: Date.now() };
    sessions.set(visitor, session);
  }
  session.seen = Date.now();
  return session;
}

// Mistake 1.
function kept(key, make) {
  let page = pages.get(key);
  if (!page) {
    page = Buffer.from(make());
    pages.set(key, page);
  }
  return page;
}

// Visitors are forgotten after half an hour.
setInterval(() => {
  const old = Date.now() - 30 * 60e3;
  for (const [visitor, session] of sessions) if (session.seen < old) sessions.delete(visitor);
}, 30e3);

let backedUp = '';
setInterval(() => {
  const now = new Date();
  const day = now.toDateString();
  if (now.getHours() !== 3 || backedUp === day) return;
  backedUp = day;
  // Mistake 2.
  const orders = db.prepare('select orders.*, item.name from orders join item on item.id = orders.item').all();
  const text = Buffer.from(orders.map((one) => JSON.stringify(one)).join('\n'));
  fs.writeFileSync(`${DATA}/backup.json.gz.new`, zlib.gzipSync(text));
  fs.renameSync(`${DATA}/backup.json.gz.new`, `${DATA}/backup.json.gz`);
  console.log(`${orders.length} orders backed up`);
}, 10e3);

function line(visitor, ask, status, bytes) {
  const now = new Date();
  const two = (n) => String(n).padStart(2, '0');
  const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  const ahead = -now.getTimezoneOffset();
  const zone = `${ahead < 0 ? '-' : '+'}${two(Math.floor(Math.abs(ahead) / 60))}${two(Math.abs(ahead) % 60)}`;
  const day = `${two(now.getDate())}/${months[now.getMonth()]}/${now.getFullYear()}`;
  const hour = `${two(now.getHours())}:${two(now.getMinutes())}:${two(now.getSeconds())}`;
  const agent = String(ask.headers['user-agent'] || '-').replaceAll('"', '');
  return `${visitor} - - [${day}:${hour} ${zone}] "${ask.method} ${ask.url} HTTP/${ask.httpVersion}" ${status} ${bytes} "-" "${agent}"\n`;
}

function frame(title, body) {
  return `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>${title} · The Night Shop</title>
<style>
  body { margin: 0; background: #11131c; color: #ece6d8; font: 18px/1.55 Georgia, serif }
  main { max-width: 44rem; margin: 12vh auto; padding: 0 1.5rem }
  h1 { font-weight: 400; font-size: 2.6rem; line-height: 1.1; margin: 0 0 1rem }
  a { color: #f3c677; text-decoration: none }
  a:hover { text-decoration: underline }
  ul { list-style: none; padding: 0 }
  li { display: flex; justify-content: space-between; border-top: 1px solid #2b2f42; padding: .7rem 0 }
  .price { color: #9aa3c7 }
  small { color: #8a90ab }
</style>
<main><small>The Night Shop, open while you are up</small><h1>${title}</h1>${body}</main>
</html>`;
}

function front() {
  const first = Math.floor(Math.random() * 4980) + 1;
  const list = some.all(first, first + 11).map((one) => `<li><a href="/item/${one.id - 1}">${one.name}</a><span class="price">$${one.price}</span></li>`);
  return frame('Things for people who are still awake', `<ul>${list.join('')}</ul>`);
}

function about(one) {
  return frame(one.name, `<p>${one.about}</p><p class="price">$${one.price}, at your door before it is light.</p><p><a href="/">Back to the shelves</a></p>`);
}

function stock() {
  const kinds = ['lamp', 'kettle', 'blanket', 'radio', 'notebook', 'clock', 'candle', 'chair', 'teapot', 'telescope'];
  const looks = ['Quiet', 'Copper', 'Midnight', 'Folding', 'Northern', 'Paper', 'Velvet', 'Second-best', 'Lighthouse', 'Tin'];
  const uses = ['for reading', 'for the balcony', 'for long drives', 'for bad dreams', 'for early trains'];
  const words = 'Made slowly by somebody who could not sleep either, and tested on a night much like this one. '.repeat(58);
  const add = db.prepare('insert into item (name, price, about) values (?, ?, ?)');
  const past = db.prepare('insert into orders (visitor, item, price, at, note) values (?, ?, ?, ?, ?)');
  db.exec('begin');
  for (let n = 0; n < 5000; n++) {
    const name = `${looks[n % 10]} ${kinds[Math.floor(n / 10) % 10]} ${uses[Math.floor(n / 100) % 5]}, no. ${n + 1}`;
    add.run(name, 5 + ((n * 37) % 180), `${name}. ${words}`);
  }
  for (let n = 0; n < PAST; n++) {
    past.run(`100.64.${n % 200}.${n % 250}`, (n % 5000) + 1, 5 + ((n * 37) % 180), Date.now() - (PAST - n) * 60e3, NOTE);
  }
  db.exec('commit');
}
