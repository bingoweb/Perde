// The globe. The earth itself changes slowly (the sun moves, clouds arrive, the pointer
// turns it a little), so it is drawn only when one of these happened. The line with the
// traffic has a canvas of its own, drawn while data flows or the state changes.
import { onBeat } from './beat.js';
import { addBorders, arc, createGround, createStars, isPlace, linkMaterial, pictures, point, radians, sunAt } from './globe.js';
import * as THREE from './three.module.min.js';

const COLOURS = { on: 0x3fdc9a, wait: 0xffbd5c, lost: 0xff6b63, off: 0x9aa9b8 };
/** Middle of the view, in degrees. */
const VIEW = { lat: 46, lon: 17 };
const HOME = { lat: 39, lon: 35 };
/** Room around the line for its glow, and the step in which its canvas grows, in pixels. */
const LINK_EDGE = 28;
const LINK_STEP = 32;
const MINUTE = 60_000;

export function createEarth({ earth, links, home, server, still, ready }) {
  const options = { antialias: true, alpha: true, powerPreference: 'low-power' };
  const ground = new THREE.WebGLRenderer({ canvas: earth, ...options });
  const wires = new THREE.WebGLRenderer({ canvas: links, ...options });
  for (const renderer of [ground, wires]) renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
  ground.outputColorSpace = THREE.LinearSRGBColorSpace;
  wires.outputColorSpace = THREE.LinearSRGBColorSpace;
  for (const canvas of [earth, links]) {
    // The graphics driver was restarted: begin again with a fresh page.
    canvas.addEventListener('webglcontextlost', (event) => event.preventDefault());
    canvas.addEventListener('webglcontextrestored', () => location.reload());
  }

  const camera = new THREE.PerspectiveCamera(18, 2, 0.1, 30);
  // Sees only the piece of the view in which the line is.
  const lens = new THREE.PerspectiveCamera();
  const { globe, uniforms, nothing } = createGround();
  const wire = new THREE.Group();
  const groundScene = new THREE.Scene().add(createStars(ground.getPixelRatio()), globe);
  const wireScene = new THREE.Scene().add(wire);
  const sun = uniforms.sun.value;
  // ---- Drawing on demand

  let width = 0;
  let height = 0;
  let visible = true;
  let dirty = true;
  let asked = 0;
  let stop = () => {};
  let last = 0;
  const wake = () => {
    if (!asked && visible) asked = requestAnimationFrame(draw);
  };
  /** The next picture of a moving line; nothing runs in between. */
  const wakeLater = () => {
    stop();
    stop = onBeat(draw);
  };
  const redraw = () => {
    dirty = true;
    wake();
  };

  const turn = { x: 0, y: 0, toX: 0, toY: 0 };
  const shown = { colour: new THREE.Color(COLOURS.wait), reach: 0, flow: 0, phase: 0 };
  let state = 'wait';
  let flow = 0;
  let homeSpot = point(HOME.lat, HOME.lon);
  let serverSpot = null;
  let line = [];
  let path = null;
  let framed = '';

  function layout() {
    width = earth.clientWidth;
    height = earth.clientHeight;
    if (!width || !height) return;
    const narrow = width < 760;
    ground.setSize(width, height, false);
    camera.aspect = width / height;
    const view = narrow ? 1.02 : Math.max(1.09, 660 / width);
    const half = Math.tan(radians(9));
    const distance = view / 2 / half + 1;
    camera.position.set(0, 0, distance);
    camera.updateProjectionMatrix();
    const across = 2 * half * distance * camera.aspect;
    for (const group of [globe, wire]) group.position.set(narrow ? 0 : across * 0.215, 0.03, 0);
    redraw();
  }

  function mark(element, spot) {
    const p = spot.clone().applyMatrix4(wire.matrixWorld).project(camera);
    const x = earth.offsetLeft + ((p.x + 1) / 2) * width;
    const y = earth.offsetTop + ((1 - p.y) / 2) * height;
    element.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px)`;
  }

  /** Put the canvas of the line just around it: a small picture is cheap to renew. */
  function frame() {
    const spots = (path ? path.getPoints(24) : [homeSpot]).map((spot) => spot.clone().applyMatrix4(wire.matrixWorld).project(camera));
    const range = (values, size) => {
      const from = Math.max(0, Math.floor((Math.min(...values) * size - LINK_EDGE) / LINK_STEP) * LINK_STEP);
      const to = Math.min(size, Math.ceil((Math.max(...values) * size + LINK_EDGE) / LINK_STEP) * LINK_STEP);
      return [from, Math.max(1, to - from)];
    };
    const [x, wide] = range(spots.map((p) => (p.x + 1) / 2), width);
    const [y, high] = range(spots.map((p) => (1 - p.y) / 2), height);
    lens.copy(camera);
    lens.setViewOffset(width, height, x, y, wide, high);
    const now = [x, y, wide, high].join();
    if (now === framed) return;
    framed = now;
    wires.setSize(wide, high, false);
    Object.assign(links.style, { left: `${earth.offsetLeft + x}px`, top: `${earth.offsetTop + y}px`, width: `${wide}px`, height: `${high}px` });
  }

  /** Move a value towards its goal; true while it still has to go. */
  function approach(value, goal, share) {
    const next = value + (goal - value) * share;
    return Math.abs(goal - next) < 0.002 ? [goal, false] : [next, true];
  }

  function draw(now) {
    asked = 0;
    stop();
    if (!visible || !width || document.hidden) return;
    const busy = shown.flow > 0 || flow > 0;
    const step = Math.min((now - last) / 1000, 0.08);
    last = now;
    const share = still.matches ? 1 : 1 - Math.exp(-step * 4.5);
    let moving = false;

    for (const axis of ['x', 'y']) {
      const goal = axis === 'x' ? turn.toX : turn.toY;
      const [value, more] = approach(turn[axis], goal, share);
      if (value !== turn[axis]) dirty = true;
      turn[axis] = value;
      moving ||= more;
    }
    if (uniforms.clouds.value !== nothing && uniforms.cloudy.value < 1) {
      uniforms.cloudy.value = Math.min(1, uniforms.cloudy.value + (still.matches ? 1 : step * 1.2));
      dirty = true;
    }
    if (dirty) {
      for (const group of [globe, wire]) {
        group.rotation.set(radians(VIEW.lat) + turn.y * 0.05, -radians(VIEW.lon) + turn.x * 0.08, 0);
        group.updateMatrixWorld();
      }
      ground.render(groundScene, camera);
      mark(home, homeSpot);
      if (serverSpot) mark(server, serverSpot);
      frame();
      moving ||= uniforms.clouds.value !== nothing && uniforms.cloudy.value < 1;
    }

    // The line: it grows while connecting, leaves when switched off, and carries
    // pulses only as long as data really flows.
    const goal = state === 'off' ? 0 : state === 'wait' ? 0.96 : 1;
    const pace = state === 'wait' && !still.matches ? step * 0.9 : share;
    const [reach, growing] = approach(shown.reach, goal, pace);
    const [stream, changing] = approach(shown.flow, state === 'on' ? flow : 0, share * 0.5);
    const colour = new THREE.Color(COLOURS[state]);
    const fading = Math.abs(shown.colour.r - colour.r) + Math.abs(shown.colour.g - colour.g) > 0.01;
    if (fading) shown.colour.lerp(colour, share);
    else shown.colour.copy(colour);
    Object.assign(shown, { reach, flow: stream });
    if (!still.matches) shown.phase += step * (0.25 + stream * 0.9);
    for (const { material } of line) {
      const u = material.uniforms;
      u.colour.value.copy(shown.colour);
      u.phase.value = shown.phase;
      u.reach.value = reach;
      u.flow.value = still.matches ? 0 : stream;
    }
    wires.render(wireScene, lens);
    dirty = false;
    if (moving) wake();
    else if (growing || changing || fading || (busy && !still.matches)) wakeLater();
  }

  function setLine() {
    for (const mesh of line) {
      wire.remove(mesh);
      mesh.geometry.dispose();
      mesh.material.dispose();
    }
    wire.clear();
    const dot = (spot, colour) => {
      const mesh = new THREE.Mesh(new THREE.CircleGeometry(0.0085, 32), new THREE.MeshBasicMaterial({ color: colour }));
      mesh.position.copy(spot).multiplyScalar(1.006);
      mesh.lookAt(spot.clone().multiplyScalar(2));
      mesh.renderOrder = 4;
      wire.add(mesh);
    };
    dot(homeSpot, 0xffffff);
    line = [];
    path = null;
    if (serverSpot && serverSpot.angleTo(homeSpot) > 0.01) {
      dot(serverSpot, 0xffffff);
      path = arc(homeSpot, serverSpot);
      line = [[0.0034, 1, 0], [0.019, 0.4, 1]].map(([radius, strength, soft]) => {
        const material = linkMaterial({ strength, soft });
        const mesh = new THREE.Mesh(new THREE.TubeGeometry(path, 96, radius, 10), material);
        mesh.renderOrder = 3;
        wire.add(mesh);
        return mesh;
      });
    }
    redraw();
  }

  function setSun() {
    const { lat, lon } = sunAt(new Date());
    sun.copy(point(lat, lon));
    redraw();
  }

  // ---- Pictures

  const picture = pictures(ground);
  Promise.all([picture('day.jpg'), picture('maps.webp')]).then(([day, maps]) => {
    uniforms.day.value = day;
    uniforms.maps.value = maps;
    redraw();
    requestAnimationFrame(ready);
  });
  addBorders(globe, 'borders.bin').then(redraw);

  const stage = earth.parentElement;
  stage.addEventListener('pointermove', (event) => {
    if (event.pointerType !== 'mouse' || still.matches) return;
    const box = stage.getBoundingClientRect();
    turn.toX = (event.clientX - box.left) / box.width - 0.5;
    turn.toY = (event.clientY - box.top) / box.height - 0.5;
    wake();
  });
  stage.addEventListener('pointerleave', () => {
    turn.toX = 0;
    turn.toY = 0;
    wake();
  });
  new ResizeObserver(layout).observe(earth);
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) setSun();
  });
  setInterval(() => document.hidden || setSun(), MINUTE);
  setSun();
  setLine();
  layout();

  return {
    setPlaces(places) {
      homeSpot = isPlace(places.home) ? point(places.home.lat, places.home.lon) : point(HOME.lat, HOME.lon);
      serverSpot = isPlace(places.server) ? point(places.server.lat, places.server.lon) : null;
      home.hidden = false;
      server.hidden = !serverSpot || state === 'off';
      setLine();
    },
    setState(next) {
      if (next === state) return;
      if (next === 'wait') shown.reach = 0;
      state = next;
      server.hidden = !serverSpot || state === 'off';
      wake();
    },
    /** Bytes a second in both directions. */
    setFlow(bytes) {
      // From nothing to full over what a page to a large download moves. The few bytes
      // with which programs keep a connection open do not count as traffic.
      const next = bytes < 1500 ? 0 : Math.min(1, 0.25 + Math.log10(bytes / 200) / 5.5);
      if (next === flow) return;
      flow = next;
      wake();
    },
    setVisible(next) {
      visible = next;
      if (next) setSun();
    },
    async setClouds(url) {
      const old = uniforms.clouds.value;
      uniforms.clouds.value = await picture(url, THREE.RedFormat); // grey: a quarter of the memory
      if (old !== nothing) old.dispose();
      redraw();
    },
    /** For measurements: how often the two canvases were drawn. */
    drawn: () => [ground.info.render.frame, wires.info.render.frame],
  };
}
