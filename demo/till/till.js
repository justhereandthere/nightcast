// The Till: tells whoever comes to the Night Shop what a thing costs, and asks
// the bank first. One file, no dependencies, and one ordinary mistake:
//
//   The bank's certificate is renewed by hand, and whoever used to do it has
//   left. It is good until 02:14 tonight.
//
// Nothing about it looks wrong before. It has memory, disk and time to spare.
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const tls = require('node:tls');
const { generateKeyPairSync, randomBytes, sign } = require('node:crypto');

const DATA = process.env.DATA || '/data';
const PORT = Number(process.env.PORT || 8080);
const BANK = Number(process.env.BANK || 8443);
const NAME = 'bank.internal';
const KEPT = `${DATA}/bank.pem`;
const DAY = 86400e3;
fs.mkdirSync(DATA, { recursive: true });

// `node till.js renew`: what nobody remembered to do.
if (process.argv[2] === 'renew') {
  certify(new Date(Date.now() + 90 * DAY));
  console.log('the bank has a new certificate, good for 90 days');
  process.exit();
}
if (!fs.existsSync(KEPT)) certify(tonight());

// The bank, which in this demo lives next door. It shows whatever certificate it has at the time.
const shows = (_, done) => done(null, tls.createSecureContext(papers()));
https.createServer({ SNICallback: shows }, (ask, answer) => answer.end('{"open":true}')).listen(BANK, '127.0.0.1');

const log = fs.createWriteStream(`${DATA}/access.log`, { flags: 'a' });

http.createServer(async (ask, answer) => {
  const visitor = String(ask.headers['x-forwarded-for'] || ask.socket.remoteAddress).split(',')[0].trim();
  let status = 200;
  let words;
  try {
    await open();
    words = page('That will be $12', '<p>Pay when it is at your door.</p>');
  } catch (error) {
    status = 502;
    words = page('We cannot take money right now', '<p>Please come back in a while.</p>');
    console.error(`the bank cannot be asked: ${error.message}`);
  }
  const body = Buffer.from(words);
  answer.writeHead(status, { 'content-type': 'text/html; charset=utf-8', 'content-length': body.length });
  answer.end(ask.method === 'HEAD' ? undefined : body);
  log.write(line(visitor, ask, status, body.length));
}).listen(PORT, () => console.log(`the till is open on ${PORT}`));
// The first program of a machine is only stopped by a signal that it listens to.
process.on('SIGTERM', () => process.exit());

/** Asks the bank whether it is open, over a connection of its own. */
function open() {
  return new Promise((well, badly) => {
    const asked = https.get({ host: '127.0.0.1', port: BANK, servername: NAME, ca: papers().cert, agent: false }, (answer) => {
      answer.resume();
      answer.on('end', well);
    });
    asked.on('error', badly);
  });
}

function papers() {
  const text = fs.readFileSync(KEPT, 'utf8');
  return { key: text, cert: text.slice(text.indexOf('-----BEGIN CERTIFICATE')) };
}

function tonight() {
  const at = new Date();
  at.setHours(2, 14, 0, 0);
  return at > Date.now() ? at : new Date(at.getTime() + DAY);
}

/** Writes a key and a certificate that the bank signs for itself, good until then. */
function certify(until) {
  const der = (tag, ...parts) => {
    const body = Buffer.concat(parts);
    const size = body.length < 128 ? [body.length] : [0x82, body.length >> 8, body.length & 255];
    return Buffer.concat([Buffer.from([tag, ...size]), body]);
  };
  const time = (at) => der(0x17, Buffer.from(`${at.toISOString().replace(/\D/g, '').slice(2, 14)}Z`));
  const name = der(0x30, der(0x31, der(0x30, Buffer.from('0603550403', 'hex'), der(0x0c, Buffer.from(NAME)))));
  const how = der(0x30, Buffer.from('06032b6570', 'hex')); // Ed25519
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const says = der(0x30, der(2, Buffer.concat([Buffer.from([1]), randomBytes(8)])), how, name, der(0x30, time(new Date(Date.now() - 90 * DAY)), time(until)), name, publicKey.export({ type: 'spki', format: 'der' }));
  const whole = der(0x30, says, how, der(3, Buffer.from([0]), sign(null, says, privateKey)));
  const text = whole.toString('base64').replace(/.{64}/g, '$&\n');
  fs.writeFileSync(`${KEPT}.new`, `${privateKey.export({ type: 'pkcs8', format: 'pem' })}-----BEGIN CERTIFICATE-----\n${text}\n-----END CERTIFICATE-----\n`, { mode: 0o600 });
  fs.renameSync(`${KEPT}.new`, KEPT);
}

function line(visitor, ask, status, bytes) {
  const now = new Date();
  const two = (n) => String(n).padStart(2, '0');
  const month = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'][now.getMonth()];
  const ahead = -now.getTimezoneOffset();
  const zone = `${ahead < 0 ? '-' : '+'}${two(Math.floor(Math.abs(ahead) / 60))}${two(Math.abs(ahead) % 60)}`;
  const when = `${two(now.getDate())}/${month}/${now.getFullYear()}:${two(now.getHours())}:${two(now.getMinutes())}:${two(now.getSeconds())} ${zone}`;
  return `${visitor} - - [${when}] "${ask.method} ${ask.url} HTTP/${ask.httpVersion}" ${status} ${bytes} "-" "-"\n`;
}

function page(title, body) {
  return `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>${title} · The Night Shop</title>
<style>
  body { margin: 0; background: #11131c; color: #ece6d8; font: 18px/1.55 Georgia, serif }
  main { max-width: 44rem; margin: 12vh auto; padding: 0 1.5rem }
  h1 { font-weight: 400; font-size: 2.6rem; line-height: 1.1; margin: 0 0 1rem }
</style>
<main><h1>${title}</h1>${body}</main>
</html>`;
}
