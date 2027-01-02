// The page of the screen. It shows what the program tells it and sends back clicks;
// it makes up nothing and stores nothing.
import { TEXT, duration } from './texts.js';
import { isInFront, onBeat } from './beat.js';
import { createEarth } from './earth.js';
import { createMap } from './map.js';
import { createSides } from './sides.js';

const $ = (id) => document.getElementById(id);
const body = document.body;
const host = window.chrome?.webview;
const ask = (message) => host?.postMessage(JSON.stringify(message));
const still = matchMedia('(prefers-reduced-motion: reduce)');
const SLOT = 1800;
const NAMES = ['at', 'down', 'up', 'blocked', 'on', 'off', 'lost'];
const MARKS = {
  on: 'M8.5 11.8l2.5 2.5 4.5-4.8',
  wait: 'M8.5 12h.01M12 12h.01M15.5 12h.01',
  lost: 'M12 8v4.5M12 15.8h.01',
  off: 'M9 9l6 6M15 9l-6 6',
};
const ICONS = {
  protection: 'M12 3l7.5 2.7v5.7c0 4.6-3.2 7.8-7.5 9.6-4.3-1.8-7.5-5-7.5-9.6V5.7z',
  sides: 'M12 4v16M3.5 8h5M3.5 12h5M3.5 16h5M15.5 8h5M15.5 12h3M15.5 16h4',
  map: 'M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0-17 0M3.5 12h17M12 3.5c5 4.700 5 12.300 0 17c-5-4.700-5-12.300 0-17',
  activity: 'M5 20V11M12 20V4M19 20v-6',
  settings: 'M4 7h9M19 7h1M4 17h1M11 17h9M13.4 7a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0M5.4 17a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0',
};

let slots = new Map();
let speeds = [];
let live = null;
let places = {};
let earth = null;

/** An element with a class and children; text stays text. */
function make(tag, name, ...children) {
  const element = document.createElement(tag);
  if (name) element.className = name;
  element.append(...children);
  return element;
}

const setText = (element, text) => {
  if (element.textContent !== text) element.textContent = text;
};

const number = (value, digits) =>
  value.toLocaleString('tr-TR', { minimumFractionDigits: digits, maximumFractionDigits: digits });

/** Bytes a second as what people know from their contract. */
function speed(bytes) {
  const bits = bytes * 8;
  if (bits < 1e6) return [number(Math.round(bits / 1e3), 0), 'Kbit/sn'];
  return [number(bits / 1e6, bits < 1e7 ? 1 : 0), 'Mbit/sn'];
}

function amount(bytes) {
  if (bytes < 1e9) return [number(Math.round(bytes / 1e6), 0), 'MB'];
  return [number(bytes / 1e9, 1), 'GB'];
}

const clock = (seconds) =>
  new Date(seconds * 1000).toLocaleTimeString('tr-TR', { hour: '2-digit', minute: '2-digit' }).replace(':', '.');

// ---- Pages

/** What was moved, in the unit that fits. */
function size(bytes) {
  if (bytes < 1e6) return `${number(Math.max(1, Math.round(bytes / 1e3)), 0)} KB`;
  if (bytes < 1e9) return `${number(bytes / 1e6, bytes < 1e7 ? 1 : 0)} MB`;
  return `${number(bytes / 1e9, 1)} GB`;
}

const parts = { make, setText, number, size, ask, still };
const sides = createSides(parts);
const map = createMap(parts);

function setPage(name) {
  for (const page of Object.keys(TEXT.nav)) $(page).hidden = page !== name;
  for (const button of $('nav').children) {
    if (button.dataset.page === name) button.setAttribute('aria-current', 'page');
    else button.removeAttribute('aria-current');
  }
  earth?.setVisible(name === 'protection');
  sides.setVisible(name === 'sides');
  map.setVisible(name === 'map');
  if (name === 'protection') drawChart();
  if (name === 'activity') drawWeek();
}

for (const [page, label] of Object.entries(TEXT.nav)) {
  const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  icon.setAttribute('viewBox', '0 0 24 24');
  icon.setAttribute('width', '22');
  icon.setAttribute('height', '22');
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', ICONS[page]);
  icon.append(path);
  const button = make('button', '', icon, label);
  button.dataset.page = page;
  button.onclick = () => setPage(page);
  $('nav').append(button);
}

// ---- State

function setState(state, kill, problem) {
  const [title, meaning, action] = TEXT.state[state];
  const h1 = document.querySelector('#headline h1');
  if (h1.textContent !== title) {
    for (const element of [h1, $('meaning')]) {
      element.classList.remove('new');
      void element.offsetWidth;
      element.classList.add('new');
    }
  }
  body.dataset.state = state;
  setText(h1, title);
  setText($('meaning'), state === 'lost' && !kill ? TEXT.lostOpen : meaning);
  setText($('problem'), state === 'wait' ? '' : problem);
  setText(document.querySelector('#power span'), action);
  $('mark').setAttribute('d', MARKS[state]);
  earth?.setState(state);
  sides.setState(state);
  map.setState(state);
}

function fact(label) {
  const value = make('dd');
  const row = make('div', '', make('dt', '', label), value);
  $('facts').append(row);
  return { row, value };
}
const placeFact = fact(TEXT.place);
const sinceFact = fact(TEXT.since);
const quotaFact = fact(TEXT.quota.short);

function drawFacts() {
  const { state, since, now } = live;
  const name = state === 'on' ? places.server?.name : state === 'off' ? TEXT.ownPlace : '';
  placeFact.row.hidden = !name;
  setText(placeFact.value, name || '');
  sinceFact.row.hidden = state !== 'on' || !since;
  const seconds = since ? now - since : 0;
  setText(sinceFact.value, seconds < 60 ? TEXT.underMinute : duration(seconds));
}

/** Bytes as a contract counts them: 1 TB is a thousand GB. */
function volume(bytes) {
  const [value, unit] = bytes < 1e12 ? [bytes / 1e9, 'GB'] : [bytes / 1e12, 'TB'];
  return `${value.toLocaleString('tr-TR', { maximumFractionDigits: unit === 'GB' ? 1 : 2 })} ${unit}`;
}

/** What the server has moved this month; it counts, and nothing is known without it. */
function drawQuota() {
  const [month, used, quota] = live.quota ?? [];
  const share = quota ? (used / quota) * 100 : null;
  // Rounded down: 80 stands there only when 80 are reached.
  const digits = share < 10 ? 1 : 0;
  const percent = share === null ? '' : TEXT.quota.percent(number(Math.floor(share * 10 ** digits) / 10 ** digits, digits));
  $('quota').hidden = !month;
  quotaFact.row.hidden = !percent;
  quotaFact.value.replaceChildren(percent, ' ', make('small', '', month ? volume(used) : ''));
  setText($('notice'), share >= 80 ? TEXT.quota.notice(percent, share >= 100) : '');
  if (!month) return;
  const name = new Date(`${month}-15T12:00:00Z`).toLocaleDateString('tr-TR', { month: 'long' });
  const box = $('quota');
  box.className = share >= 95 ? 'full' : share >= 80 ? 'high' : '';
  setText(box.querySelector('h2'), TEXT.quota.title(name));
  setText(box.querySelector('b'), percent);
  box.querySelector('p').replaceChildren(volume(used), ...(quota ? [make('small', '', ` / ${volume(quota)}`)] : []));
  const gauge = box.querySelector('.gauge');
  gauge.hidden = !quota;
  gauge.setAttribute('aria-label', percent);
  gauge.firstElementChild.style.width = `${Math.min(100, share ?? 0)}%`;
  setText(box.querySelector(':scope > small'), TEXT.quota.meaning(quota ? volume(Math.max(0, quota - used)) : ''));
}

// ---- Speed: drawn once a second, then moved on until the next second

const canvas = document.querySelector('#window canvas');
const ink = canvas.getContext('2d');
const dots = { down: document.querySelector('.dot.down'), up: document.querySelector('.dot.up') };
const shown = {};
for (const way of ['down', 'up']) {
  const value = make('dd');
  $('now').append(make('div', way, make('dt', '', TEXT[way]), value));
  shown[way] = value;
}
const scale = [0, 0.5, 1].map((share) => {
  const line = make('i');
  const label = make('b');
  return { share, line, label };
});
$('scale').append(...scale.map(({ line }) => line), ...scale.map(({ label }) => label));

/** The next round number above, so that the scale does not jump about. */
function roundUp(value) {
  const power = 10 ** Math.floor(Math.log10(value));
  return [1, 2, 4, 6, 10].map((step) => step * power).find((step) => step >= value);
}

function curve(points) {
  ink.beginPath();
  points.forEach(([x, y], i) => {
    if (!i) return ink.moveTo(x, y);
    const [px, py] = points[i - 1];
    const middle = (px + x) / 2;
    ink.bezierCurveTo(middle, py, middle, y, x, y);
  });
}

/** What moves until the next second, each with its place at the start and at the end. */
let gliding = [];
let glideFrom = 0;
let stopGlide = () => {};
function place([element, [x0, y0], [x1, y1]], share) {
  // In the background it moves a whole pixel at a time, which stays sharp.
  const whole = (value) => (isInFront() ? value : Math.round(value * devicePixelRatio) / devicePixelRatio);
  element.style.transform = `translate(${whole(x0 + (x1 - x0) * share)}px, ${whole(y0 + (y1 - y0) * share)}px)`;
}
function glide() {
  const share = still.matches ? 1 : Math.min(1, (performance.now() - glideFrom) / 1000);
  for (const one of gliding) place(one, share);
  if (share < 1 && gliding.length) stopGlide = onBeat(glide, 2);
}

function drawChart() {
  const frame = $('window');
  const width = frame.clientWidth;
  const height = frame.clientHeight;
  if (!width || speeds.length < 2) return;
  stopGlide();
  gliding = [];
  glideFrom = performance.now();
  const move = (element, from, to) => {
    const one = [element, from, to];
    if (from.join() === to.join()) place(one, 1);
    else gliding.push(one);
  };
  // Sixty steps are visible; the newest one comes in from the right.
  const values = [...Array(Math.max(0, 62 - speeds.length)).fill([0, 0]), ...speeds.slice(-62)];
  const step = width / 60;
  const top = roundUp(Math.max(1e5, ...values.flat().map((bytes) => bytes * 8)));
  const unit = top < 1e6 ? 1e3 : 1e6;
  const y = (bytes) => height - 1 - ((bytes * 8) / top) * (height - 8);
  for (const { share, line, label } of scale) {
    const at = `${100 * (1 - share * ((height - 8) / (height - 4)))}%`;
    line.style.top = at;
    label.style.top = at;
    setText(label, number((top * share) / unit, 0));
  }
  const ratio = devicePixelRatio;
  const full = Math.ceil((width + step) * ratio);
  if (canvas.width !== full || canvas.height !== Math.ceil(height * ratio)) {
    canvas.width = full;
    canvas.height = Math.ceil(height * ratio);
    canvas.style.width = `${full / ratio}px`;
  }
  ink.setTransform(ratio, 0, 0, ratio, 0, 0);
  ink.clearRect(0, 0, width + step, height);
  const line = (index) => values.map((value, i) => [i * step, y(value[index])]);
  const down = line(0);
  curve(down);
  ink.lineTo(down.at(-1)[0], height);
  ink.lineTo(0, height);
  const fill = ink.createLinearGradient(0, 0, 0, height);
  fill.addColorStop(0, '#4c9dff59');
  fill.addColorStop(1, '#4c9dff00');
  ink.fillStyle = fill;
  ink.fill();
  ink.lineWidth = 1.5;
  for (const [points, colour] of [[line(1), '#35d0c4'], [down, '#4c9dff']]) {
    curve(points);
    ink.strokeStyle = colour;
    ink.stroke();
  }
  // A flat line looks the same after the move.
  const flat = values.every(([a, b]) => a === values[0][0] && b === values[0][1]);
  move(canvas, [0, 0], [flat ? 0 : -step, 0]);
  const offset = frame.offsetTop;
  ['down', 'up'].forEach((way, i) => {
    move(dots[way], [0, offset + y(values[60][i])], [0, offset + y(values[61][i])]);
    // Switched off, Perde does not see the traffic: that is not the same as none.
    if (live?.state === 'off') return shown[way].replaceChildren(TEXT.noDay);
    const [value, name] = speed(values[61][i]);
    shown[way].replaceChildren(value, ' ', make('small', '', name));
  });
  glide();
}

// ---- Today, the last 24 hours, the week

const midnight = (seconds) => new Date(seconds * 1000).setHours(0, 0, 0, 0) / 1000;

function sum(from, to) {
  const total = { down: 0, up: 0, blocked: 0, known: false };
  for (const slot of slots.values()) {
    const at = slot.at * SLOT;
    if (at < from || at >= to) continue;
    total.down += slot.down;
    total.up += slot.up;
    total.blocked += slot.blocked;
    total.known = true;
  }
  return total;
}

const rows = [
  ['downloaded', 'down', 'down'],
  ['uploaded', 'up', 'up'],
  ['blocked', 'blocked', ''],
].map(([label, key, way]) => {
  const value = make('b');
  const bar = way ? make('i') : null;
  document.querySelector('#today ul').append(make('li', way, make('span', '', TEXT[label]), value, ...(bar ? [bar] : [])));
  return { key, value, bar };
});

function drawToday() {
  const total = sum(midnight(live.now), Infinity);
  const most = Math.max(total.down, total.up, 1);
  for (const { key, value, bar } of rows) {
    if (bar) {
      const [text, unit] = amount(total[key]);
      value.replaceChildren(text, ' ', make('small', '', unit));
      bar.style.transform = `scaleX(${Math.max(total[key] / most, 0.004)})`;
    } else {
      setText(value, number(total[key], 0));
    }
  }
}

/** One word for half an hour: what matters most wins. */
function slotState(slot) {
  if (!slot || slot.on + slot.off + slot.lost === 0) return 'none';
  if (slot.lost) return 'lost';
  return slot.on >= slot.off ? 'on' : 'off';
}

const cells = Array.from({ length: 48 }, () => $('strip').appendChild(make('i')));
const hours = Array.from({ length: 5 }, () => $('hours').appendChild(make('span')));
for (const [name, label] of Object.entries(TEXT.legend)) {
  document.querySelector('#day p').append(make('span', name, label));
}

function drawDay() {
  const last = Math.floor(live.now / SLOT);
  cells.forEach((cell, i) => {
    const at = last - 47 + i;
    const slot = slots.get(at);
    cell.className = slotState(slot);
    const title = `${clock(at * SLOT)}: ${TEXT.legend[cell.className]}`;
    if (cell.title !== title) cell.title = title;
  });
  hours.forEach((label, i) => {
    setText(label, i === 4 ? TEXT.now : clock((last - 47 + i * 12) * SLOT));
  });
}

function drawWeek() {
  const today = new Date(live.now * 1000);
  const days = Array.from({ length: 7 }, (_, i) => {
    const day = (ahead) =>
      new Date(today.getFullYear(), today.getMonth(), today.getDate() - 6 + i + ahead) / 1000;
    const name = i === 6 ? TEXT.today : new Date(day(0) * 1000).toLocaleDateString('tr-TR', { weekday: 'short' });
    return { name, ...sum(day(0), day(1)) };
  });
  const kinds = [
    [(day) => day.blocked, (value) => number(value, 0), '#eef4fa'],
    [(day) => (day.down + day.up) / 1e9, (value) => number(value, 1), '#4c9dff'],
  ];
  document.querySelectorAll('.bars').forEach((chart, i) => {
    const [value, text, colour] = kinds[i];
    const most = Math.max(...days.map(value), 1e-9);
    chart.style.setProperty('--k', colour);
    chart.replaceChildren(
      ...days.map((day) => {
        const bar = make('i');
        bar.style.height = day.known ? `${(value(day) / most) * 100}%` : '0';
        return make('div', '', make('b', '', day.known ? text(value(day)) : TEXT.noDay), make('u', '', bar), day.name);
      }),
    );
  });
}

function drawEvents(events) {
  const kind = { on: 'on', back: 'on', off: 'off', lost: 'lost', updated: 'down' };
  const lines = events
    .filter(([, name]) => TEXT.event[name])
    .map(([at, name, note]) => {
      const date = new Date(at * 1000).toLocaleDateString('tr-TR', { day: 'numeric', month: 'long' });
      return make('li', kind[name], make('time', '', `${date} ${clock(at)}`), make('i'), TEXT.event[name](note));
    });
  $('events').replaceChildren(...(lines.length ? lines : [make('li', '', TEXT.noEvents)]));
}

// ---- Fixed texts

const write = (selector, text) => setText(document.querySelector(selector), text);
write('#speed h2', TEXT.speed);
write('#span span:first-child', TEXT.minuteAgo);
write('#span span:last-child', TEXT.now);
write('#today h2', TEXT.today);
write('#day h2', TEXT.last24);
write('#sides h1', TEXT.sides.title);
write('#sidesMeaning', TEXT.sides.meaning);
write('#pair > :first-child h2', TEXT.sides.seen);
write('#pair > :last-child h2', TEXT.sides.real);
write('#pair h3', TEXT.sides.sample);
write('#seenFailed', TEXT.sides.failed);
write('#axis', TEXT.sides.axis);
write('#map h1', TEXT.map.title);
write('#mapMeaning', TEXT.map.meaning);
write('#credit span', TEXT.map.credit);
write('#credit a', TEXT.map.source);
write('#activity h1', TEXT.activity);
write('#week div:first-child h2', TEXT.blocked);
write('#week > div:last-child h2', TEXT.weekData);
write('#eventsTitle', TEXT.events);
write('#settings h1', TEXT.settings);
write('#sources', TEXT.sources);
write('#serverForm', TEXT.form[2]);
$('chart').setAttribute('aria-label', TEXT.speed);
$('strip').setAttribute('aria-label', TEXT.last24);
[TEXT.kill, TEXT.shape, TEXT.auto, TEXT.form].forEach(([title, meaning], i) => {
  document.querySelectorAll('#settings label > span, #settings .row > span')[i].append(title, make('small', '', meaning));
});

$('power').onclick = () => ask({ c: 'toggle' });
$('serverForm').onclick = () => ask({ c: 'server' });
for (const name of ['kill', 'shape', 'auto']) {
  // The switch moves only when the program has done it.
  $(name).onclick = (event) => {
    event.preventDefault();
    ask({ c: name, on: !live?.[name] });
  };
}

// ---- Messages

const remember = (values) => {
  const slot = Object.fromEntries(NAMES.map((name, i) => [name, values[i]]));
  slots.set(slot.at, slot);
};

function takeAll(message) {
  slots = new Map();
  message.slots.forEach(remember);
  speeds = message.speeds;
  places = message.places ?? {};
  setText($('version'), TEXT.version(message.version));
  drawEvents(message.events);
  earth?.setPlaces(places);
  map.setPlaces(places);
}

let second = 0;
function takeLive(message) {
  const fresh = message.now !== second;
  second = message.now;
  live = message;
  if (message.slot) remember(message.slot);
  setState(message.state, message.kill, message.problem);
  for (const name of ['kill', 'shape', 'auto']) $(name).checked = message[name];
  earth?.setFlow(message.speed[0] + message.speed[1]);
  if (document.hidden) return;
  drawFacts();
  drawQuota();
  drawToday();
  drawDay();
  if (fresh) {
    speeds.push(message.speed);
    if (speeds.length > 62) speeds.shift();
    if (!$('protection').hidden) drawChart();
  }
}

function take(message) {
  if (message.t === 'all') takeAll(message);
  else if (message.t === 'live') takeLive(message);
  else if (message.t === 'sides') sides.take(message);
  else if (message.t === 'map') map.take(message);
  else if (message.t === 'clouds') {
    const url = `clouds.jpg?${message.at}`;
    earth?.setClouds(url);
    map.setClouds(url);
    setText($('sources'), `${TEXT.sources} ${TEXT.clouds(clock(message.at))}`);
  }
}

// The ring around your place beats while the window is in front, and ends its last beat.
const ring = document.querySelector('#home i');
const beat = () => ring.classList.toggle('beats', isInFront());
ring.addEventListener('animationiteration', beat);
window.addEventListener('focus', beat);
beat();

new ResizeObserver(drawChart).observe($('window'));
setPage('protection');
try {
  earth = createEarth({
    earth: $('earth'),
    links: $('links'),
    home: $('home'),
    server: $('server'),
    still,
    ready: () => body.classList.remove('loading'),
  });
  document.querySelector('#home span').textContent = TEXT.home;
  document.querySelector('#server span').textContent = TEXT.server;
} catch (error) {
  // Without a graphics card the globe is missing; everything else works.
  console.warn(error);
}
host?.addEventListener('message', (event) => take(event.data));
ask({ c: 'hello' });
