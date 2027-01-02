// The globe. The earth itself changes slowly (the sun moves, clouds arrive, the pointer
// turns it a little), so it is drawn only when one of these happened. The line with the
// traffic has a canvas of its own, drawn while data flows or the state changes.
import { onBeat } from './beat.js';
import * as THREE from './three.module.min.js';

const COLOURS = { on: 0x3fdc9a, wait: 0xffbd5c, lost: 0xff6b63, off: 0x9aa9b8 };
/** Middle of the view, in degrees. */
const VIEW = { lat: 46, lon: 17 };
const HOME = { lat: 39, lon: 35 };
/** Room around the line for its glow, and the step in which its canvas grows, in pixels. */
const LINK_EDGE = 28;
const LINK_STEP = 32;
const MINUTE = 60_000;

const radians = (degrees) => (degrees * Math.PI) / 180;

function point(lat, lon, radius = 1) {
  const a = radians(lat);
  const b = radians(lon);
  return new THREE.Vector3(Math.cos(a) * Math.sin(b), Math.sin(a), Math.cos(a) * Math.cos(b)).multiplyScalar(radius);
}

/** Where the sun stands overhead, good to a fraction of a degree. */
export function sunAt(date) {
  const day = (date - Date.UTC(date.getUTCFullYear(), 0, 0)) / 86_400_000;
  const lat = -23.44 * Math.cos((2 * Math.PI * (day + 10)) / 365.24);
  const b = (2 * Math.PI * (day - 81)) / 364;
  const equation = 9.87 * Math.sin(2 * b) - 7.53 * Math.cos(b) - 1.5 * Math.sin(b);
  const hours = date.getUTCHours() + date.getUTCMinutes() / 60 + equation / 60;
  return { lat, lon: -15 * (hours - 12) };
}

const isPlace = (place) =>
  Number.isFinite(place?.lat) && Number.isFinite(place?.lon) && Math.abs(place.lat) <= 90 && Math.abs(place.lon) <= 180;

const EARTH_VERTEX = `
  varying vec3 spot, eye;
  void main() {
    spot = position;
    vec4 p = modelViewMatrix * vec4(position, 1.);
    eye = (vec4(-p.xyz, 0.) * modelViewMatrix).xyz;
    gl_Position = projectionMatrix * p;
  }`;

const EARTH_FRAGMENT = `
  uniform sampler2D day, maps, clouds;
  uniform vec3 sun, moon;
  uniform float cloudy;
  varying vec3 spot, eye;
  float grain(vec2 p) { return fract(sin(dot(p, vec2(12.99, 78.23))) * 43758.5); }
  void main() {
    vec3 n = normalize(spot), v = normalize(eye);
    float lon = degrees(atan(n.x, n.z)), lat = degrees(asin(clamp(n.y, -1., 1.)));
    // The pictures show 90 W to 130 E and 25 S to 90 N; the clouds the whole earth.
    vec2 q = vec2((lon + 90.) / 220., (lat + 25.) / 115.);
    vec2 w = vec2((lon + 180.) / 360., (lat + 90.) / 180.);
    vec3 east = normalize(vec3(n.z, 0., -n.x)), north = cross(n, east);
    vec2 e = vec2(1. / 2504., 1. / 1309.) * 1.2;
    vec3 map = texture2D(maps, q).rgb;
    float dx = texture2D(maps, q + vec2(e.x, 0.)).b - texture2D(maps, q - vec2(e.x, 0.)).b;
    float dy = texture2D(maps, q + vec2(0., e.y)).b - texture2D(maps, q - vec2(0., e.y)).b;
    float water = smoothstep(.35, .75, map.g);
    vec3 hill = normalize(n - (east * dx + north * dy) * 2.6 * (1. - water));

    vec3 ground = pow(texture2D(day, q).rgb, vec3(2.2));
    ground = mix(ground * 1.25, ground * .55 + vec3(0., .006, .016), water);
    float high = dot(n, sun), daylight = smoothstep(-.10, .12, high);
    float lit = max(dot(hill, sun), 0.) * smoothstep(-.06, .08, high), moonlit = max(dot(hill, moon), 0.);
    vec2 toSun = vec2(dot(sun, east) / 360., dot(sun, north) / 180.);
    float cover = smoothstep(.66, 1., texture2D(clouds, w).r) * .86 * cloudy;
    float shade = smoothstep(.66, 1., texture2D(clouds, w - toSun * .8).r) * .55 * cloudy;

    vec3 c = ground * (lit * 2.6 * (1. - shade) + vec3(.030, .044, .075) * moonlit * 1.9 + vec3(.0035, .005, .009));
    c += water * (pow(max(dot(reflect(-sun, n), v), 0.), 60.) * vec3(1., .86, .66) * .8 * daylight
      + pow(max(dot(reflect(-moon, n), v), 0.), 26.) * vec3(.16, .23, .36) * .045 * (1. - daylight));
    vec3 cloud = vec3(max(high, 0.) * 1.15 * smoothstep(-.06, .1, high)) + vec3(.030, .040, .062) * (moonlit * .8 + .08)
      + vec3(.60, .24, .09) * exp(-pow((high - .035) * 20., 2.)) * .30;
    c = mix(c, cloud, cover * mix(.72, .92, daylight));
    float city = pow(map.r, 1.15);
    c += mix(vec3(1., .56, .24), vec3(1., .84, .62), city) * city * 6.5 * (1. - daylight) * (1. - cover * .5);

    float rim = pow(1. - max(dot(n, v), 0.), 3.2);
    vec3 air = mix(vec3(.035, .085, .19), vec3(.22, .50, 1.), smoothstep(-.25, .35, high));
    air = mix(air, vec3(.85, .36, .13), exp(-pow((high + .01) * 13., 2.)) * .55);
    c = c * (1. - rim * .5) + air * (rim * mix(.30, 1.05, smoothstep(-.12, .25, high)) + mix(.003, .016, daylight));
    c = (c * (2.51 * c + .03)) / (c * (2.43 * c + .59) + .14);
    c = pow(clamp(c, 0., 1.), vec3(1. / 2.2)) + (grain(gl_FragCoord.xy) - .5) * .012;
    gl_FragColor = vec4(c, 1.);
  }`;

const AIR_FRAGMENT = `
  uniform vec3 sun;
  varying vec3 spot, eye;
  void main() {
    vec3 n = normalize(spot);
    float f = clamp(-dot(n, normalize(eye)) / .39, 0., 1.), high = dot(n, sun), daylight = smoothstep(-.35, .25, high);
    vec3 c = mix(vec3(.13, .28, .55), vec3(.38, .68, 1.), daylight);
    c = mix(c, vec3(1., .55, .28), exp(-pow((high + .02) * 11., 2.)) * .55);
    gl_FragColor = vec4(c, pow(f, 4.2) * mix(.30, .85, daylight));
  }`;

const LINK_VERTEX = `
  varying vec2 along;
  varying float facing;
  void main() {
    along = uv;
    vec4 p = modelViewMatrix * vec4(position, 1.);
    facing = pow(max(dot(normalize(normalMatrix * normal), normalize(-p.xyz)), 0.), 1.6);
    gl_Position = projectionMatrix * p;
  }`;

const LINK_FRAGMENT = `
  uniform vec3 colour;
  uniform float phase, reach, strength, flow, soft;
  varying vec2 along;
  varying float facing;
  void main() {
    if (along.x > reach) discard;
    float there = pow(fract(along.x * 2. - phase), 9.), back = pow(fract(-along.x * 2. - phase * .8 + .37), 14.) * .7;
    float pulse = (there + back) * flow, ends = smoothstep(0., .03, along.x) * smoothstep(1., .97, along.x);
    gl_FragColor = vec4(mix(colour, vec3(1.), pulse * .8), strength * (.42 + .58 * pulse) * mix(1., facing, soft) * mix(.5, 1., ends));
  }`;

/** A great circle between two places, lifted off the ground in the middle. */
function arc(from, to) {
  const angle = from.angleTo(to);
  const points = [];
  for (let i = 0; i <= 64; i++) {
    const t = i / 64;
    const spot = from.clone().multiplyScalar(Math.sin((1 - t) * angle));
    spot.addScaledVector(to, Math.sin(t * angle)).divideScalar(Math.sin(angle));
    points.push(spot.normalize().multiplyScalar(1.003 + (0.02 + 0.22 * angle) * Math.sin(Math.PI * t)));
  }
  return new THREE.CatmullRomCurve3(points);
}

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
  const globe = new THREE.Group();
  const wire = new THREE.Group();
  const groundScene = new THREE.Scene().add(globe);
  const wireScene = new THREE.Scene().add(wire);
  const sun = new THREE.Vector3();
  const nothing = new THREE.DataTexture(new Uint8Array(4), 1, 1);
  nothing.needsUpdate = true;
  const uniforms = {
    day: { value: nothing },
    maps: { value: nothing },
    clouds: { value: nothing },
    sun: { value: sun },
    moon: { value: point(58, -28) },
    cloudy: { value: 0 },
  };
  globe.add(
    new THREE.Mesh(
      new THREE.SphereGeometry(1, 128, 96),
      new THREE.ShaderMaterial({ uniforms, vertexShader: EARTH_VERTEX, fragmentShader: EARTH_FRAGMENT }),
    ),
    new THREE.Mesh(
      new THREE.SphereGeometry(1.085, 128, 96),
      new THREE.ShaderMaterial({ uniforms, vertexShader: EARTH_VERTEX, fragmentShader: AIR_FRAGMENT, transparent: true, side: THREE.BackSide, depthWrite: false }),
    ),
  );
  {
    const spots = [];
    for (let i = 0; i < 260; i++) spots.push((((i * 0.754877) % 1) - 0.5) * 7, (((i * 0.56984) % 1) - 0.5) * 2.4, -3);
    const geometry = new THREE.BufferGeometry().setAttribute('position', new THREE.Float32BufferAttribute(spots, 3));
    const size = 1.2 * ground.getPixelRatio();
    const stars = new THREE.Points(geometry, new THREE.PointsMaterial({ color: 0xbfd4ea, size, sizeAttenuation: false, transparent: true, opacity: 0.3, depthWrite: false }));
    stars.renderOrder = -2;
    groundScene.add(stars);
  }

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
        const values = { colour: new THREE.Color(), phase: 0, reach: 0, flow: 0, strength, soft };
        const material = new THREE.ShaderMaterial({
          transparent: true,
          depthWrite: false,
          vertexShader: LINK_VERTEX,
          fragmentShader: LINK_FRAGMENT,
          uniforms: Object.fromEntries(Object.entries(values).map(([name, value]) => [name, { value }])),
        });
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

  const loader = new THREE.TextureLoader();
  const sharp = Math.min(8, ground.capabilities.getMaxAnisotropy());
  const picture = async (url, format = THREE.RGBAFormat) => {
    const texture = await loader.loadAsync(url);
    texture.format = format;
    texture.anisotropy = sharp;
    return texture;
  };
  Promise.all([picture('day.jpg'), picture('maps.png')]).then(([day, maps]) => {
    uniforms.day.value = day;
    uniforms.maps.value = maps;
    redraw();
    requestAnimationFrame(ready);
  });
  fetch('borders.bin')
    .then((response) => response.arrayBuffer())
    .then((buffer) => {
      const all = new Int16Array(buffer);
      const parts = [
        [all.subarray(2, 2 + all[0]), 0xb8cfe6, 0.13],
        [all.subarray(2 + all[0], 2 + all[0] + all[1]), 0xe4f0fb, 0.42],
      ];
      for (const [numbers, color, opacity] of parts) {
        const spots = [];
        // Each border: a mark, the number of points, then latitude and longitude.
        for (let i = 0; i < numbers.length; ) {
          const count = numbers[i + 1];
          i += 2;
          for (let j = 0; j < count - 1; j++) {
            for (const k of [j, j + 1]) spots.push(...point(numbers[i + k * 2] / 100, numbers[i + k * 2 + 1] / 100, 1.0008));
          }
          i += count * 2;
        }
        const geometry = new THREE.BufferGeometry().setAttribute('position', new THREE.Float32BufferAttribute(spots, 3));
        const lines = new THREE.LineSegments(geometry, new THREE.LineBasicMaterial({ color, opacity, transparent: true, depthWrite: false }));
        lines.renderOrder = 1;
        globe.add(lines);
      }
      redraw();
    });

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
