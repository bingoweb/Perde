// The same traffic twice: as the provider sees it, and as it was. Both sides are
// measured by the program and drawn to one scale; nothing is kept beyond half a minute.
import { onBeat } from './beat.js';
import { TEXT } from './texts.js';

/** Time that one message stands for, and how many are visible. */
const STEP = 200;
const STEPS = 150;
const SPAN = STEP * STEPS;
const LISTED = 5;
const COLOURS = ['#4c9dff', '#35d0c4', '#b58cff', '#ffbd5c', '#ff8fa3', '#8bd450', '#e6a06b', '#5cc8ff', '#f2e35c', '#e07be0', '#59d9a0', '#c9b79c', '#ff7a59', '#9fb4ff', '#a3d9d0', '#d98880'];
const OTHER = '#5d7186';
const PLAIN = '#7f92a6';

export function createSides({ make, setText, number, ask, still }) {
  const $ = (id) => document.getElementById(id);
  const canvases = [$('seenTrace'), $('realTrace')];
  let steps = [];
  let latest = 0;
  let visible = false;
  let asked = false;
  let on = false;
  let sampled = 0;
  let open = 0;
  let stop = () => {};
  /** Names, addresses and sites of the last half minute, each with its last sign. */
  const names = new Map();
  const peers = new Map();
  const colours = new Map();

  function size(bytes) {
    if (bytes < 1e6) return `${number(Math.max(1, Math.round(bytes / 1e3)), 0)} KB`;
    return `${number(bytes / 1e6, bytes < 1e7 ? 1 : 0)} MB`;
  }

  const fact = (list, label) => {
    const value = make('dd');
    $(list).append(make('div', '', make('dt', '', label), value));
    return value;
  };
  const nameCount = fact('seenFacts', TEXT.sides.names);
  const peerCount = fact('seenFacts', TEXT.sides.peers);
  const siteCount = fact('realFacts', TEXT.sides.sites);
  const openCount = fact('realFacts', TEXT.sides.links);

  /** A site keeps its colour for as long as it is on the screen. */
  function colourOf(site) {
    if (site === null) return OTHER;
    if (!colours.has(site)) {
      const used = new Set(colours.values());
      colours.set(site, COLOURS.find((colour) => !used.has(colour)) ?? OTHER);
    }
    return colours.get(site);
  }

  function draw() {
    const [width, height] = [canvases[0].parentElement.clientWidth, canvases[0].parentElement.clientHeight];
    if (!width) return;
    const ratio = devicePixelRatio;
    const step = width / STEPS;
    const middle = Math.round(height * 0.8);
    const below = height - middle - 2;
    // Both directions and both sides share one scale, and uploads have less room.
    const room = (middle / below) ** 2;
    const most = Math.max(20_000, ...steps.flatMap(({ seen, real }) => [seen.down, real.down, seen.up * room, real.up * room]));
    // The root lets a small question beside a large download still be seen.
    const tall = (bytes) => Math.sqrt(bytes / most) * (middle - 6);
    canvases.forEach((canvas, side) => {
      const [wide, high] = [Math.ceil((width + step * 2) * ratio), Math.ceil(height * ratio)];
      if (canvas.width !== wide || canvas.height !== high) {
        canvas.width = wide;
        canvas.height = high;
        canvas.style.width = `${wide / ratio}px`;
      }
      const ink = canvas.getContext('2d');
      ink.setTransform(ratio, 0, 0, ratio, 0, 0);
      ink.clearRect(0, 0, wide, high);
      ink.fillStyle = '#ffffff1f';
      ink.fillRect(0, middle, wide, 1);
      steps.forEach(({ seen, real }, i) => {
        const x = (STEPS + 1 - steps.length + i) * step;
        const bar = Math.max(1, step - 1);
        const column = ({ down, up }, parts) => {
          const full = [tall(down), tall(up)];
          let [high, low] = [0, 0];
          for (const [colour, partDown, partUp] of parts) {
            const a = down ? (full[0] * partDown) / down : 0;
            const b = up ? (full[1] * partUp) / up : 0;
            ink.fillStyle = colour;
            ink.fillRect(x, middle - high - a, bar, a);
            ink.globalAlpha = 0.6;
            ink.fillRect(x, middle + 1 + low, bar, b);
            ink.globalAlpha = 1;
            high += a;
            low += b;
          }
        };
        if (side === 0) column(seen, [[PLAIN, seen.down, seen.up]]);
        else column(real, real.sites.map(([site, down, up]) => [colourOf(site), down, up]));
      });
    });
    move();
  }

  /** Let both pictures flow until the next message. */
  function move() {
    stop();
    const step = canvases[0].parentElement.clientWidth / STEPS;
    const share = still.matches ? 1 : Math.min(1, (performance.now() - latest) / STEP);
    for (const canvas of canvases) canvas.style.transform = `translate(${(-step * share).toFixed(2)}px)`;
    const flowing = steps.some(({ seen, real }) => seen.down + seen.up + real.down + real.up > 0);
    if (visible && share < 1 && flowing) stop = onBeat(move);
  }

  function lists() {
    const now = performance.now();
    for (const kept of [names, peers]) {
      for (const [key, { at }] of kept) if (now - at > SPAN) kept.delete(key);
    }
    setText(nameCount, number(names.size, 0));
    setText(peerCount, number(peers.size, 0));
    nameCount.className = names.size ? 'bad' : 'good';
    const addresses = [...peers].sort((a, b) => b[1].tunnel - a[1].tunnel || b[1].bytes - a[1].bytes);
    const line = (text, note) => make('li', '', make('span', '', text), make('small', '', note));
    $('seenList').replaceChildren(
      ...[...names.keys()].slice(0, LISTED).map((name) => line(name, TEXT.sides.open)),
      ...addresses.slice(0, Math.max(1, LISTED - names.size)).map(([ip, { tunnel }]) => line(ip, tunnel ? TEXT.sides.tunnel : on ? TEXT.sides.outside : TEXT.sides.direct)),
    );
    const sums = new Map();
    for (const { real } of steps) {
      for (const [site, down, up] of real.sites) sums.set(site, (sums.get(site) ?? 0) + down + up);
    }
    for (const site of colours.keys()) if (!sums.has(site)) colours.delete(site);
    const sites = [...sums].filter(([, bytes]) => bytes > 0).sort((a, b) => b[1] - a[1]);
    $('realList').replaceChildren(
      ...sites.slice(0, LISTED).map(([site, bytes]) => {
        const dot = make('i');
        dot.style.background = colourOf(site);
        return make('li', '', dot, make('span', '', site ?? TEXT.sides.unnamed), make('b', '', size(bytes)));
      }),
    );
    setText(siteCount, number(sites.filter(([site]) => site !== null).length, 0));
    setText(openCount, number(open, 0));
    $('realFacts').hidden = !on;
    $('realEmpty').hidden = on && sites.length > 0;
    setText($('realEmpty'), on ? TEXT.sides.quiet : TEXT.sides.off);
  }

  function clear() {
    steps = [];
    open = 0;
    for (const kept of [names, peers, colours]) kept.clear();
    lists();
    draw();
  }

  function watch() {
    const wanted = visible && !document.hidden;
    if (wanted === asked) return;
    asked = wanted;
    ask({ c: 'compare', on: wanted });
    clear();
  }
  document.addEventListener('visibilitychange', watch);
  new ResizeObserver(draw).observe(canvases[0].parentElement);

  return {
    setVisible(next) {
      visible = next;
      watch();
    },
    setState(state) {
      const next = state === 'on';
      if (next === on) return;
      on = next;
      // What was seen before says nothing about the new state.
      clear();
    },
    take({ seen, real }) {
      if (!asked) return;
      const now = performance.now();
      latest = now;
      $('seenFailed').hidden = Boolean(seen);
      for (const name of seen?.names ?? []) names.set(name, { at: now });
      for (const [ip, bytes, tunnel] of seen?.peers ?? []) {
        peers.set(ip, { at: now, tunnel, bytes: bytes + (peers.get(ip)?.bytes ?? 0) });
      }
      open = real.open;
      const sites = [...real.sites, [null, ...real.rest]];
      const sum = (column) => sites.reduce((total, row) => total + row[column], 0);
      steps.push({ seen: { down: seen?.down ?? 0, up: seen?.up ?? 0 }, real: { down: sum(1), up: sum(2), sites } });
      if (steps.length > STEPS) steps.shift();
      if (seen?.sample && now - sampled > 480) {
        sampled = now;
        setText($('sample'), seen.sample.match(/../g).join(' '));
      }
      lists();
      draw();
    },
  };
}
