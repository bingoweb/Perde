// What both globes are made of: the earth with its light, the borders and the lines.
import * as THREE from './three.module.min.js';

export const radians = (degrees) => (degrees * Math.PI) / 180;

export function point(lat, lon, radius = 1) {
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

export const isPlace = (place) =>
  Number.isFinite(place?.lat) && Number.isFinite(place?.lon) && Math.abs(place.lat) <= 90 && Math.abs(place.lon) <= 180;

const EARTH_VERTEX = `
  varying vec3 spot, eye;
  varying float turn;
  void main() {
    spot = position;
    turn = uv.x;
    vec4 p = modelViewMatrix * vec4(position, 1.);
    eye = (vec4(-p.xyz, 0.) * modelViewMatrix).xyz;
    gl_Position = projectionMatrix * p;
  }`;

const EARTH_FRAGMENT = `
  uniform sampler2D day, maps, clouds;
  #ifdef WORLD
  uniform sampler2D lights; // finer than the rest, and in a picture of its own
  #endif
  uniform vec3 sun, moon;
  uniform float cloudy;
  varying vec3 spot, eye;
  varying float turn;
  float grain(vec2 p) { return fract(sin(dot(p, vec2(12.99, 78.23))) * 43758.5); }
  void main() {
    vec3 n = normalize(spot), v = normalize(eye);
    float lat = degrees(asin(clamp(n.y, -1., 1.)));
    #ifdef WORLD
    // Counted on past the far side: a jump in it would show as a line over the sea.
    float lon = turn * 360. - 90.;
    vec2 q = vec2((lon + 180.) / 360., (lat + 90.) / 180.);
    vec2 e = vec2(1. / 2048., 1. / 1024.) * 1.2;
    #else
    float lon = degrees(atan(n.x, n.z));
    // The pictures show 90 W to 130 E and 25 S to 90 N; the clouds the whole earth.
    vec2 q = vec2((lon + 90.) / 220., (lat + 25.) / 115.);
    vec2 e = vec2(1. / 2504., 1. / 1309.) * 1.2;
    #endif
    vec2 w = vec2((lon + 180.) / 360., (lat + 90.) / 180.);
    vec3 east = normalize(vec3(n.z, 0., -n.x)), north = cross(n, east);
    vec3 map = texture2D(maps, q).rgb;
    #ifdef WORLD
    map.r = texture2D(lights, q).r;
    #endif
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

    #ifdef WORLD
    // Lines and names must stand out from the side where it is day, too.
    c *= mix(1., .36, daylight);
    #endif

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
  uniform float wide;
  varying vec2 along;
  varying float facing;
  void main() {
    along = uv;
    vec4 p = modelViewMatrix * vec4(position + normal * wide, 1.);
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
export function arc(from, to, lift = 1) {
  const angle = from.angleTo(to);
  const points = [];
  for (let i = 0; i <= 64; i++) {
    const t = i / 64;
    const spot = from.clone().multiplyScalar(Math.sin((1 - t) * angle));
    spot.addScaledVector(to, Math.sin(t * angle)).divideScalar(Math.sin(angle));
    points.push(spot.normalize().multiplyScalar(1.003 + (0.02 + 0.22 * angle) * lift * Math.sin(Math.PI * t)));
  }
  return new THREE.CatmullRomCurve3(points);
}

/** The earth and its air. `world`: the pictures show all of it, not only the part around home. */
export function createGround(world = false) {
  const globe = new THREE.Group();
  const nothing = new THREE.DataTexture(new Uint8Array(4), 1, 1);
  nothing.needsUpdate = true;
  const uniforms = {
    day: { value: nothing },
    maps: { value: nothing },
    lights: { value: nothing },
    clouds: { value: nothing },
    sun: { value: new THREE.Vector3() },
    moon: { value: point(58, -28) },
    cloudy: { value: 0 },
  };
  globe.add(
    new THREE.Mesh(
      new THREE.SphereGeometry(1, 128, 96),
      new THREE.ShaderMaterial({ uniforms, vertexShader: EARTH_VERTEX, fragmentShader: EARTH_FRAGMENT, defines: world ? { WORLD: '' } : {} }),
    ),
    new THREE.Mesh(
      new THREE.SphereGeometry(1.085, 128, 96),
      new THREE.ShaderMaterial({ uniforms, vertexShader: EARTH_VERTEX, fragmentShader: AIR_FRAGMENT, transparent: true, side: THREE.BackSide, depthWrite: false }),
    ),
  );
  return { globe, uniforms, nothing };
}

export function createStars(ratio) {
  const spots = [];
  for (let i = 0; i < 260; i++) spots.push((((i * 0.754877) % 1) - 0.5) * 7, (((i * 0.56984) % 1) - 0.5) * 2.4, -3);
  const geometry = new THREE.BufferGeometry().setAttribute('position', new THREE.Float32BufferAttribute(spots, 3));
  const size = 1.2 * ratio;
  const stars = new THREE.Points(geometry, new THREE.PointsMaterial({ color: 0xbfd4ea, size, sizeAttenuation: false, transparent: true, opacity: 0.3, depthWrite: false }));
  stars.renderOrder = -2;
  return stars;
}

/** The line of a connection. `wide` thickens its tube. */
export function linkMaterial({ strength, soft, wide = 0 }) {
  const values = { colour: new THREE.Color(), phase: 0, reach: 0, flow: 0, strength, soft, wide };
  return new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    vertexShader: LINK_VERTEX,
    fragmentShader: LINK_FRAGMENT,
    uniforms: Object.fromEntries(Object.entries(values).map(([name, value]) => [name, { value }])),
  });
}

/** Loads pictures for one canvas. */
export function pictures(renderer) {
  const loader = new THREE.TextureLoader();
  const sharp = Math.min(8, renderer.capabilities.getMaxAnisotropy());
  return async (url, format = THREE.RGBAFormat) => {
    const texture = await loader.loadAsync(url);
    texture.format = format;
    texture.anisotropy = sharp;
    return texture;
  };
}

/** `strong`: how much clearer than on the first page. */
export function addBorders(globe, url, strong = 1) {
  return fetch(url)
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
        const lines = new THREE.LineSegments(geometry, new THREE.LineBasicMaterial({ color, opacity: opacity * strong, transparent: true, depthWrite: false }));
        lines.renderOrder = 1;
        globe.add(lines);
      }
    });
}
