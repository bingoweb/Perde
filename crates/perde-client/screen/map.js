// The map: which program talks to which place. The program measures and adds up; here
// it is only drawn. Nothing of it is loaded before the page is opened.
import { onBeat } from './beat.js';
import { createColours } from './colours.js';
import { addBorders, arc, createGround, createStars, isPlace, linkMaterial, pictures, point, radians, sunAt } from './globe.js';
import { TEXT } from './texts.js';
import * as THREE from './three.module.min.js';

const MINUTE = 60_000;
/** A line leaves the globe when its connections have been closed for so long. */
const STAY = 8_000;
const MAX_LINES = 60;
const MAX_TAGS = 7;
/** Half of the height of the view, for a globe with some room around it. */
const ROOM = 1.1;
const CLOSEST = 3.5;
const CLOSEST_ALONE = 1.75;
/** Thinner clouds than on the first page: here the ground is what matters. */
const CLOUDY = 0.42;
/** Half width of a line, of its glow and of a dot, as shares of the globe. */
const WIDE = [0.0024, 0.013];
const DOT = 0.0075;

const countries = new Intl.DisplayNames('tr', { type: 'region', style: 'short' });
function countryName(code) {
  try {
    return countries.of(code);
  } catch {
    return code;
  }
}

/** A line of the message as an object. */
function read([program, site, place, open, down, up]) {
  const known = Array.isArray(place);
  const near = Number.isFinite(place) ? place : null;
  const [country, city, lat, lon] = known ? place : [];
  const spot = known ? `${lat},${lon}` : near ? 'near' : '';
  return { key: JSON.stringify([program, site, spot]), program, site, spot, near, country, city, lat, lon, open, bytes: down + up };
}

// ---- The globe

function createWorld({ stage, still, server, home }) {
  const [earth, links] = stage.querySelectorAll('canvas');
  const options = { antialias: true, alpha: true, powerPreference: 'low-power' };
  const [ground, wires] = [earth, links].map((canvas) => {
    const renderer = new THREE.WebGLRenderer({ canvas, ...options });
    renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
    renderer.outputColorSpace = THREE.LinearSRGBColorSpace;
    return renderer;
  });
  const camera = new THREE.PerspectiveCamera(18, 1, 0.1, 30);
  const half = Math.tan(radians(9));
  camera.position.z = ROOM / half + 0.15;
  const { globe, uniforms, nothing } = createGround(true);
  const wire = new THREE.Group();
  const groundScene = new THREE.Scene().add(createStars(ground.getPixelRatio()), globe);
  const wireScene = new THREE.Scene().add(wire);
  // The earth hides what is behind it in the picture of the lines too.
  const hider = new THREE.Mesh(new THREE.SphereGeometry(0.999, 96, 64), new THREE.MeshBasicMaterial({ colorWrite: false }));
  hider.renderOrder = -1;
  wire.add(hider);

  let width = 0;
  let height = 0;
  let visible = false;
  let dirty = true;
  let asked = 0;
  let last = 0;
  let phase = 0;
  let stop = () => {};
  /** Where the view is, where it goes, and whether it finds its way itself. */
  const view = { lat: 46, lon: 17, zoom: 1 };
  let goal = { ...view };
  let alone = true;
  let tags = [];
  const lines = new Map();
  const dots = new Map();
  let trunk = null;

  const wake = () => {
    if (!asked && visible) asked = requestAnimationFrame(draw);
  };
  const redraw = () => {
    dirty = true;
    wake();
  };

  function makeLine(from, to, lift, colour, strength) {
    const path = arc(from, to, lift);
    const geometry = new THREE.TubeGeometry(path, 72, 1e-5, 8);
    const meshes = WIDE.map((wide, i) => {
      const mesh = new THREE.Mesh(geometry, linkMaterial({ strength: 0, soft: i, wide }));
      mesh.material.uniforms.colour.value.set(colour);
      mesh.renderOrder = 3;
      wire.add(mesh);
      return mesh;
    });
    return { meshes, strength, reach: 0, shown: 0, flow: 0, toFlow: 0, bright: 1, leaving: false };
  }

  function drop({ meshes }) {
    for (const mesh of meshes) {
      wire.remove(mesh);
      mesh.geometry.dispose();
      mesh.material.dispose();
    }
  }

  function makeDot(spot, colour) {
    const mesh = new THREE.Mesh(new THREE.CircleGeometry(DOT, 28), new THREE.MeshBasicMaterial({ color: colour, transparent: true }));
    mesh.position.copy(spot).multiplyScalar(1.004);
    mesh.lookAt(spot.clone().multiplyScalar(2));
    mesh.renderOrder = 4;
    wire.add(mesh);
    return mesh;
  }

  const fixed = [];
  function setFixed() {
    for (const mesh of fixed.splice(0)) drop({ meshes: [mesh] });
    if (trunk) drop(trunk);
    trunk = null;
    const from = point(home.lat, home.lon);
    fixed.push(makeDot(from, 0xffffff));
    if (server) {
      const to = point(server.lat, server.lon);
      fixed.push(makeDot(to, 0xffffff));
      if (from.angleTo(to) > 0.01) trunk = makeLine(from, to, 1, '#dce8f4', 0.9);
    }
  }

  /** Move a value towards its goal; true while it still has to go. */
  function approach(value, to, share, near = 0.002) {
    const next = value + (to - value) * share;
    return Math.abs(to - next) < near ? [to, false] : [next, true];
  }

  /** Put the names where they are seen and do not cover each other. */
  function placeTags() {
    const taken = [];
    for (const { element, spot, above } of tags) {
      const p = spot.clone().applyMatrix4(globe.matrixWorld);
      const facing = p.dot(camera.position.clone().sub(p)) > 0.25;
      p.project(camera);
      const [x, y] = [((p.x + 1) / 2) * width, ((1 - p.y) / 2) * height];
      const [w, h] = [element.offsetWidth, element.offsetHeight];
      const box = [x - w / 2, above ? y - h - 9 : y + 9, w, h];
      const clash = taken.some(([a, b, c, d]) => box[0] < a + c + 8 && a < box[0] + w + 8 && box[1] < b + d + 2 && b < box[1] + h + 2);
      const fits = facing && !clash && box[0] > 4 && box[0] + w < width - 4 && box[1] > 4 && box[1] + h < height - 4;
      element.style.visibility = fits ? 'visible' : 'hidden';
      if (!fits) continue;
      element.style.transform = `translate(${box[0].toFixed(1)}px, ${box[1].toFixed(1)}px)`;
      taken.push(box);
    }
  }

  function draw(now) {
    asked = 0;
    stop();
    if (!visible || !width || document.hidden) return;
    const step = Math.min((now - last) / 1000, 0.08);
    last = now;
    const share = still.matches ? 1 : 1 - Math.exp(-step * 4);
    let moving = false;

    // The short way around the earth.
    goal.lon += 360 * Math.round((view.lon - goal.lon) / 360);
    for (const name of ['lat', 'lon', 'zoom']) {
      const [value, more] = approach(view[name], goal[name], share, 0.01);
      if (value !== view[name]) dirty = true;
      view[name] = value;
      moving ||= more;
    }
    if (uniforms.clouds.value !== nothing && uniforms.cloudy.value < CLOUDY) {
      uniforms.cloudy.value = Math.min(CLOUDY, uniforms.cloudy.value + (still.matches ? 1 : step * 1.2));
      dirty = true;
      moving = true;
    }
    if (dirty) {
      camera.zoom = view.zoom;
      camera.updateProjectionMatrix();
      for (const group of [globe, wire]) {
        group.rotation.set(radians(view.lat), -radians(view.lon), 0);
        group.updateMatrixWorld();
      }
      ground.render(groundScene, camera);
      placeTags();
    }

    phase += still.matches ? 0 : step;
    let changing = false;
    let flowing = false;
    const all = trunk ? [...lines, [null, trunk]] : lines;
    for (const [key, line] of all) {
      const [reach, a] = approach(line.reach, 1, share * 0.7);
      const [shown, b] = approach(line.shown, line.leaving ? 0 : line.bright, share, 0.01);
      const [flow, c] = approach(line.flow, line.toFlow, share * 0.5);
      Object.assign(line, { reach, shown, flow });
      changing ||= a || b || c;
      flowing ||= flow > 0;
      if (line.leaving && !shown) {
        drop(line);
        lines.delete(key);
        continue;
      }
      line.meshes.forEach(({ material: { uniforms: u } }, i) => {
        u.strength.value = line.strength * shown * (i ? 0.34 : 1);
        u.reach.value = reach;
        u.flow.value = still.matches ? 0 : flow;
        u.phase.value = phase * (0.3 + line.pace);
        u.wide.value = WIDE[i] / view.zoom ** 0.8;
      });
    }
    for (const dot of [...fixed, ...dots.values()]) dot.scale.setScalar(1 / view.zoom ** 0.7);
    wires.render(wireScene, camera);
    dirty = false;
    if (moving) wake();
    else if (changing || (flowing && !still.matches)) stop = onBeat(draw);
  }

  function layout() {
    width = stage.clientWidth;
    height = stage.clientHeight;
    if (!width || !height) return;
    for (const renderer of [ground, wires]) renderer.setSize(width, height, false);
    // In a narrow room the width decides how large the globe is.
    camera.aspect = width / height;
    camera.fov = (2 * Math.atan(half * Math.max(1, height / width)) * 180) / Math.PI;
    redraw();
  }

  function setSun() {
    const { lat, lon } = sunAt(new Date());
    uniforms.sun.value.copy(point(lat, lon));
    redraw();
  }

  /** Turn to where these places are, and as close as they allow. */
  function lookAt(spots) {
    if (!alone || !spots.length) return;
    const middle = spots.reduce((sum, spot) => sum.add(spot), new THREE.Vector3());
    if (middle.length() < 0.05 * spots.length) return;
    middle.normalize();
    const widest = Math.max(0.12, ...spots.map((spot) => middle.angleTo(spot)));
    const zoom = widest > 1.2 ? 1 : Math.min(CLOSEST_ALONE, Math.max(1, 0.66 / Math.sin(widest)));
    const lat = Math.max(-60, Math.min(60, (Math.asin(middle.y) * 180) / Math.PI));
    const lon = (Math.atan2(middle.x, middle.z) * 180) / Math.PI;
    const away = point(lat, lon).angleTo(point(goal.lat, goal.lon));
    // It does not follow every small change.
    if (away * goal.zoom < 0.09 && Math.abs(Math.log(zoom / goal.zoom)) < 0.14) return;
    goal = { lat, lon, zoom };
    wake();
  }

  // ---- Turned by hand

  let held = null;
  stage.addEventListener('pointerdown', (event) => {
    if (event.button) return;
    stage.setPointerCapture(event.pointerId);
    held = { x: event.clientX, y: event.clientY };
    stage.classList.add('held');
  });
  stage.addEventListener('pointermove', (event) => {
    if (!held) return;
    const perPixel = (ROOM * 2 * 57) / (Math.min(width, height) * view.zoom);
    alone = false;
    goal.lon -= (event.clientX - held.x) * perPixel;
    goal.lat = Math.max(-85, Math.min(85, goal.lat + (event.clientY - held.y) * perPixel));
    held = { x: event.clientX, y: event.clientY };
    wake();
  });
  for (const name of ['pointerup', 'pointercancel']) {
    stage.addEventListener(name, () => {
      held = null;
      stage.classList.remove('held');
    });
  }
  stage.addEventListener(
    'wheel',
    (event) => {
      event.preventDefault();
      alone = false;
      goal.zoom = Math.max(1, Math.min(CLOSEST, goal.zoom * Math.exp(-event.deltaY * 0.0012)));
      wake();
    },
    { passive: false },
  );

  const picture = pictures(ground);
  Promise.all([picture('world.webp'), picture('ground.webp'), picture('lights.webp', THREE.RedFormat)]).then(([day, maps, lights]) => {
    for (const [name, texture] of Object.entries({ day, maps, lights })) {
      texture.wrapS = THREE.RepeatWrapping;
      uniforms[name].value = texture;
    }
    redraw();
    stage.classList.remove('loading');
  });
  addBorders(globe, 'world.bin', 2).then(redraw);
  for (const canvas of [earth, links]) canvas.addEventListener('webglcontextrestored', redraw);
  new ResizeObserver(layout).observe(stage);
  setInterval(() => document.hidden || !visible || setSun(), MINUTE);
  setFixed();

  return {
    setVisible(next) {
      visible = next;
      if (!next) return;
      alone = true;
      setSun();
    },
    setPlaces(nextHome, nextServer) {
      home = nextHome;
      server = nextServer;
      for (const line of lines.values()) drop(line);
      lines.clear();
      setFixed();
      redraw();
    },
    /** `wanted`: lines by key with their ends, colour and traffic. */
    setLines(wanted, traffic) {
      for (const [key, line] of lines) line.leaving = !wanted.has(key);
      for (const [key, { spot, colour, lift, flow, bright }] of wanted) {
        let line = lines.get(key);
        if (!line) {
          const from = server ? point(server.lat, server.lon) : point(home.lat, home.lon);
          if (from.angleTo(spot) < 0.004) continue;
          line = makeLine(from, spot, lift, colour, 1);
          line.pace = 0.5;
          lines.set(key, line);
        }
        Object.assign(line, { toFlow: flow, bright });
      }
      if (trunk) Object.assign(trunk, { toFlow: traffic, pace: 0.6 });
      wake();
    },
    setDots(wanted) {
      for (const [key, dot] of dots) {
        if (wanted.has(key)) continue;
        drop({ meshes: [dot] });
        dots.delete(key);
      }
      for (const [key, { spot, colour, bright }] of wanted) {
        if (!dots.has(key)) dots.set(key, makeDot(spot, colour));
        const { material } = dots.get(key);
        material.color.set(colour);
        material.opacity = bright;
      }
      wake();
    },
    setTags(next) {
      tags = next;
      placeTags();
    },
    lookAt,
    /** Find the way by itself again. */
    release() {
      alone = true;
    },
    async setClouds(url) {
      const old = uniforms.clouds.value;
      const clouds = await picture(url, THREE.RedFormat);
      clouds.wrapS = THREE.RepeatWrapping;
      uniforms.clouds.value = clouds;
      if (old !== nothing) old.dispose();
      redraw();
    },
  };
}

// ---- The page

export function createMap({ make, setText, number, size, ask, still }) {
  const $ = (id) => document.getElementById(id);
  const stage = $('world');
  const list = $('programs');
  const colours = createColours();
  let world = null;
  let failed = false;
  let clouds = '';
  let home = { lat: 39, lon: 35 };
  let server = null;
  let on = false;
  let visible = false;
  let asked = false;
  let lines = [];
  let chosen;
  let pointed;
  /** What each line had moved by the last message, and when it last moved or was open. */
  const before = new Map();
  const rows = new Map();
  const tags = new Map();

  const facts = ['programs', 'countries', 'links'].map((name) => {
    const value = make('dd', '', '0');
    $('mapFacts').append(make('div', '', make('dt', '', TEXT.map[name]), value));
    return value;
  });

  const nearName = (km) => TEXT.map.near(server?.name, number(km, 0));
  const placeName = ({ country, city, near }) => {
    if (near) return nearName(near);
    if (!country) return TEXT.map.nowhere;
    const name = countryName(country);
    return city && city !== name ? `${city}, ${name}` : name;
  };

  /** Lines of each program, the busiest first. */
  function programs() {
    const found = new Map();
    for (const line of lines) {
      const one = found.get(line.program) ?? { program: line.program, bytes: 0, open: 0, lines: [] };
      one.bytes += line.bytes;
      one.open += line.open;
      one.lines.push(line);
      found.set(line.program, one);
    }
    const all = [...found.values()].sort((a, b) => b.bytes - a.bytes);
    for (const one of all) one.lines.sort((a, b) => b.bytes - a.bytes);
    return all;
  }

  /** Countries in the order of their traffic; what is near the server has no country. */
  function countriesOf(own) {
    const names = [...new Set(own.map(({ country, near }) => (country ? countryName(country) : near ? TEXT.map.nearShort(server?.name) : null)))].filter(Boolean);
    if (!names.length) return TEXT.map.nowhere;
    return names.length > 3 ? `${names.slice(0, 3).join(', ')} ${TEXT.map.more(names.length - 3)}` : names.join(', ');
  }

  function rowOf(program) {
    if (rows.has(program)) return rows.get(program);
    const dot = make('i');
    const bytes = make('b');
    const where = make('small');
    const button = make('button', '', dot, make('span', '', program ?? TEXT.map.unknown), bytes, where);
    const sites = make('ul');
    const row = { element: make('li', '', button, sites), button, dot, bytes, where, sites };
    button.onclick = () => {
      chosen = chosen === program ? undefined : program;
      world?.release();
      show();
    };
    button.onpointerenter = () => light(program);
    button.onpointerleave = () => light(undefined);
    rows.set(program, row);
    return row;
  }
  function light(program) {
    pointed = program;
    drawWorld();
  }

  function drawList(all) {
    for (const [program, row] of rows) {
      if (all.some((one) => one.program === program)) continue;
      row.element.remove();
      rows.delete(program);
    }
    colours.keep(new Set(rows.keys()));
    all.forEach(({ program, bytes, open, lines: own }, at) => {
      const row = rowOf(program);
      row.dot.style.background = colours.of(program);
      setText(row.bytes, bytes ? size(bytes) : '');
      setText(row.where, countriesOf(own));
      row.element.className = open ? '' : 'over';
      const wide = chosen === program;
      row.button.setAttribute('aria-expanded', String(wide));
      row.sites.hidden = !wide;
      if (wide) {
        row.sites.replaceChildren(
          ...own.map((line) => make('li', '', make('span', '', line.site ?? TEXT.sides.unnamed), make('b', '', line.bytes ? size(line.bytes) : ''), make('small', '', placeName(line)))),
        );
      }
      // Moved only when it must: a click needs its button to stay.
      if (list.children[at] !== row.element) list.insertBefore(row.element, list.children[at] ?? null);
    });
  }

  function tagOf(key, name, note) {
    let tag = tags.get(key);
    if (!tag) {
      tag = make('div', 'tag', make('b'), make('small'));
      $('tags').append(tag);
      tags.set(key, tag);
    }
    setText(tag.children[0], name);
    setText(tag.children[1], note);
    return tag;
  }

  function drawWorld() {
    if (!world) return;
    const now = performance.now();
    const only = pointed !== undefined ? pointed : chosen;
    const shown = lines.filter((line) => line.country && now - (before.get(line.key)?.at ?? 0) < STAY);
    const wanted = new Map();
    const dots = new Map();
    const perPlace = new Map();
    for (const line of shown) {
      const key = JSON.stringify([line.program, line.spot]);
      const spot = point(line.lat, line.lon);
      const lit = only === undefined || only === line.program;
      const moved = before.get(line.key).rate;
      const known = wanted.get(key);
      if (known) {
        known.rate += moved;
      } else if (wanted.size < MAX_LINES) {
        const over = perPlace.get(line.spot) ?? 0;
        perPlace.set(line.spot, over + 1);
        wanted.set(key, { spot, colour: colours.of(line.program), lift: 1 + over * 0.4, rate: moved, bright: lit ? 1 : 0.1 });
      }
      const dot = dots.get(line.spot) ?? { spot, colour: '#ffffff', bright: 0.15, bytes: 0, line };
      if (lit) {
        dot.bright = 1;
        dot.bytes += line.bytes + 1;
      }
      dots.set(line.spot, dot);
    }
    // The same scale as on the first page: a page is some, a large download all.
    const strength = (rate) => (rate < 300 ? 0 : Math.min(1, 0.3 + Math.log10(rate / 300) / 5.5));
    for (const line of wanted.values()) line.flow = strength(line.rate);
    const traffic = on ? strength([...before.values()].reduce((sum, { rate }) => sum + rate, 0)) : 0;
    world.setLines(wanted, traffic);
    world.setDots(dots);

    const named = [{ element: tagOf('home', TEXT.home, ''), spot: point(home.lat, home.lon) }];
    if (server) named.push({ element: tagOf('server', TEXT.server, ''), spot: point(server.lat, server.lon), above: true });
    const places = [...dots].filter(([, { bytes }]) => bytes).sort((a, b) => b[1].bytes - a[1].bytes).slice(0, MAX_TAGS);
    for (const [key, { spot, line }] of places) {
      const country = countryName(line.country);
      const city = line.city && line.city !== country ? line.city : '';
      named.push({ element: tagOf(key, country, city), spot });
    }
    const used = new Set(named.map(({ element }) => element));
    for (const [key, tag] of tags) {
      if (used.has(tag)) continue;
      tag.remove();
      tags.delete(key);
    }
    world.setTags(named);
    const lit = [...dots.values()].filter(({ bright }) => bright === 1).map(({ spot }) => spot);
    // Passing over the list only lights up; the globe turns for a click.
    if (pointed === undefined) world.lookAt([...lit, ...named.slice(0, 2).map(({ spot }) => spot)]);
  }

  function show() {
    const all = programs();
    if (chosen !== undefined && !all.some(({ program }) => program === chosen)) chosen = undefined;
    drawList(all);
    setText(facts[0], number(all.length, 0));
    setText(facts[1], number(new Set(lines.map(({ country }) => country).filter(Boolean)).size, 0));
    setText(facts[2], number(lines.reduce((sum, { open }) => sum + open, 0), 0));
    $('mapEmpty').hidden = all.length > 0;
    setText($('mapEmpty'), on ? TEXT.map.quiet : TEXT.map.off);
    drawWorld();
  }

  function clear() {
    lines = [];
    before.clear();
    chosen = undefined;
    pointed = undefined;
    show();
  }

  function build() {
    if (world || failed) return;
    try {
      world = createWorld({ stage, still, server, home });
      if (clouds) world.setClouds(clouds);
    } catch (error) {
      // Without a graphics card the list still says it all.
      failed = true;
      stage.hidden = true;
      console.warn(error);
    }
  }

  function watch() {
    const wanted = visible && !document.hidden;
    if (wanted === asked) return;
    asked = wanted;
    if (wanted) build();
    ask({ c: 'map', on: wanted });
    world?.setVisible(wanted);
    clear();
  }
  document.addEventListener('visibilitychange', watch);

  return {
    setVisible(next) {
      visible = next;
      watch();
    },
    setState(state) {
      const next = state === 'on';
      if (next === on) return;
      on = next;
      if (asked) show();
    },
    setPlaces(places) {
      home = isPlace(places.home) ? places.home : { lat: 39, lon: 35 };
      server = isPlace(places.server) ? places.server : null;
      world?.setPlaces(home, server);
      if (asked) show();
    },
    setClouds(url) {
      clouds = url;
      world?.setClouds(url);
    },
    take(message) {
      if (!asked) return;
      const now = performance.now();
      lines = message.lines.map(read);
      const keys = new Set(lines.map(({ key }) => key));
      for (const key of before.keys()) if (!keys.has(key)) before.delete(key);
      for (const { key, bytes, open } of lines) {
        const old = before.get(key);
        // What was there when the page opened says nothing about its speed.
        const moved = old ? Math.max(0, bytes - old.bytes) : bytes;
        const rate = old ? (moved * 1000) / Math.max(200, now - old.seen) : moved;
        before.set(key, { bytes, rate, seen: now, at: open || moved ? now : (old?.at ?? 0) });
      }
      show();
    },
  };
}
