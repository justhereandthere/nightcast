// The page of a forecast. The sky goes from now to the morning, with the
// colours it has at each hour. Every line in it is a copy of the server living
// tonight, as high as what the server has left; at the water there is nothing
// left. The stars are the visitors: the more are expected in an hour, the more
// stars there are over it.

const $ = (id) => document.getElementById(id);
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const clamp = (x, low, high) => Math.min(high, Math.max(low, x));
const mix = (a, b, t) => a + (b - a) * t;
const count = new Intl.NumberFormat('en');

// ---------------------------------------------------------------- what is known

const page = {
  mode: 'empty', // empty, ask, live or done
  key: sessionStorage.getItem('nightcast-key') || '',
  knows: false,
  public: false, // whether anybody may have a forecast's nights lived once more
  busy: false,
  machines: [],
  forecasts: [],
  /** The forecast that is being made, and what of it is still being found out. */
  following: null,
  /** Whether one was asked for here that has not begun yet. */
  asked: false,
  trying: new Map(),
  /** In how many of its nights it is being seen what becomes of it after it went down. */
  after: 0,
  checking: false,
};

/** The forecast that is shown, made or being made. */
let cast = blank();

function blank() {
  return { id: '', about: null, hour: 0, zone: 0, length: 0, expected: [], nights: [], odds: null, tipping: null, words: null, full: null, doing: '' };
}

/** A night as it is drawn: what it had left so far, and how far of that is shown. */
function night(n) {
  return { n, points: [], known: 0, shown: 0, end: null, at: null, told: null, splashed: false };
}

// ---------------------------------------------------------------- hours and words

/** A number stays on one line with what it counts. */
const tight = (words) => words.replace(/(\d) (?=(?:MB|GB|ms|min|s|h|seconds|minutes)\b)/g, '$1\u00a0').replace(/min (?=\d)/g, 'min\u00a0').replace(/(\d) of (?=\d)/g, '$1\u00a0of\u00a0');

const clock = (after) => {
  const seconds = Math.floor(cast.hour + cast.zone + after);
  const of = (seconds % 86400 + 86400) % 86400;
  return `${String(Math.floor(of / 3600)).padStart(2, '0')}:${String(Math.floor(of / 60) % 60).padStart(2, '0')}`;
};

/** Whether it is a morning that the forecast ends with, as it is unless only some hours were asked about. */
const morning = () => cast.length >= 4 * 3600 && clock(cast.length) >= '04' && clock(cast.length) < '12';

const day = (seconds, how) => new Intl.DateTimeFormat('en-GB', { timeZone: 'UTC', ...how }).format(new Date(seconds * 1000));

function span(seconds) {
  if (seconds < 100) return `${Math.round(seconds)} s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ${Math.round(seconds % 60)} s`;
  return `${(seconds / 3600).toFixed(1)} h`;
}

const like = (told) => {
  if (!told.ago) return 'as these last hours';
  const date = day(cast.hour + cast.zone - told.ago * 86400, { weekday: 'short', day: 'numeric', month: 'short' });
  const more = Math.round((told.scale - 1) * 100);
  return more === 0 ? date : `${date}, ${Math.abs(more)}% ${more > 0 ? 'more' : 'fewer'} people`;
};

const many = (n, one, more = `${one}s`) => `${count.format(n)} ${n === 1 ? one : more}`;

// ---------------------------------------------------------------- the colours of the hours

// The hour of the day, the sky overhead, and the sky at the horizon.
const HOURS = [
  [0, '#050916', '#141d47'], [4.3, '#050916', '#141d47'], [5.0, '#080f2c', '#2f2e68'], [5.6, '#101c4b', '#7d4a7c'],
  [6.1, '#1b3065', '#d4776a'], [6.6, '#2b4a83', '#f6a968'], [7.1, '#355f98', '#ffd394'], [8.2, '#2f659f', '#b9cfd6'],
  [12, '#255a96', '#9fc0d3'], [16.4, '#28538a', '#cbc3a5'], [17.8, '#22407a', '#f0a862'], [18.5, '#182b61', '#d56a63'],
  [19.2, '#0f1b46', '#83477c'], [20.0, '#090f2c', '#38326b'], [21.0, '#050916', '#171f4a'], [24, '#050916', '#141d47'],
].map(([hour, ...two]) => [hour, ...two.map((hex) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16)))]);

/** The sky after so many seconds of the night: overhead, and at the horizon. A night nobody knows yet is from seven to seven. */
function skies(after) {
  const begins = cast.length ? cast.hour + cast.zone : 19 * 3600;
  const hour = (((begins + after) % 86400 + 86400) % 86400) / 3600;
  const next = HOURS.findIndex(([at]) => at > hour);
  const [[from, a, b], [to, c, d]] = [HOURS[next - 1], HOURS[next]];
  const t = (hour - from) / (to - from);
  return [a.map((x, i) => mix(x, c[i], t)), b.map((x, i) => mix(x, d[i], t))];
}

const low = (height) => Math.exp(-3.4 * height);
const bright = ([r, g, b]) => (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;

/** How bright the sky is behind a place in it. */
function behind(across, up) {
  const [over, horizon] = skies((across / view.wide) * (cast.length || 43200));
  const part = low(clamp((view.sea - up) / view.sea, 0, 1));
  return bright(over.map((c, i) => mix(c, horizon[i], part)));
}

/** By day, what is drawn near the horizon is as dark as the lines are there, and what is above that is whiter than at night. */
function ink(rgb, across, up) {
  const light = up < view.sea ? behind(across, up) : 0;
  return light > 0.45 ? '8 14 44' : light > 0.3 ? '251 250 246' : rgb;
}

// ---------------------------------------------------------------- where things are

const back = $('back').getContext('2d');
const front = $('front').getContext('2d');
const view = { wide: 0, high: 0, sea: 0, top: 0, goal: 0, dots: 1, most: 1, measure: 1, unit: 'MB' };

const x = (after) => (cast.length ? after / cast.length : 0) * view.wide;
const y = (left) => view.sea - clamp(left / view.most, 0, 1.15) * (view.sea - view.top);

/** What the server has left of the thing it goes down of: memory, unless it is known to be another. */
function measured() {
  const kind = cast.tipping?.what ?? cast.full?.causes[0]?.[0]?.kind;
  view.measure = kind === 'disk' ? 2 : kind === 'files' ? 3 : 1;
  view.unit = kind === 'files' ? 'files' : 'MB';
  let most = 0;
  for (const one of cast.nights) for (const point of one.points) most = Math.max(most, point[view.measure]);
  view.most = (most || cast.about?.memory || 512) * 1.06;
}

/** Looks at the page with the words on it that will be there once the night has been shown: nothing is to move when they come. */
function foreseen(look) {
  if (!sweep) return look();
  const parts = [$('headline'), $('sure')];
  const now = parts.map((part) => part.textContent);
  [cast.words.headline, cast.words.sure].forEach((words, at) => (parts[at].textContent = tight(words)));
  const seen = look();
  parts.forEach((part, at) => (part.textContent = now[at]));
  return seen;
}

/** How deep the water is, for a part of the sky's height: hours, ends and the legend are written in it. */
const water = (part) => Math.max(clamp(part, 104, 150), $('key').offsetHeight + 90);

/** How far down the chart has to begin to stay under what is said. A window too short for both gets a longer sky. */
function under() {
  const sky = $('sky');
  const { right, down } = foreseen(worded);
  // The amount that tells is written over the lines, if need be right under the words.
  const above = cast.tipping && x(cast.tipping.at) < right ? 64 : 38;
  const edge = down ? down + above : 0;
  const sea = edge + 150;
  const asked = $('ask').hidden ? 0 : $('ask').getBoundingClientRect().bottom - sky.getBoundingClientRect().top + 40;
  sky.style.setProperty('--least', `${Math.ceil(Math.max(sea + water(sea * 0.19), asked))}px`);
  return edge;
}

function measure() {
  view.wide = $('sky').clientWidth;
  const edge = under();
  view.high = $('sky').clientHeight;
  view.dots = Math.min(2, devicePixelRatio || 1);
  view.sea = Math.round(view.high - water(view.high * 0.16));
  view.top = view.goal = Math.round(Math.max(view.high * (view.wide < 640 ? 0.56 : 0.5), edge));
  for (const canvas of [$('back'), $('front')]) {
    canvas.width = Math.round(view.wide * view.dots);
    canvas.height = Math.round(view.high * view.dots);
  }
  written.clear();
  paint();
  flush();
}

/** What is said has become longer or shorter: the chart makes room, and stays there. */
function yields() {
  view.goal = Math.max(view.goal, Math.round(under()));
  paint();
  redraw();
}

// ---------------------------------------------------------------- the sky and the sea

/** Chance that is the same every time, so that stars stay where they are. */
function dice(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

let perStar = 0;
let glints = [];

function paint() {
  const { wide, high, sea, dots } = view;
  if (!wide) return;
  fresh = false;
  back.setTransform(dots, 0, 0, dots, 0, 0);

  // A small picture of the colours, drawn large: with a little noise in it, so that no bands show.
  const [columns, rows] = [200, 120];
  const small = new OffscreenCanvas(columns, rows);
  const pen = small.getContext('2d');
  const picture = pen.createImageData(columns, rows);
  const roll = dice(7);
  const length = cast.length || 43200;
  for (let column = 0; column < columns; column++) {
    const [over, horizon] = skies((column / (columns - 1)) * length);
    for (let row = 0; row < rows; row++) {
      const down = ((row + 0.5) / rows) * high;
      const at = (row * columns + column) * 4;
      const under = (down - sea) / (high - sea);
      const part = down < sea ? low((sea - down) / sea) : 0.5 * Math.exp(-3 * under);
      const deep = down < sea ? over : [8, 13, 36];
      for (let i = 0; i < 3; i++) picture.data[at + i] = mix(deep[i], horizon[i], part) + roll() * 1.6 - 0.3;
      picture.data[at + 3] = 255;
    }
  }
  pen.putImageData(picture, 0, 0);
  back.imageSmoothingEnabled = true;
  back.imageSmoothingQuality = 'high';
  back.drawImage(small, 0, 0, wide, high);
  grain(roll);

  // Further down the water is one with the page under it.
  const deep = back.createLinearGradient(0, mix(sea, high, 0.35), 0, high);
  deep.addColorStop(0, 'rgb(8 13 36 / 0)');
  deep.addColorStop(1, 'rgb(8 13 36)');
  back.fillStyle = deep;
  back.fillRect(0, sea, wide, high - sea);

  const words = worded();
  legible(words);
  stars(words);
  // The water's own light: short strokes, closer together towards the horizon.
  const drop = dice(11);
  glints = [];
  for (let n = 0; n < wide / 5; n++) {
    const far = drop() ** 2.2;
    const across = drop() * wide;
    const [, horizon] = skies((across / wide) * length);
    const one = { x: across, y: sea + 2 + far * (high - sea - 6), long: mix(8, 46, far) * (0.5 + drop()), colour: horizon.map((c) => Math.min(255, c * 1.25 + 26)), alpha: mix(0.3, 0.02, far), pace: 0.25 + drop() * 0.6, turn: drop() * 6.3 };
    glints.push(one);
  }
  back.fillStyle = 'rgb(255 255 255 / .12)';
  back.fillRect(0, sea, wide, 1);
}

/** Grain as film has it: it hides the steps between one dark blue and the next. */
function grain(roll) {
  const tile = new OffscreenCanvas(128, 128);
  const pen = tile.getContext('2d');
  const picture = pen.createImageData(128, 128);
  for (let at = 0; at < picture.data.length; at += 4) {
    picture.data.fill(roll() * 255, at, at + 3);
    picture.data[at + 3] = 9;
  }
  pen.putImageData(picture, 0, 0);
  back.fillStyle = back.createPattern(tile, 'repeat');
  back.fillRect(0, 0, view.wide, view.high);
}

/** What the chart has written into the sky, and where: from left, top to right, bottom. */
const written = new Map();
let fresh = false;

/** Where words stand in the sky, from left, top to right, bottom, and how far right and down what is said reaches. */
function worded() {
  const range = document.createRange();
  const { top: above } = $('sky').getBoundingClientRect();
  const lines = (part) => {
    range.selectNodeContents(part);
    return [...range.getClientRects()].map(({ left, top, right, bottom }) => [left - 6, top - above, right + 6, bottom - above]);
  };
  const said = [...$('says').children].filter((part) => !part.hidden && part.textContent).flatMap(lines);
  // Its lines grow and shrink as it goes on: each is taken to be as long as the longest.
  const right = Math.max(0, ...said.map((line) => line[2])) + 20;
  const places = [...said.map(([left, top, , bottom]) => [left, top, right, bottom]), ...lines(document.querySelector('header')), ...lines($('ask')), ...written.values()];
  return { places, right, down: Math.max(0, ...said.map((line) => line[3])) };
}

/** What is said in small stands out by day as well. */
function legible({ right, down }) {
  const bar = document.querySelector('header').offsetHeight;
  const light = Math.max(...[0, right / 2, right].map((across) => behind(across, down)), behind(view.wide, bar));
  document.documentElement.style.setProperty('--said', `color-mix(in srgb, #fbfaf6 ${Math.round(clamp((light - 0.26) * 10, 0, 1) * 100)}%, var(--pale))`);
}

function stars({ places, down }) {
  const all = cast.expected.reduce((sum, some) => sum + some, 0);
  perStar = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 5000, 20000].find((each) => all / each <= view.wide / 2) ?? 100000;
  const roll = dice(cast.hour + 3);
  const slot = view.wide / Math.max(1, cast.expected.length);
  const hides = (across, up) => places.some(([left, top, right, bottom]) => across > left && across < right && up > top && up < bottom);
  const star = (across, up, size, alpha, other) => {
    // Behind a letter it would be read as part of it. Its hour says something, its height does not.
    for (let step = 1; step < 6 && hides(across, up); step++) up = mix(down + 12, view.sea * 0.94, (other * step * 1.618) % 1);
    const height = (view.sea - up) / view.sea;
    back.globalAlpha = alpha * clamp(1 - behind(across, up) * 2.6, 0, 1) * clamp(height * 5, 0.15, 1);
    back.beginPath();
    back.arc(across, up, size, 0, 7);
    back.fill();
  };
  back.fillStyle = '#fdf6e6';
  // Before anything is known of visitors, a sky all the same.
  const plain = cast.expected.length ? 0 : view.wide / 5;
  for (let n = 0; n < plain; n++) star(roll() * view.wide, (1 - roll() ** 1.3) * view.sea * 0.92, 0.4 + roll() ** 5 * 1.3, 0.25 + roll() * 0.6, roll());
  let owed = 0;
  cast.expected.forEach((some, at) => {
    for (owed += some / perStar; owed >= 1; owed--) star((at + roll()) * slot, (1 - roll() ** 1.25) * view.sea * 0.94, 0.45 + roll() ** 6 * 1.5, 0.35 + roll() * 0.65, roll());
  });
  back.globalAlpha = 1;
}

// ---------------------------------------------------------------- the nights

let picked = null; // a night that was clicked, or chosen in the table
let near = null; // where the pointer is
let rings = [];
let sweep = null; // the whole night shown in a few seconds

/** What a night had left after so many seconds. */
function leftAt(one, after) {
  const { points } = one;
  if (!points.length || after < points[0][0]) return points[0]?.[view.measure] ?? null;
  let [from, to] = [0, points.length - 1];
  while (from < to) {
    const middle = (from + to + 1) >> 1;
    if (points[middle][0] <= after) from = middle;
    else to = middle - 1;
  }
  const [a, b] = [points[from], points[from + 1]];
  return b ? mix(a[view.measure], b[view.measure], (after - a[0]) / (b[0] - a[0] || 1)) : a[view.measure];
}

const fell = (one) => one.end === 'down' && one.at !== null && one.shown >= one.at;

/** The colour a line has in front of the sky: moonlight at night, a silhouette against the day. */
function lines(rgb, dark, alpha) {
  const colour = front.createLinearGradient(0, 0, view.wide, 0);
  for (let stop = 0; stop <= 24; stop++) {
    const day = clamp((behind((stop / 24) * view.wide, view.sea * 0.76) - 0.2) * 5, 0, 1);
    colour.addColorStop(stop / 24, `rgb(${rgb.map((c, i) => Math.round(mix(c, dark[i], day))).join(' ')} / ${mix(alpha, Math.min(1, alpha * 1.25), day)})`);
  }
  return colour;
}

function trace(one, until) {
  const { points } = one;
  front.beginPath();
  front.moveTo(x(points[0][0]), y(points[0][view.measure]));
  for (let at = 1; at < points.length && points[at][0] <= until; at++) front.lineTo(x(points[at][0]), y(points[at][view.measure]));
  const last = leftAt(one, until);
  front.lineTo(x(until), y(last));
  return last;
}

const glow = (() => {
  const made = {};
  return (rgb) => (made[rgb] ??= (() => {
    const spot = new OffscreenCanvas(64, 64);
    const pen = spot.getContext('2d');
    const light = pen.createRadialGradient(32, 32, 0, 32, 32, 32);
    light.addColorStop(0, `rgb(${rgb} / .9)`);
    light.addColorStop(0.12, `rgb(${rgb} / .5)`);
    light.addColorStop(0.4, `rgb(${rgb} / .12)`);
    light.addColorStop(1, `rgb(${rgb} / 0)`);
    pen.fillStyle = light;
    pen.fillRect(0, 0, 64, 64);
    return spot;
  })());
})();

function spot(rgb, across, up, size) {
  front.drawImage(glow(rgb), across - size, up - size, size * 2, size * 2);
}

function label(words, across, up, { size = 12, bold = false, align = 'left', rgb = '216 223 246', alpha = 1 } = {}) {
  const colour = ink(rgb, across, up);
  front.font = `${bold ? 700 : 400} ${size}px B612, "Segoe UI", sans-serif`;
  front.textAlign = align;
  front.fillStyle = `rgb(${colour})`;
  front.globalAlpha = colour === rgb ? alpha : Math.max(alpha, 0.9);
  front.fillText(words, across, up);
  front.globalAlpha = 1;
  if (up > view.sea) return;
  const place = [across - 6, up - size - 2, across + front.measureText(words).width + 6, up + 6].map(Math.round);
  if (String(written.get(words)) !== String(place)) {
    written.set(words, place);
    fresh = true;
  }
}

function draw(now) {
  const { wide, high, sea, dots } = view;
  front.setTransform(dots, 0, 0, dots, 0, 0);
  front.clearRect(0, 0, wide, high);
  front.lineCap = front.lineJoin = 'round';

  for (const one of glints) {
    const drift = calm.matches ? 0 : Math.sin(now * 0.0004 * one.pace + one.turn);
    front.fillStyle = `rgb(${one.colour.map(Math.round).join(' ')} / ${one.alpha * (0.65 + 0.35 * drift)})`;
    front.fillRect(one.x + drift * 7 - one.long / 2, one.y, one.long, 1);
  }
  if (!cast.length) return;

  scale();
  const chosen = picked ?? near?.night ?? null;
  const quiet = chosen === null ? 1 : 0.28;
  const ways = { up: lines([190, 205, 255], [16, 25, 66], 0.62 * quiet), stumbled: lines([242, 193, 78], [120, 72, 0], 0.8 * quiet) };
  const seen = cast.nights.filter((one) => one.points.length && one.shown > 0);
  for (const one of seen) if (one.n !== chosen && one.end !== 'down') thread(one, ways[one.end] ?? ways.up, 1.35);
  for (const one of seen) if (one.n !== chosen && one.end === 'down') thread(one, ember(one, quiet), 1.45);
  gate(quiet);
  for (const one of seen) if (one.n === chosen) thread(one, one.end === 'down' ? ember(one, 1.3) : lines(one.end === 'stumbled' ? [255, 214, 110] : [240, 244, 255], [6, 12, 40], 1), 2.4);

  rings = rings.filter((ring) => now - ring.born < 2600);
  for (const ring of rings) {
    for (const late of [0, 380]) {
      const t = (now - ring.born - late) / 2200;
      if (t <= 0 || t >= 1) continue;
      const size = 5 + 52 * (1 - (1 - t) ** 2.4);
      front.strokeStyle = `rgb(255 176 130 / ${0.55 * (1 - t) ** 1.6})`;
      front.lineWidth = 1.2;
      front.beginPath();
      front.ellipse(ring.x, sea + 3, size, size * 0.17, 0, 0, 7);
      front.stroke();
    }
  }
  ends(quiet);
  if (sweep) hand(sweep.at);
  else if (near) hand(near.after);
}

function ember(one, strong) {
  const to = x(one.at ?? cast.length);
  const colour = front.createLinearGradient(to - view.wide * 0.6, 0, to, 0);
  const alpha = (part) => Math.min(1, part * strong);
  colour.addColorStop(0, `rgb(255 150 105 / ${alpha(0.42)})`);
  colour.addColorStop(0.85, `rgb(255 131 80 / ${alpha(0.8)})`);
  colour.addColorStop(1, `rgb(255 104 56 / ${alpha(1)})`);
  return colour;
}

function thread(one, colour, thick) {
  const until = one.end === 'down' && one.at !== null ? Math.min(one.shown, one.at) : one.shown;
  front.strokeStyle = colour;
  front.lineWidth = thick;
  const last = trace(one, until);
  // Whatever it had left: once it is down it is in the water.
  if (fell(one)) front.lineTo(x(one.at), view.sea);
  front.stroke();
  if (fell(one)) spot('255 122 69', x(one.at), view.sea, 11);
  else if (one.shown < cast.length - 1) spot(one.end === 'down' && sweep === null ? '255 150 105' : '214 224 255', x(until), y(last), 13);
}

/** What was left when the night began. */
const beginning = () => cast.nights.find((one) => one.points.length)?.points[0][view.measure];

/** Lines of how much is left, and what it was at the beginning. */
function scale() {
  const step = [10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000, 10000, 20000, 50000, 100000].find((each) => view.most / each <= 5.5) ?? view.most;
  const begin = beginning();
  const side = parseFloat(getComputedStyle(document.documentElement).fontSize) * (view.wide < 640 ? 1.25 : 1.6);
  for (let left = step; left < view.most; left += step) {
    front.fillStyle = 'rgb(200 212 255 / .085)';
    front.fillRect(0, Math.round(y(left)), view.wide, 1);
    if (begin === undefined || Math.abs(y(left) - y(begin)) > 28) label(`${count.format(left)}${left + step >= view.most ? ` ${view.unit} left` : ''}`, side, y(left) - 6, { size: 11, alpha: 0.72 });
  }
  if (begin !== undefined) label(`${count.format(begin)} ${view.unit} left now`, side, y(begin) - 11, { size: 12, bold: true });

  const hours = Math.max(1, Math.ceil((70 * cast.length) / 3600 / view.wide));
  const every = [1, 2, 3, 4, 6, 12, 24].find((each) => each >= hours) ?? 24;
  const start = cast.hour + cast.zone;
  for (let at = Math.ceil(start / 3600) * 3600; at < start + cast.length; at += 3600) {
    const across = x(at - start);
    front.fillStyle = 'rgb(226 232 255 / .5)';
    front.fillRect(Math.round(across), view.sea, 1, 5);
    if ((at / 3600) % every === 0 && across > 24 && across < view.wide - 24) label(clock(at - start), across, view.sea + 20, { size: 11.5, align: 'center', alpha: hidden(across) ? 0.12 : 0.85 });
  }
}

/** Where the clock's hand says the hour, the scale does not. */
const hidden = (across) => {
  const at = sweep ? x(sweep.at) : near ? x(near.after) : null;
  return at !== null && Math.abs(at - across) < 44;
};

/** The amount that tells, a minute before, who goes down. */
function gate(quiet) {
  const { tipping } = cast;
  if (!tipping || (sweep && sweep.at < tipping.at)) return;
  const across = x(tipping.at);
  let above = y(tipping.needs);
  for (const one of cast.nights) if (one.points.length) above = Math.min(above, y(leftAt(one, tipping.at - cast.length / 40)), y(leftAt(one, tipping.at)));
  above -= 26;
  const colour = ink('243 238 226', across, y(tipping.needs));
  front.globalAlpha = quiet < 1 ? 0.4 : 1;
  front.fillStyle = `rgb(${colour} / .3)`;
  front.fillRect(Math.round(across), above, 1, view.sea - above);
  front.fillStyle = `rgb(${colour})`;
  front.fillRect(Math.round(across) - 0.5, y(tipping.needs), 2, view.sea - y(tipping.needs));
  front.fillRect(Math.round(across) - 7, y(tipping.needs) - 0.5, 15, 2);
  front.globalAlpha = 1;
  const [down, of] = tipping.below;
  const less = down === of ? 'With less, it goes down.' : `With less, it goes down in ${down} of ${of} nights.`;
  front.font = '400 12px B612, "Segoe UI", sans-serif';
  const from = Math.max(8, Math.min(across, view.wide - front.measureText(less).width - 12));
  const alpha = quiet < 1 ? 0.5 : 1;
  label(`${count.format(tipping.needs)} ${view.unit} at ${clock(tipping.at)}`, from, above - 24, { alpha, bold: true, size: 13, rgb: '243 238 226' });
  label(less, from, above - 8, { alpha });
}

/** How many end where. */
function ends(quiet) {
  const alpha = quiet < 1 ? 0.5 : 1;
  const down = cast.nights.filter(fell);
  let taken = 0;
  if (down.length) {
    // Those that go down within a few minutes of each other are one group.
    const groups = [];
    for (const one of [...down].sort((a, b) => a.at - b.at)) {
      const last = groups.at(-1);
      if (last && x(one.at) - x(last.to) < 70) Object.assign(last, { to: one.at, many: last.many + 1 });
      else groups.push({ from: one.at, to: one.at, many: 1 });
    }
    const room = groups.length * 150 < view.wide;
    for (const group of groups) {
      const across = clamp((x(group.from) + x(group.to)) / 2, 76, view.wide - 76);
      const when = clock(group.from) === clock(group.to) ? clock(group.from) : `${clock(group.from)} to ${clock(group.to)}`;
      label(room ? `${group.many} ${group.many === 1 ? 'goes' : 'go'} down` : String(group.many), across, view.sea + 43, { align: 'center', bold: true, size: 13, rgb: '255 160 120', alpha });
      if (room) label(when, across, view.sea + 59, { align: 'center', size: 11.5, alpha: 0.85 * alpha });
      taken = Math.max(taken, across + 60);
    }
  }
  const up = cast.nights.filter((one) => one.end && one.end !== 'down' && one.end !== 'lost' && one.shown >= cast.length - 60);
  // Where many go down just before the morning, theirs is what has to be read.
  if (up.length && taken < view.wide - 200) {
    const [one, more] = morning() ? ['reaches the morning', 'reach the morning'] : ['stays up', 'stay up'];
    label(`${up.length} ${up.length === 1 ? one : more}`, view.wide - 16, view.sea + 43, { align: 'right', bold: true, size: 13, rgb: '243 238 226', alpha });
    label(clock(cast.length), view.wide - 16, view.sea + 59, { align: 'right', size: 11.5, alpha: 0.85 * alpha });
  }
}

/** The hand of the clock: an hour, all the way down. */
function hand(after) {
  const across = x(after);
  const colour = front.createLinearGradient(0, view.top - 40, 0, view.sea);
  const rgb = ink('243 238 226', across, view.sea * 0.85);
  colour.addColorStop(0, `rgb(${rgb} / 0)`);
  colour.addColorStop(1, `rgb(${rgb} / .55)`);
  front.fillStyle = colour;
  front.fillRect(Math.round(across), view.top - 40, 1, view.sea - view.top + 40);
  label(clock(after), clamp(across, 26, view.wide - 26), view.sea + 20, { size: 13, bold: true, align: 'center', rgb: '243 238 226' });
}

// ---------------------------------------------------------------- time goes on

let last = 0;
let asleep = false;

function tick(now) {
  requestAnimationFrame(tick);
  const passed = Math.min(100, now - last);
  // When nothing moves but the water, a few pictures a second are enough.
  const moving = page.mode === 'live' || sweep || rings.length || view.top !== view.goal;
  if (asleep || (!moving && !stale && passed < (calm.matches ? 400 : 66))) return;
  last = now;
  stale = false;
  if (view.top !== view.goal) view.top = calm.matches || view.goal - view.top < 0.5 ? view.goal : mix(view.top, view.goal, 1 - Math.exp(-passed / 160));
  if (sweep) sweeps(passed);
  else if (page.mode === 'live') {
    for (const one of cast.nights) {
      const to = one.end ? (one.end === 'down' ? one.at : cast.length) : one.known;
      one.shown += (to - one.shown) * (1 - Math.exp(-passed / 220));
      if (to - one.shown < 1) one.shown = to;
    }
  }
  for (const one of cast.nights) {
    if (!one.splashed && fell(one)) {
      one.splashed = true;
      if (!calm.matches && rings.length < 60) rings.push({ x: x(one.at), born: now + (sweep ? 0 : Math.random() * 200) });
    }
  }
  draw(now);
  // Something new was written: the stars make room for it, once it stands still.
  if (fresh && view.top === view.goal) paint();
}

let stale = true;
const redraw = () => (stale = true);

/** Shows the whole night in a few seconds, slower where it goes wrong. */
function sweeps(passed) {
  const middle = cast.full?.when?.middle;
  const close = middle === undefined ? 1 : clamp(Math.abs(sweep.at - middle) / (cast.length * 0.06), 0.07, 1);
  sweep.at = Math.min(cast.length, sweep.at + (passed / 5200) * cast.length * close * (sweep.at > (middle ?? 0) ? 1.7 : 1));
  for (const one of cast.nights) one.shown = sweep.at;
  const over = cast.nights.filter((one) => one.end !== 'lost');
  const down = over.filter(fell).length;
  chance(down / Math.max(1, over.length));
  $('sure').textContent = `${clock(sweep.at)}. ${many(over.length - down, 'copy', 'copies')} up${down ? `, ${down} down` : ''}.`;
  if (sweep.at >= cast.length) {
    sweep = null;
    conclude();
  }
}

// ---------------------------------------------------------------- words on the page

function chance(part) {
  const box = $('chance');
  const words = `${Math.round(part * 100)}`;
  if (box.dataset.said === words) return;
  box.dataset.said = words;
  box.replaceChildren(words, Object.assign(document.createElement('small'), { textContent: '%' }));
  box.hidden = false;
  flush();
}

/** The big number begins where the lines under it do, by the ink of its first digit. */
function flush() {
  const box = $('chance');
  if (box.hidden) return;
  const { fontWeight, fontSize, fontFamily } = getComputedStyle(box);
  front.save();
  front.font = `${fontWeight} ${fontSize} ${fontFamily}`;
  front.textAlign = 'left';
  box.style.marginLeft = `${front.measureText(box.textContent[0]).actualBoundingBoxLeft}px`;
  front.restore();
}

function conclude() {
  const { full, words } = cast;
  chance(full.odds.of ? full.odds.down / full.odds.of : 0);
  $('headline').textContent = tight(words.headline);
  $('sure').textContent = tight(words.sure);
  $('heard').textContent = `${$('chance').textContent} ${words.headline} ${words.sure}`;
  whose();
}

const element = (kind, words, more = {}) => {
  const made = document.createElement(kind);
  if (words !== undefined && words !== null) made.textContent = words;
  for (const [name, value] of Object.entries(more)) name in made ? (made[name] = value) : made.setAttribute(name, value);
  return made;
};

const row = (cells, kind = 'td') => {
  const made = element('tr');
  for (const cell of cells) made.append(Array.isArray(cell) ? element(kind, cell[0], { className: 'n' }) : cell instanceof Node ? cell : element(kind, cell));
  return made;
};

function whose() {
  const until = cast.length ? `, ${clock(0)} to ${clock(cast.length)}` : '';
  const date = cast.hour ? `, ${day(cast.hour + cast.zone, { weekday: 'long', day: 'numeric', month: 'long' })}` : '';
  $('whose').replaceChildren(...(cast.about ? [cast.about.name, element('span', date), until] : []));
  document.title = page.mode === 'done' && cast.full ? `${$('chance').textContent} ${cast.about.name} · Nightcast` : cast.about ? `${cast.about.name} · Nightcast` : 'Nightcast';
}

/** What only some forecasts have is explained once this one has it. */
function legend() {
  $('key-stumbles').hidden = !cast.nights.some((one) => one.end === 'stumbled');
}

function show(mode) {
  page.mode = mode;
  $('ask').hidden = mode !== 'ask';
  $('says').hidden = mode === 'ask';
  $('below').hidden = mode !== 'done' && !(mode === 'ask' && page.forecasts.length);
  const { full } = cast;
  const goes = cast.id && cast.id === page.following;
  const said = { why: true, help: full?.remedies.length || (goes && page.trying.size), trust: full?.rehearsal || (goes && page.checking), nights: true, took: true };
  for (const [id, some] of Object.entries(said)) $(id).hidden = mode !== 'done' || !some;
  $('why').style.gridColumn = $('help').hidden ? '1 / -1' : '';
  $('key').hidden = mode === 'ask' || !cast.length;
  legend();
  $('stop').hidden = !goes || !page.knows;
  $('watch').hidden = mode !== 'done' || goes || !page.public || !(full?.kept || full?.again);
  $('again').hidden = mode !== 'done' || page.busy || !page.machines.some((machine) => machine.about.id === cast.about?.id && machine.runs);
  whose();
  redraw();
}

/** Everything under the water: what a forecast says beyond its first sentence. */
function tell() {
  const { full, words } = cast;
  $('why-words').textContent = tight(words.why ?? 'Nothing it needs ran out in any of these nights.');
  for (const id of ['end', 'tipping', 'waits']) {
    $(id).textContent = tight(words[id] ?? '');
    $(id).hidden = !words[id];
  }
  then();
  $('missed').textContent = tight(words.missed ?? '');
  $('missed').hidden = !words.missed && !full.again;
  if (full.again) {
    const whole = element('button', 'The whole forecast', { type: 'button', className: 'link' });
    whole.onclick = () => open(full.again.of);
    $('missed').replaceChildren('These nights were lived once more, for whoever wanted to see it. What helps, and whether to believe it, is in the whole forecast. ', whole);
  }
  $('kernel').hidden = !words.last;
  $('kernel').textContent = words.last ?? '';

  helps();
  trusts();

  const head = element('thead');
  head.append(row(['Night', 'It', 'At', 'As on', ['Visitors'], [`Least left, ${view.unit}`], ['Longest wait']], 'th'));
  const body = element('tbody');
  for (const one of full.nights) {
    const least = one.left.reduce((least, point) => Math.min(least, point[view.measure]), Infinity);
    const ends = { dawn: 'stays up', down: 'goes down', stumbled: `falls, back in ${Math.max(1, Math.round((one.back ?? one.at) - one.at))} s`, lost: 'was lost' }[one.end];
    const end = element('td');
    end.append(element('span', ends, { className: 'end' }));
    const line = row([one.n + 1, end, one.at === null ? '' : clock(one.at), like(one), [count.format(one.visits)], [least === Infinity ? '' : count.format(least)], [one.longest < 1000 ? `${one.longest} ms` : `${(one.longest / 1000).toFixed(1)} s`]]);
    Object.assign(line, { className: one.end, tabIndex: 0 });
    line.dataset.n = one.n;
    body.append(line);
  }
  $('nights-table').replaceChildren(head, body);

  const { cost } = full;
  const facts = [
    [`${count.format(Math.round(cost.hours))} h`, 'of the server’s life, lived in its copies'],
    [span(cost.took), 'on our own clock, all of it'],
    [count.format(cost.requests), 'visitors who came to the copies'],
    [count.format(cost.leaps), 'leaps over time in which nothing ran'],
    [cost.captured_ms < 1000 ? `${Math.round(cost.captured_ms)} ms` : `${(cost.captured_ms / 1000).toFixed(1)} s`, 'to capture the server, once'],
    [`${count.format(Math.round(cost.copied_ms))} ms`, `for ${full.nights.length} running copies`],
  ];
  $('cost').replaceChildren(...facts.map(([figure, what]) => {
    const pair = element('div');
    pair.append(element('dt', what), element('dd', figure));
    return pair;
  }));
}

/** What becomes of it after it went down, and in how many nights that is still open. */
function then() {
  const { full, words } = cast;
  if (!full) return;
  const open = cast.id === page.following ? page.after - full.nights.filter((one) => one.then).length : 0;
  const said = [words.then];
  if (open > 0) said.push(`${open} ${words.then ? 'more' : 'of these nights'} ${open === 1 ? 'is' : 'are'} being lived on, to see whether it gets up again.`);
  $('then').textContent = tight(said.filter(Boolean).join(' '));
  $('then').hidden = !$('then').textContent;
}

/** What was tried, the best of it first, and what is being tried. */
function helps() {
  const { full, words } = cast;
  if (!full) return;
  const went = (one) => full.nights[one.n]?.end !== 'dawn';
  const bars = (tried) => {
    const nights = [...tried].sort((a, b) => went(b) - went(a) || a.n - b.n);
    const wrong = nights.filter(went).length;
    const still = nights.filter((one) => one.end && one.end !== 'dawn').length;
    const box = element('div', undefined, { className: 'bars', role: 'img', 'aria-label': `As it is, ${wrong} of these ${nights.length} nights go wrong. With this, ${still} so far.` });
    for (const one of nights) box.append(element('i', undefined, { className: `${went(one) ? 'was-down' : ''} ${one.end ? (one.end !== 'dawn' ? 'is-down' : '') : 'is-open'}` }));
    return box;
  };
  // A command is shown as one is typed.
  const named = (what) => element('p', what.replace(/^`(.*)`$/, '$1'), { className: what.startsWith('`') ? 'what typed' : 'what' });
  const made = full.remedies.map((remedy, at) => [remedy, words.remedies[at]]).sort(([a], [b]) => a.chance - b.chance).map(([remedy, what]) => {
    const { after, before, nights } = remedy;
    const how = `${after} of ${nights.length} go wrong${after < before ? `, not ${before}` : after > before ? `, and only ${before} without it` : ' all the same'}`;
    const item = element('li');
    item.append(named(what), element('p', `${Math.round(remedy.chance * 100)}%`, { className: 'then' }), bars(nights), element('p', how, { className: 'how' }));
    // Nobody is offered what does not help, or what is done.
    if (remedy.done) item.append(element('p', `Done at ${clock(remedy.done - full.hour)}`, { className: 'done' }));
    else if (after < before) item.append(doing(remedy));
    return item;
  });
  const trying = cast.id !== page.following ? [] : [...page.trying.values()].map(({ what, nights }) => {
    const item = element('li', undefined, { className: 'trying' });
    item.append(named(what), bars(nights), element('p', `being tried: ${nights.filter((one) => one.end).length} of ${nights.length} nights are lived`, { className: 'how' }));
    return item;
  });
  const vain = made.length && !trying.length && full.remedies.every((remedy) => remedy.after >= remedy.before);
  $('help').firstElementChild.textContent = vain ? 'What does not help' : 'What helps';
  $('remedies').replaceChildren(...made, ...trying);
}

/** What the copy did that lived what the real server lived. */
function trusts() {
  const { full, words } = cast;
  const check = full?.rehearsal;
  $('trust-table').hidden = !check;
  if (!check) {
    $('trust-words').textContent = `A copy is living what ${cast.about?.name} has lived since it was captured, to see whether it does the same.`;
    return;
  }
  $('trust-words').textContent = tight(words.checked);
  const size = (mb) => (mb > 4096 ? `${(mb / 1024).toFixed(1)} GB` : `${count.format(mb)} MB`);
  const head = element('thead');
  head.append(row(['', 'The real one', 'Its copy'], 'th'));
  const body = element('tbody');
  body.append(
    row([`Visitors in ${span(check.span)}`, count.format(check.visits), `${count.format(check.same)} answered alike`]),
    row(['Memory left at the end', size(check.memory[0]), size(check.memory[1])]),
    row(['Disk left at the end', size(check.disk[0]), size(check.disk[1])]),
  );
  $('trust-table').replaceChildren(head, body);
}

const buttons = new Map();

/** A remedy can be done to the real server from here, by whoever has the key, who is asked twice. */
function doing(remedy) {
  if (!page.knows) return element('span');
  // The list is made anew while other remedies are tried: the button stays the one it was, with what it is at.
  const [id, { number }] = [cast.id, remedy];
  if (buttons.has(`${id} ${number}`)) return buttons.get(`${id} ${number}`);
  const button = element('button', 'Do it', { className: 'quiet do', type: 'button' });
  buttons.set(`${id} ${number}`, button);
  let sure = 0;
  button.onclick = async () => {
    if (!sure) {
      button.textContent = `To the real ${cast.about.name}? Yes, do it`;
      sure = setTimeout(() => { sure = 0; button.textContent = 'Do it'; }, 6000);
      return;
    }
    clearTimeout(sure);
    button.disabled = true;
    button.textContent = 'Doing it';
    const { why } = await ask(`/api/forecasts/${id}/apply`, { remedy: number });
    if (!why) {
      const now = cast.id === id ? cast.full?.remedies.find((one) => one.number === number) : null;
      if (now) now.done = Math.floor(Date.now() / 1000);
      if (now) helps();
      return;
    }
    button.textContent = `Not done: ${why}`;
    button.disabled = false;
    sure = 0;
  };
  return button;
}

function earlier() {
  $('earlier').hidden = !page.forecasts.length;
  $('list').replaceChildren(...page.forecasts.slice(0, 60).map((one) => {
    const item = element('li');
    const button = element('button', undefined, { type: 'button' });
    const when = day(one.hour + one.zone, { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
    button.append(element('b', `${one.odds.of ? Math.round((100 * one.odds.down) / one.odds.of) : 0}%`), element('span', one.name), element('small', `${when}, ${one.odds.down} of ${one.odds.of} nights`));
    button.onclick = () => open(one.id);
    item.append(button);
    return item;
  }));
}

// ---------------------------------------------------------------- picking a night

function pick(n) {
  picked = picked === n ? null : n;
  for (const line of $('nights-table').querySelectorAll('tbody tr')) line.setAttribute('aria-selected', String(Number(line.dataset.n) === picked));
  const one = picked === null ? null : cast.nights.find((one) => one.n === picked);
  const walk = page.mode === 'done' && one?.end === 'down' && cast.full?.kept;
  $('walk').hidden = !walk;
  if (walk) $('walk').firstElementChild.textContent = `nightcast visit ${cast.id} ${one.n + 1}`;
  card(one, one ? Math.min(one.at ?? cast.length * 0.62, cast.length) : 0);
  redraw();
}

function card(one, after) {
  const box = $('card');
  if (!one && !near) {
    box.hidden = true;
    return;
  }
  const up = cast.nights.filter((other) => other.end !== 'lost' && other.points.length && !(other.end === 'down' && other.at <= after)).length;
  const all = cast.nights.filter((other) => other.end !== 'lost' && other.points.length).length;
  const words = [element('strong', one ? `Night ${one.n + 1}` : clock(after))];
  if (one) {
    const { told } = one;
    if (told) words.push(element('p', `As on ${like(told)}`), element('p', many(told.visits, 'visit')));
    const left = leftAt(one, after);
    if (left !== null && !(one.end === 'down' && after >= one.at)) words.push(element('p', `${count.format(Math.round(left))} ${view.unit} left at ${clock(after)}`));
    // While it is made there are no whole sentences yet.
    const ends = { down: () => `Goes down at ${clock(one.at)}`, stumbled: () => `Falls at ${clock(one.at)} and gets up again`, dawn: () => 'Stays up', lost: () => 'Was lost' }[one.end];
    words.push(element('p', `${cast.words?.nights[one.n] ?? ends?.() ?? `It is ${clock(one.shown)} in it`}.`, { className: 'ends' }));
  } else words.push(element('p', `${up} of ${all} are up`));
  box.replaceChildren(...words);
  box.hidden = false;
  const [wide, high] = [box.offsetWidth, box.offsetHeight];
  const across = x(after);
  const up2 = one ? y(leftAt(one, after) ?? 0) : near.y;
  box.style.left = `${clamp(across + (across > view.wide - wide - 40 ? -wide - 18 : 18), 10, view.wide - wide - 10)}px`;
  box.style.top = `${clamp(up2 - high - 18, 70, view.sea - high - 8)}px`;
}

function points(event) {
  if (!cast.length || page.mode === 'ask' || sweep) return;
  const box = $('front').getBoundingClientRect();
  const [across, up] = [event.clientX - box.left, event.clientY - box.top];
  if (up < view.top - 60) return leaves();
  const after = clamp(across / view.wide, 0, 1) * cast.length;
  let found = null;
  let best = 26;
  for (const one of cast.nights) {
    if (!one.points.length || one.shown < after || (one.end === 'down' && one.at < after - cast.length / 120)) continue;
    const away = Math.abs(y(leftAt(one, Math.min(after, one.at ?? after)) ?? 0) - up);
    if (away < best) [found, best] = [one.n, away];
  }
  near = { after, y: up, night: found };
  $('front').style.cursor = found === null ? '' : 'pointer';
  if (picked === null) card(found === null ? null : cast.nights.find((one) => one.n === found), after);
  redraw();
}

function leaves() {
  near = null;
  if (picked === null) $('card').hidden = true;
  redraw();
}

$('front').addEventListener('pointermove', points);
$('front').addEventListener('pointerleave', leaves);
$('front').addEventListener('click', (event) => {
  if (sweep) sweep.at = cast.length;
  points(event);
  if (near?.night !== null && near) pick(near.night);
  else if (picked !== null) pick(picked);
});
$('front').addEventListener('keydown', (event) => {
  const turn = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
  if (event.key === 'Escape' && picked !== null) pick(picked);
  if (!turn || !cast.nights.length) return;
  event.preventDefault();
  const at = picked === null ? (turn > 0 ? 0 : cast.nights.length - 1) : (picked + turn + cast.nights.length) % cast.nights.length;
  near = null;
  pick(at);
  $('heard').textContent = $('card').innerText;
});
$('nights-table').addEventListener('click', (event) => {
  const line = event.target.closest('tbody tr');
  if (line) pick(Number(line.dataset.n));
});
$('nights-table').addEventListener('keydown', (event) => {
  const line = event.target.closest('tbody tr');
  if (line && (event.key === 'Enter' || event.key === ' ')) {
    event.preventDefault();
    pick(Number(line.dataset.n));
  }
});
$('walk').lastElementChild.onclick = async (event) => {
  await navigator.clipboard.writeText($('walk').firstElementChild.textContent);
  event.target.textContent = 'Copied';
  setTimeout(() => (event.target.textContent = 'Copy'), 1500);
};

// ---------------------------------------------------------------- asking the server

async function ask(path, body) {
  try {
    const headers = { ...(page.key && { 'x-nightcast-key': page.key }), ...(body && { 'content-type': 'application/json' }) };
    const answer = await fetch(path, { method: body ? 'POST' : 'GET', headers, body: body && JSON.stringify(body) });
    const words = await answer.text();
    const said = words ? JSON.parse(words) : {};
    return answer.ok ? said : { why: said.why ?? `The server answered ${answer.status}.` };
  } catch {
    return { why: 'Nightcast cannot be reached.' };
  }
}

async function desk() {
  const said = await ask('/api/desk');
  if (said.why) return said.why;
  Object.assign(page, said);
  earlier();
  return null;
}

/** Counts what was asked to be shown: what comes late, when something else was asked for since, is not. */
let wants = 0;

/** From here on the page is about this, and nothing of what it was about is left on it. */
function turn(to) {
  wants++;
  cast = to;
  [picked, near, sweep, rings] = [null, null, null, []];
  written.clear();
  $('chance').hidden = $('card').hidden = $('walk').hidden = true;
  delete $('chance').dataset.said;
}

/** Shows a forecast that was made. */
async function open(id, how = 'sweep') {
  const mine = ++wants;
  const said = await ask(`/api/forecasts/${encodeURIComponent(id)}`);
  if (said.why) return said.why;
  if (mine !== wants) return null;
  const { forecast: full, words } = said;
  const before = cast;
  cast = { ...blank(), id: full.id, about: full.about, hour: full.hour, zone: full.zone, length: full.length, expected: full.basis.expected ?? [], odds: full.odds, tipping: full.tipping, words, full };
  cast.nights = full.nights.map((told) => {
    const one = night(told.n);
    Object.assign(one, { points: told.left, known: full.length, end: told.end, at: told.at, told });
    if (how === 'stay') Object.assign(one, { shown: told.end === 'down' ? told.at : full.length, splashed: before.nights.find((was) => was.n === told.n)?.splashed ?? true });
    return one;
  });
  const chosen = how === 'stay' && before.id === full.id ? picked : null;
  picked = near = null;
  $('card').hidden = $('walk').hidden = true;
  measured();
  tell();
  history.replaceState(null, '', `#${full.id}`);
  const plain = how === 'stay' || calm.matches;
  sweep = plain ? null : { at: 0 };
  if (plain) {
    for (const one of cast.nights) Object.assign(one, { shown: one.end === 'down' ? one.at : cast.length, splashed: true });
    conclude();
  } else {
    chance(0);
    $('headline').textContent = '';
    scrollTo({ top: 0, behavior: 'instant' });
  }
  show('done');
  // One that was just made has its chart on the page already, which makes room gently.
  star(how === 'stay' ? yields : measure);
  if (chosen !== null) pick(chosen);
  return null;
}

function star(draws = paint) {
  draws();
  $('key-star').hidden = !cast.expected.length;
  $('key-star').lastElementChild.textContent = perStar === 1 ? 'a visitor, at the hour they are expected' : `${count.format(perStar)} visitors, at the hour they are expected`;
}

function choose() {
  turn(blank());
  const list = page.machines.map(({ about, runs }, at) => {
    const label = element('label');
    const dot = element('input', undefined, { type: 'radio', name: 'machine', value: about.id, disabled: !runs });
    dot.checked = runs && page.machines.findIndex((machine) => machine.runs) === at;
    const size = `${about.cpus} ${about.cpus === 1 ? 'processor' : 'processors'}, ${about.memory >= 1024 ? `${about.memory / 1024} GB` : `${about.memory} MB`}`;
    label.append(dot, element('span', about.name), element('small', runs ? size : `${size}, not running`));
    return label;
  });
  $('machines').replaceChildren($('machines').firstElementChild, ...list);
  const any = page.machines.some((machine) => machine.runs);
  $('none').hidden = any;
  $('fix').hidden = !page.knows;
  $('none').textContent = page.knows ? 'No machine runs in this cluster.' : 'This page may look at forecasts, not ask for one. The link that nightcast serve prints may do both.';
  for (const part of [$('ask').querySelector('.go'), $('ask').querySelector('details')]) part.hidden = !any;
  history.replaceState(null, '', location.pathname);
  show('ask');
  paint();
}

$('ask').addEventListener('submit', async (event) => {
  event.preventDefault();
  const given = Object.fromEntries(new FormData(event.target));
  const button = $('ask').querySelector('.go');
  button.disabled = true;
  await begin({ machine: given.machine, nights: Number(given.nights) || 24, check: given.check || '/', ...(given.hours && { hours: Number(given.hours) }), logs: [given.log], tries: [given.try] });
  button.disabled = false;
});

async function begin(asked) {
  follow();
  const machine = page.machines.find((machine) => machine.about.id === asked.machine)?.about.name;
  page.asked = true;
  const { why } = await ask('/api/forecasts', { ...asked, machine: page.knows ? asked.machine : machine });
  $('wrong').hidden = !why;
  $('wrong').textContent = why ?? '';
  return why;
}

$('home').onclick = async () => {
  await desk();
  // Whoever looked at another one meanwhile hears the one that is being made from its beginning.
  if (page.busy && cast.id !== page.following) {
    news?.close();
    news = null;
  }
  follow();
  if (page.mode === 'live' || page.busy) return;
  // Whoever may only look is not asked whose night it is to be.
  if (page.knows || !page.forecasts.length) choose();
  else await open(page.forecasts[0].id);
};
/** The nights that are shown, lived by new copies, or whatever is being lived for somebody else. */
$('watch').onclick = async () => {
  $('watch').disabled = true;
  await desk();
  page.asked = true;
  if (page.busy) {
    news?.close();
    news = null;
    follow();
  } else {
    follow();
    const { why } = await ask(`/api/forecasts/${cast.full.again?.of ?? cast.id}/again`, {});
    if (why) $('sure').textContent = why;
    page.asked = !why;
  }
  $('watch').disabled = false;
};
$('stop').onclick = async () => {
  stopping(true);
  const { why } = await ask('/api/stop', {});
  if (why) stopping(false);
};

function stopping(does) {
  $('stop').disabled = does;
  $('stop').textContent = does ? 'Stopping' : 'Stop';
}
/** The same question again, of the server as it is now. */
$('again').onclick = async () => {
  if (!cast.full) {
    choose();
    return;
  }
  const { check = '/', hours, logs, tries } = cast.full.kept ?? {};
  const why = await begin({ machine: cast.about.id, nights: cast.nights.length, check, ...(hours && { hours }), ...(page.knows && { logs, tries }) });
  if (why) $('sure').textContent = why;
};

// ---------------------------------------------------------------- following one that is being made

const hears = {
  began({ id, about, nights }) {
    turn({ ...blank(), id, about, nights: Array.from({ length: nights }, (_, n) => night(n)) });
    // Until it stands no link leads to it, and none is to lead to the one before.
    history.replaceState(null, '', location.pathname);
    $('headline').textContent = `${nights} copies of ${about.name} are to live tonight before it does.`;
    $('sure').textContent = '';
    Object.assign(page, { busy: true, following: id, asked: false, trying: new Map(), checking: false, after: 0 });
    stopping(false);
    scrollTo({ top: 0 });
    show('live');
    paint();
  },
  doing({ what }) {
    cast.doing = what;
    so();
  },
  captured({ ms }) {
    cast.doing = `captured in ${ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`}, and left alone from here on`;
    so();
  },
  copied({ copies, of }) {
    cast.doing = `${copies} of ${of} copies are up`;
    so();
  },
  based({ basis }) {
    cast.expected = basis.expected ?? [];
  },
  dusk({ hour, zone, length }) {
    Object.assign(cast, { hour, zone, length, doing: '' });
    measured();
    show('live');
    star();
    so();
  },
  left({ n, at, memory, disk, files }) {
    const one = cast.nights[n];
    if (!one || one.end) return;
    const first = beginning() === undefined;
    one.points.push([at, memory, disk, files]);
    one.known = at;
    if (memory * 1.02 > view.most || cast.nights.every((other) => other.points.length < 3)) measured();
    if (first) paint();
  },
  ended({ night: told, odds }) {
    const one = cast.nights[told.n];
    if (!one) return;
    Object.assign(one, { told, end: told.end, at: told.at });
    if (told.left.length) one.points = told.left;
    measured();
    cast.odds = odds;
    if (odds.of) chance(odds.down / odds.of);
    legend();
    so();
  },
  /** It stands, and can be read, while the rest is found out. */
  async known() {
    if (cast.id === page.following) await open(cast.id, 'stay');
  },
  trying({ number, what, nights }) {
    page.trying.set(number, { what, nights: nights.map((n) => ({ n, end: null })) });
    more();
  },
  tried({ number, n, after }) {
    const one = page.trying.get(number)?.nights.find((one) => one.n === n);
    if (one) one.end = after;
    more();
  },
  remedy({ remedy }) {
    page.trying.delete(remedy.number);
  },
  rehearsing() {
    page.checking = true;
    more();
  },
  rehearsed() {
    page.checking = false;
  },
  after({ nights }) {
    page.after = nights;
    more();
  },
  async done({ forecast }) {
    const here = cast.id === forecast.id;
    Object.assign(page, { busy: false, following: null });
    await desk();
    if (here) await open(forecast.id, 'stay');
  },
  async failed({ why }) {
    const { following, asked } = page;
    const words = why === 'stopped' ? 'It was stopped before its nights were over.' : `${why[0].toUpperCase()}${why.slice(1)}.`;
    Object.assign(page, { busy: false, following: null, asked: false, trying: new Map(), checking: false, after: 0 });
    await desk();
    if (!following && asked) {
      // It did not even begin: that is said where it was asked for.
      const place = $(page.mode === 'ask' ? 'wrong' : 'sure');
      place.hidden = false;
      place.textContent = words;
    }
    if (!following || cast.id !== following) return;
    // One that stands goes on standing: only what else was to be found out is not.
    if (page.mode === 'done') {
      await open(cast.id, 'stay');
      return;
    }
    $('chance').hidden = true;
    delete $('chance').dataset.said;
    $('headline').textContent = 'There is no forecast.';
    $('sure').textContent = words;
    $('stop').hidden = true;
    $('again').hidden = false;
    page.mode = 'failed';
  },
};

/** What is only told of the forecast that is shown: nothing of it is to end up in another. */
const OF_IT = ['doing', 'captured', 'copied', 'based', 'dusk', 'left', 'ended'];

/** More of what is being found out about the forecast that is shown. */
function more() {
  if (page.mode !== 'done' || cast.id !== page.following) return;
  then();
  helps();
  trusts();
  show('done');
}

/** What is said while it goes on, until it stands. */
function so() {
  if (page.mode === 'done') return;
  const over = cast.nights.filter((one) => one.end).length;
  const lived = cast.nights.filter((one) => !one.end && one.points.length).length;
  if (over < cast.nights.length && cast.length) {
    $('headline').textContent = over ? `after ${over} of ${cast.nights.length} nights` : `${many(lived || cast.nights.length, 'copy', 'copies')} of ${cast.about.name} ${lived === 1 ? 'is' : 'are'} living tonight`;
    const ahead = cast.nights.filter((one) => !one.end && one.points.length).map((one) => one.known);
    $('sure').textContent = ahead.length ? `In the furthest it is ${clock(Math.max(...ahead))} by now.` : '';
  } else if (over) {
    $('headline').textContent = `after all ${cast.nights.length} nights`;
    $('sure').textContent = cast.doing ? `Now ${cast.doing}.` : '';
  } else $('sure').textContent = cast.doing ? `${cast.doing[0].toUpperCase()}${cast.doing.slice(1)}.` : '';
}

// How long nothing may be heard of the server, which says something every ten
// seconds, and how long nobody may look before it is not asked any more.
const SILENT = 25_000;
const AWAY = 600_000;
let news = null;
let heard = 0;
let left = 0;

function follow() {
  if (news) return;
  news = new EventSource('/api/live');
  heard = Date.now();
  // Whoever was cut off may have missed how it ended, and nobody tells that again.
  news.onopen = async () => {
    heard = Date.now();
    const id = page.following;
    if ((await desk()) || !id || page.busy || page.following !== id) return;
    if (page.forecasts.some((one) => one.id === id)) await hears.done({ forecast: { id } });
    else await hears.failed({ why: 'it ended while this page was cut off from it' });
  };
  news.onmessage = ({ data }) => {
    heard = Date.now();
    const event = JSON.parse(data);
    // Of a forecast whose beginning was not heard there is nothing to show, but
    // why the one that was asked for here has none.
    if (event.type !== 'began' && !page.following && !(event.type === 'failed' && page.asked)) return;
    // Whoever reads is not torn away from it because somebody else wants to see something.
    if (event.type === 'began' && !page.knows && !page.asked && page.mode === 'done') return;
    if (OF_IT.includes(event.type) && cast.id !== page.following) return;
    hears[event.type]?.(event);
    if (event.type === 'left' && page.mode === 'live') so();
  };
}

/** Sees to it that the page is told what goes on, for as long as somebody looks at it. */
function listens() {
  const now = Date.now();
  left = document.hidden ? left || now : 0;
  // Nobody looks and nothing goes on: then the server may go to sleep.
  const idle = left && now - left > AWAY && !page.busy;
  // A connection can die without a word: when a computer slept, or changed its network.
  if (idle || now - heard > SILENT) {
    news?.close();
    news = null;
  }
  if (!idle) follow();
}

// ---------------------------------------------------------------- beginning

async function start() {
  const said = location.hash.slice(1);
  const key = said.match(/(?:^|&)key=([0-9a-f]+)/)?.[1];
  if (key) {
    page.key = key;
    sessionStorage.setItem('nightcast-key', key);
    history.replaceState(null, '', location.pathname);
  }
  measure();
  requestAnimationFrame(tick);
  // The sky is a canvas, which asks for no font: it is drawn again once they are here.
  Promise.allSettled([...document.fonts].map((face) => face.load())).then(() => { measure(); redraw(); });
  setTimeout(() => { if (page.mode === 'empty') $('sure').textContent ||= 'One moment.'; }, 700);
  const why = await desk();
  if (why) {
    $('headline').textContent = 'There is nothing to show.';
    $('sure').textContent = why;
    return;
  }
  // A link to a forecast is about that one, also while another is being made:
  // the page turns to what is new when it is asked to.
  if (said && !key && !(await open(said))) return;
  follow();
  setInterval(listens, 5000);
  document.addEventListener('visibilitychange', listens);
  // Whoever was quicker than the page has what they asked for.
  if (page.busy || page.mode !== 'empty') return;
  if (!page.forecasts.length || (await open(page.forecasts[0].id))) choose();
}

const size = new ResizeObserver(() => { measure(); redraw(); });
for (const part of ['sky', 'key']) size.observe($(part));
// The chart and the stars make room for what is said and asked, as it grows.
const room = new ResizeObserver(yields);
for (const part of ['says', 'ask']) room.observe($(part));
new IntersectionObserver(([seen]) => { asleep = !seen.isIntersecting; }).observe($('sky'));
start();
