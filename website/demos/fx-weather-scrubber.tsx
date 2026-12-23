// Inspired by Weather Scrubber by Praneeth Jonnala: https://memorabl.es/work/weather-scrubber
//
// When to go out? The whole day is one chart, and a finger on it takes the
// window to that hour: the sun crosses it, clouds and rain come and go, a lamp
// is lit after dark. The finger writes an animated value that the mark, the dot
// and the shader read; the words follow, on a plain panel beside the window.
//
// What to take: WINDOW draws the sky of any hour from the tables of the
// forecast. `Forecast` is the chart, the finger and the words.
import { colorScheme, createAnimatedValue, Image, mount, reduceMotion, Scroll, Shader, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";

const HOURS = 24;
const LAST = HOURS - 1;
const SUNRISE = 0.6;
const SUNSET = 14.2;

const SKY = {
  dawn: ["#6c86b6", "#d6a8a6", "#f6cfa4"],
  morning: ["#5fa4df", "#a0cdef", "#e4f0f1"],
  noon: ["#4794dc", "#89c0ec", "#daecf4"],
  grey: ["#8a9fb2", "#aabac7", "#ccd6dc"],
  rain: ["#66788b", "#8496a6", "#a5b4be"],
  clear: ["#4f9ade", "#9dcaed", "#f1ebd9"],
  gold: ["#5a7cb8", "#dfa58a", "#f8c684"],
  dusk: ["#343f72", "#82587f", "#dd8a72"],
  night: ["#101a38", "#1a2951", "#32466f"],
  deep: ["#0b1230", "#13203f", "#23355a"],
} as const;

type Hour = { sky: keyof typeof SKY; temp: number; rain: number; wind: number; cloud: number; wet: number; dark: number };
const hour = (sky: keyof typeof SKY, temp: number, rain: number, wind: number, cloud: number, wet = 0, dark = 0): Hour => ({
  sky,
  temp,
  rain,
  wind,
  cloud,
  wet,
  dark,
});

// The forecast, from six in the morning to five the next: degrees Celsius, the
// chance of rain in percent, wind in km/h, then what the window shows of it.
const DAY: Hour[] = [
  hour("dawn", 15.6, 0, 6, 0.12, 0, 0.25),
  hour("dawn", 16.8, 0, 6, 0.14),
  hour("morning", 18.9, 0, 8, 0.16),
  hour("morning", 21.2, 5, 9, 0.18),
  hour("noon", 23, 10, 11, 0.28),
  hour("noon", 24.1, 20, 13, 0.46),
  hour("grey", 23.8, 40, 16, 0.86),
  hour("rain", 21.3, 80, 21, 1, 0.8),
  hour("rain", 19.4, 95, 24, 1, 1),
  hour("rain", 19, 70, 20, 0.95, 0.75),
  hour("grey", 20.1, 30, 15, 0.7, 0.1),
  hour("clear", 21.7, 10, 12, 0.36),
  hour("clear", 22.3, 5, 10, 0.24),
  hour("gold", 21.4, 0, 9, 0.18),
  hour("dusk", 19.8, 0, 8, 0.12, 0, 0.2),
  hour("night", 18.2, 0, 7, 0.06, 0, 0.8),
  hour("night", 17.1, 0, 6, 0.05, 0, 1),
  hour("night", 16.4, 0, 6, 0, 0, 1),
  hour("deep", 15.8, 0, 5, 0, 0, 1),
  hour("deep", 15.3, 0, 5, 0, 0, 1),
  hour("deep", 14.9, 0, 5, 0, 0, 1),
  hour("deep", 14.5, 0, 5, 0, 0, 1),
  hour("deep", 14.2, 0, 5, 0, 0, 1),
  hour("night", 14, 0, 6, 0.05, 0, 0.9),
];
// From this chance on, an hour counts as rain.
const WET = 50;
const START = 3;
// How far beside the chart a finger still takes it.
const GRIP = 12;

const rgb = (hex: string): [number, number, number, number] => [
  parseInt(hex.slice(1, 3), 16) / 255,
  parseInt(hex.slice(3, 5), 16) / 255,
  parseInt(hex.slice(5, 7), 16) / 255,
  1,
];
const TABLES = {
  high: DAY.map((h) => rgb(SKY[h.sky][0])),
  middle: DAY.map((h) => rgb(SKY[h.sky][1])),
  low: DAY.map((h) => rgb(SKY[h.sky][2])),
  air: DAY.map((h): [number, number, number, number] => [h.cloud, h.wet, h.dark, 0]),
  sunrise: SUNRISE,
  sunset: SUNSET,
};

const clock = (index: number) => {
  const h = (index + 6) % 24;
  return `${h % 12 || 12} ${h < 12 ? "AM" : "PM"}`;
};
const sky = ({ rain, cloud, dark }: Hour) =>
  rain >= WET
    ? rain > 90
      ? "Heavy rain"
      : "Rain"
    : cloud > 0.6
      ? "Cloudy"
      : cloud > 0.25
        ? "Some cloud"
        : dark > 0.5
          ? "Clear night"
          : "Clear";

// What somebody about to go out asks: how long does this last?
const next = (index: number) => {
  const wet = DAY[index].rain >= WET;
  const turn = DAY.findIndex((h, i) => i > index && h.rain >= WET !== wet);
  if (wet) return turn < 0 ? "Rain until morning" : `Dry again from ${clock(turn)}`;
  return turn < 0 ? "Dry until morning" : `Dry until ${clock(turn)}`;
};

// A curve through the hours that never swings past them.
const LOW = Math.min(...DAY.map((h) => h.temp));
const HIGH = Math.max(...DAY.map((h) => h.temp));
const temperature = (t: number) => {
  const i = Math.min(LAST - 1, Math.floor(t));
  const slope = (k: number) => {
    if (k <= 0 || k >= LAST) return 0;
    const a = DAY[k].temp - DAY[k - 1].temp;
    const b = DAY[k + 1].temp - DAY[k].temp;
    return a * b <= 0 ? 0 : (2 * a * b) / (a + b);
  };
  const f = t - i;
  const [a, b] = [DAY[i].temp, DAY[i + 1].temp];
  return a * (1 + 2 * f) * (1 - f) ** 2 + slope(i) * f * (1 - f) ** 2 + b * f * f * (3 - 2 * f) + slope(i + 1) * f * f * (f - 1);
};
const STEPS = Array.from({ length: LAST * 4 + 1 }, (_, i) => i / 4);

const THEMES = {
  light: { page: "#e9e8e3", panel: "#fcfbf8", ink: "#1b2430", quiet: "#5b6673", line: "#dfe0dc", soft: "#efeeea", press: "#e3e2dd", rain: "#2f74c8", curve: "#1b2430" },
  dark: { page: "#0c0f14", panel: "#171b22", ink: "#f0f2f4", quiet: "#a2acb8", line: "#2c333d", soft: "#242a33", press: "#303844", rain: "#6aa8f0", curve: "#f0f2f4" },
};
type Theme = (typeof THEMES)["light"];

const chart = (width: number, height: number, foot: number, theme: Theme, y: (t: number) => number) => {
  const step = width / LAST;
  const line = STEPS.map((t, i) => `${i ? "L" : "M"}${(t * step).toFixed(1)} ${y(t).toFixed(1)}`).join("");
  const bars = DAY.map(({ rain }, i) => {
    if (rain < 5) return "";
    const tall = (rain / 100) * foot;
    const wide = Math.min(8, step * 0.62);
    return `<rect x="${(i * step - wide / 2).toFixed(1)}" y="${(height - tall).toFixed(1)}" width="${wide.toFixed(1)}" height="${tall.toFixed(1)}" rx="${Math.min(2, tall / 2).toFixed(1)}" fill="${theme.rain}" fill-opacity="${rain >= WET ? 0.9 : 0.4}"/>`;
  }).join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width + 12}" height="${height + 6}" viewBox="-6 0 ${width + 12} ${height + 6}"><path d="M0 ${height + 0.5}H${width}" stroke="${theme.line}"/>${bars}<path d="${line}" fill="none" stroke="${theme.curve}" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
};

const WINDOW = /* wgsl */ `
struct Uniforms {
  // For every hour: the sky from the top to the horizon, and its air (cloud,
  // rain, how dark it is).
  high: array<vec4f, ${HOURS}>,
  middle: array<vec4f, ${HOURS}>,
  low: array<vec4f, ${HOURS}>,
  air: array<vec4f, ${HOURS}>,
  hour: f32,
  // When the sun is on the horizon, in hours of the table.
  sunrise: f32,
  sunset: f32,
}

fn hash(p: vec2i) -> f32 {
  var h = bitcast<vec2u>(p) * vec2u(1597334677u, 3812015801u);
  let n = (h.x ^ h.y) * 1597334677u;
  return f32((n ^ (n >> 15u)) & 0xffffffu) / 16777215.0;
}
fn noise(p: vec2f) -> f32 {
  let i = vec2i(floor(p));
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash(i), hash(i + vec2i(1, 0)), u.x),
    mix(hash(i + vec2i(0, 1)), hash(i + vec2i(1, 1)), u.x), u.y);
}

// Lengths are parts of the window's height, x from its middle, y down from the
// top; HORIZON is where the far hills stand.
const HORIZON = 0.70;

fn arc(part: f32, half: f32) -> vec2f {
  return vec2f((part * 2.0 - 1.0) * half * 0.80, HORIZON + 0.05 - 0.56 * sin(3.14159 * part));
}

struct Now { high: vec3f, middle: vec3f, low: vec3f, air: vec3f }

fn now() -> Now {
  let h = clamp(uniforms.hour, 0.0, f32(${HOURS} - 1));
  let i = i32(min(floor(h), f32(${HOURS} - 2)));
  let t = h - f32(i);
  return Now(
    mix(uniforms.high[i], uniforms.high[i + 1], t).rgb,
    mix(uniforms.middle[i], uniforms.middle[i + 1], t).rgb,
    mix(uniforms.low[i], uniforms.low[i + 1], t).rgb,
    mix(uniforms.air[i], uniforms.air[i + 1], t).rgb);
}

fn cloud(q: vec2f, at: vec2f, size: vec2f) -> f32 {
  let p = (q - at) / size;
  let edge = (noise(q * 9.0 + at * 7.0) - 0.5) * 0.30 + (noise(q * 21.0) - 0.5) * 0.10;
  // Flat underneath, heaped above.
  let y = select(p.y, p.y * 2.2, p.y > 0.0);
  let heap = min(length(vec2f(p.x, y)), min(length(vec2f(p.x - 0.42, y - 0.12) * 1.45), length(vec2f(p.x + 0.46, y - 0.16) * 1.6)));
  return smoothstep(1.05, 0.62, heap + edge);
}

fn ridge(x: f32, seed: f32, wide: f32) -> f32 {
  return noise(vec2f(x * wide + seed, seed)) * 0.72 + noise(vec2f(x * wide * 2.3 + seed * 3.0, seed)) * 0.28;
}

fn scene(q: vec2f, half: f32, n: Now) -> vec3f {
  let px = 1.0 / (nsh.size.y * nsh.scale);
  let up = clamp(q.y / HORIZON, 0.0, 1.0);
  var c = mix(mix(n.high, n.middle, smoothstep(0.0, 0.62, up)), n.low, smoothstep(0.45, 1.0, up));
  let clear = 1.0 - n.air.x;
  let dark = n.air.z;

  // Still stars.
  if (dark > 0.02) {
    let cell = vec2f(q.x + 9.0, q.y) * 26.0;
    let id = vec2i(floor(cell));
    let spot = length(fract(cell) - 0.2 - 0.6 * vec2f(hash(id + 17), hash(id + 41))) / 26.0;
    let r = hash(id);
    c += vec3f(0.85, 0.90, 1.0) * smoothstep(0.0026 * (0.5 + r), 0.0006, spot) * step(0.80, r) * dark * clear * smoothstep(0.62, 0.30, q.y);
  }

  // The sun along its path, and the moon along the same one after it.
  let day = (uniforms.hour - uniforms.sunrise) / (uniforms.sunset - uniforms.sunrise);
  let sun = arc(day, half);
  let d = length(q - sun);
  if (day > -0.10 && day < 1.10) {
    let height = clamp(sin(3.14159 * day), 0.0, 1.0);
    let warm = mix(vec3f(1.0, 0.72, 0.44), vec3f(1.0, 0.97, 0.88), smoothstep(0.05, 0.6, height));
    c = mix(c, warm, (0.55 * exp(-d / 0.09) + 0.25 * exp(-d / 0.30)) * clear);
    c = mix(c, mix(warm, vec3f(1.0), 0.55), smoothstep(0.052 + px, 0.052 - px, d) * smoothstep(0.75, 0.25, n.air.x));
  }
  let night = (uniforms.hour - uniforms.sunset - 0.6) / 10.5;
  if (night > -0.05) {
    let moon = arc(clamp(night, -0.1, 1.0), half);
    let e = length(q - moon);
    c = mix(c, vec3f(0.80, 0.86, 1.0), 0.22 * exp(-e / 0.12) * dark);
    let shade = smoothstep(0.040 - px, 0.040 + px, length(q - moon + vec2f(0.017, 0.010)));
    c = mix(c, vec3f(0.96, 0.96, 0.92), smoothstep(0.040 + px, 0.040 - px, e) * shade * dark);
  }

  // Clouds go by as the hours do.
  if (n.air.x > 0.01) {
    let lit = mix(n.low, vec3f(1.0), 0.55 - 0.42 * n.air.y);
    let under = mix(n.middle, lit, 0.35);
    c = mix(c, mix(n.middle, n.low, 0.4), smoothstep(0.45, 1.0, n.air.x) * 0.75);
    for (var k = 0; k < 7; k++) {
      let r = hash(vec2i(k, 7));
      let size = vec2f(0.24 + 0.16 * r, 0.075 + 0.045 * r);
      let span = 2.0 * half + 1.2;
      let x = (f32(k) * 0.618 * span + 40.0 * span - uniforms.hour * (0.10 + 0.05 * r)) % span - span * 0.5;
      let y = 0.12 + 0.40 * fract(f32(k) * 0.37 + 0.1);
      let body = cloud(q, vec2f(x, y), size) * smoothstep(f32(k) * 0.11, f32(k) * 0.11 + 0.18, n.air.x);
      c = mix(c, mix(lit, under, smoothstep(y - size.y * 0.7, y + size.y * 0.5, q.y)), body * 0.92);
    }
  }

  // Three rows of hills, each nearer one less in the haze.
  let light = clamp(dot(n.low, vec3f(0.30, 0.50, 0.20)), 0.0, 1.0);
  for (var k = 0; k < 3; k++) {
    if (k == 2) { c = house(c, q, half, light, dark, px); }
    let f = f32(k);
    let top = HORIZON + f * 0.085 + 0.03 - 0.095 * (1.0 - 0.12 * f) * ridge(q.x + 4.0, 3.7 + f * 11.0, 1.5 + 0.35 * f);
    let green = mix(vec3f(0.44, 0.60, 0.50), vec3f(0.22, 0.40, 0.33), f * 0.5) * mix(0.16, 1.08, smoothstep(0.12, 0.9, light));
    let hill = mix(green, n.low, 0.52 - 0.23 * f);
    let along = smoothstep(top + 0.16, top, q.y) * 0.10;
    c = mix(c, mix(hill, n.low, along), smoothstep(top - px, top + px, q.y));
  }

  return c;
}

// A house behind the nearest hill; its window is lit while it is dark.
fn house(under: vec3f, q: vec2f, half: f32, light: f32, dark: f32, px: f32) -> vec3f {
  var c = under;
  let h = q - vec2f(half * 0.44, 0.858);
  let wall = max(abs(h.x) - 0.036, abs(h.y + 0.005) - 0.036);
  let roof = max((abs(h.x) * 0.70 - (h.y + 0.071)) * 0.8, h.y + 0.040);
  let near = mix(vec3f(0.93, 0.89, 0.82), vec3f(0.10, 0.12, 0.19), smoothstep(0.75, 0.22, light));
  c = mix(c, near, smoothstep(px, -px, wall));
  c = mix(c, mix(vec3f(0.62, 0.33, 0.27), vec3f(0.07, 0.08, 0.14), smoothstep(0.75, 0.22, light)), smoothstep(px, -px, roof));
  let pane = max(abs(h.x + 0.012) - 0.0075, abs(h.y + 0.020) - 0.0095);
  let lamp = smoothstep(0.30, 0.75, dark);
  c = mix(c, mix(near * 0.55, vec3f(1.0, 0.80, 0.46), lamp), smoothstep(px, -px, pane));
  c += vec3f(1.0, 0.66, 0.30) * 0.16 * lamp * exp(-max(pane, 0.0) / 0.022);
  let crown = h - vec2f(-0.082, -0.052);
  let tree = min(length(crown * vec2f(1.0, 0.74)) - 0.033, max(abs(crown.x) - 0.003, abs(crown.y - 0.050) - 0.030));
  c = mix(c, mix(vec3f(0.17, 0.34, 0.27), vec3f(0.06, 0.08, 0.13), smoothstep(0.75, 0.22, light)), smoothstep(px, -px, tree));
  return c;
}

// Rain on the window: a drop turns the picture behind it over, as a lens does.
// Where it looks instead, how much of a drop is here, and its light.
fn bead(p: vec2f, r: f32) -> vec3f {
  let d = length(p) / r;
  if (d >= 1.0) { return vec3f(0.0); }
  let bulge = 1.0 - sqrt(1.0 - d * d * 0.96);
  return vec3f(-p * (1.4 + 3.9 * bulge), smoothstep(1.0, 0.72, d));
}

fn rain(q: vec2f, amount: f32) -> vec4f {
  var got = vec3f(0.0);
  var place = vec2f(0.0);
  for (var k = 0; k < 2; k++) {
    let s = 17.0 + 21.0 * f32(k);
    let g = q / s + f32(k) * 7.3;
    let id = vec2i(floor(g)) + vec2i(k * 131, k * 57);
    let life = nsh.time * (0.03 + 0.04 * hash(id + 71)) + hash(id) * 9.0;
    let turn = i32(floor(life));
    let age = fract(life);
    if (hash(id + vec2i(turn * 7, 23)) > amount * 0.25) { continue; }
    let spot = vec2f(hash(id + vec2i(turn, 5)), hash(id + vec2i(turn, 9))) * 0.62 + 0.19;
    let size = s * mix(0.08, 0.17, hash(id + vec2i(turn, 13))) * smoothstep(0.0, 0.03, age) * smoothstep(1.0, 0.75, age);
    if (size < 0.4) { continue; }
    let o = (fract(g) - spot) * s;
    let b = bead(o, size);
    if (b.z > got.z) { got = b; place = o / size; }
  }
  // A few grow heavy and run, a little at a time, leaving beads behind.
  let lane = floor(q.x / 56.0);
  let id = vec2i(i32(lane), 300);
  let run = nsh.time * (0.035 + 0.03 * hash(id + 3)) + hash(id) * 5.0;
  let n = i32(floor(run));
  if (hash(id + vec2i(n, 0)) < amount * 0.6) {
    let t = fract(run);
    let y = -30.0 + (t + 0.028 * sin(t * 44.0)) * (nsh.size.y + 260.0);
    let x = (lane + 0.30 + 0.4 * hash(id + vec2i(n, 9))) * 56.0 + 4.0 * sin(q.y * 0.045 + f32(n));
    let size = 3.4 + 2.2 * hash(id + vec2i(n, 4));
    let o = vec2f(q.x - x, (q.y - y) * select(0.62, 0.92, q.y > y));
    let head = bead(o, size);
    if (head.z > got.z) { got = head; place = o / size; }
    let behind = y - q.y;
    if (behind > size && behind < 190.0) {
      let i = floor(q.y / 11.0);
      let small = size * 0.42 * hash(vec2i(i32(i), id.x * 7 + n)) * smoothstep(190.0, 30.0, behind);
      let c = vec2f(o.x, q.y - (i + 0.5) * 11.0);
      if (small > 0.4) {
        let b = bead(c, small);
        if (b.z > got.z) { got = b; place = c / small; }
      }
    }
  }
  return vec4f(got, smoothstep(0.52, 0.12, length(place - vec2f(-0.30, -0.42))) * got.z);
}

fn shade(uv: vec2f) -> vec4f {
  let at = uv * nsh.size;
  let half = 0.5 * nsh.size.x / nsh.size.y;
  let n = now();
  var look = at;
  var drop = vec4f(0.0);
  if (n.air.y > 0.01) {
    drop = rain(at, n.air.y);
    look += drop.xy;
  }
  var c = scene(vec2f((look.x - nsh.size.x * 0.5) / nsh.size.y, look.y / nsh.size.y), half, n);
  c = c * (1.0 - 0.16 * drop.z) + vec3f(0.42) * drop.w;
  return vec4f(c + (hash(vec2i(at * nsh.scale)) - 0.5) / 200.0, 1.0);
}
`;

const FOCUS = { outlineStyle: "solid", outlineWidth: 2, outlineColor: "#2f74c8", outlineOffset: 2 } as const;

function Chip(props: { label: string; text: string; theme: Theme; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      onPress={props.onPress}
      hitSlop={6}
      style={{
        height: 34,
        minWidth: 40,
        paddingLeft: 12,
        paddingRight: 12,
        borderRadius: 17,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.theme.soft,
        transitionProperty: "transform, colors",
        transitionDuration: 120,
      }}
      hoverStyle={{ backgroundColor: props.theme.press }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
    >
      <Text style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: props.theme.ink }}>{props.text}</Text>
    </Button>
  );
}

/** The hour one looks at, and the units. */
function createView() {
  return { at: signal(START), imperial: signal(false) };
}

function Forecast(props: { width: number; height: number; theme: Theme; view: ReturnType<typeof createView> }) {
  const { width: W, height: H, theme } = props;
  const { at, imperial } = props.view;
  // Side by side where there is room, else the window over the panel.
  const wide = W >= 720;
  const card = wide
    ? { width: Math.min(1120, W >= 900 ? W - 80 : W), height: Math.min(660, W >= 900 ? H - 80 : H) }
    : { width: W, height: H };
  const panelWidth = wide ? Math.min(440, card.width * 0.48) : W;
  const panelHeight = wide ? card.height : Math.min(432, H * 0.66);
  const view = wide ? { width: card.width - panelWidth, height: card.height } : { width: W, height: H - panelHeight + 24 };
  const pad = wide ? 32 : 24;

  // The chart: hours along it, the finger's place on it in points.
  const width = panelWidth - pad * 2;
  const roomy = wide && card.height > 560;
  const height = roomy ? 210 : 132;
  const foot = roomy ? 56 : 34;
  const step = width / LAST;
  const y = (t: number) => 34 + (1 - (temperature(t) - LOW) / (HIGH - LOW)) * (height - foot - 48);
  const x = createAnimatedValue(at() * step);
  const ends = { extrapolate: "clamp" } as const;
  const along = x.interpolate({ inputRange: [0, width], outputRange: [0, LAST], ...ends });
  const mark = x.interpolate({ inputRange: [0, width], outputRange: [0, width], ...ends });
  const dot = x.interpolate({ inputRange: STEPS.map((t) => t * step), outputRange: STEPS.map(y), ...ends });
  const tag = x.interpolate({ inputRange: [0, 24, width - 24, width], outputRange: [0, 0, width - 48, width - 48], ...ends });

  // The window, the mark and the dot follow the finger by themselves; the words
  // change when it comes to another hour.
  let aim = at();
  const read = (value: number) => {
    aim = Math.min(LAST, Math.max(0, Math.round(value / step)));
    at.set(aim);
  };
  const go = (index: number) => {
    read(index * step);
    if (reduceMotion()) x.set(aim * step);
    else x.spring(aim * step, { stiffness: 260, damping: 32 });
  };
  const place = (value: number) => {
    x.set(Math.min(width, Math.max(0, value)));
    read(value);
  };
  let panning = false;
  const lift = () => {
    if (!panning) go(aim);
  };

  const now = () => DAY[at()];
  const degrees = (c: number) => `${Math.round(imperial() ? c * 1.8 + 32 : c)}°`;
  const wind = (km: number) => (imperial() ? `${Math.round(km / 1.609)} mph` : `${km} km/h`);
  // Only rain moves on its own: without it the window stands still.
  const wet = () => [at() - 1, at(), at() + 1].some((h) => (DAY[h]?.wet ?? 0) > 0);

  return (
    <View style={{ width: W, height: H, alignItems: "center", justifyContent: "center", backgroundColor: theme.page }}>
      <View
        style={{
          width: card.width,
          height: card.height,
          borderRadius: W >= 900 ? 28 : 0,
          overflow: "hidden",
          backgroundColor: theme.panel,
          ...(W >= 900 ? { boxShadow: "0 24px 60px rgba(20,28,40,0.14)" } : {}),
        }}
      >
        <Shader
          source={WINDOW}
          uniforms={{ ...TABLES, hour: along }}
          paused={reduceMotion() || !wet()}
          accessibilityElementsHidden
          style={{ position: "absolute", left: 0, top: 0, width: view.width, height: view.height, backgroundColor: SKY[DAY[START].sky][1] }}
        />
        <View
          style={{
            position: "absolute",
            right: 0,
            bottom: 0,
            width: panelWidth,
            height: panelHeight,
            paddingLeft: pad,
            paddingRight: pad,
            paddingTop: wide ? 30 : 22,
            paddingBottom: wide ? 30 : 24,
            justifyContent: "space-between",
            backgroundColor: theme.panel,
            borderTopLeftRadius: wide ? 0 : 24,
            borderTopRightRadius: wide ? 0 : 24,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", height: 34 }}>
            <Text role="header" style={{ fontSize: 17, lineHeight: 22, fontWeight: "600", color: theme.ink }}>Lisbon</Text>
            <View style={{ flexDirection: "row", gap: 8 }}>
              <If when={at() !== START}>
                <Chip label="Back to now" text="Now" theme={theme} onPress={() => go(START)} />
              </If>
              <Chip
                label={imperial() ? "Show degrees Celsius" : "Show degrees Fahrenheit"}
                text={imperial() ? "°C" : "°F"}
                theme={theme}
                onPress={() => imperial.set(!imperial())}
              />
            </View>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 18 }}>
            <Text
              style={{
                width: roomy ? 142 : 118,
                fontSize: roomy ? 84 : 68,
                lineHeight: roomy ? 92 : 74,
                fontWeight: "300",
                letterSpacing: -2,
                color: theme.ink,
                fontVariant: ["tabular-nums"],
              }}
            >
              {degrees(now().temp)}
            </Text>
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={{ fontSize: 17, lineHeight: 23, fontWeight: "600", color: theme.ink }}>{sky(now())}</Text>
              <Text style={{ fontSize: 15, lineHeight: 21, color: theme.quiet }}>{next(at())}</Text>
            </View>
          </View>

          <View
            testID="hours"
            role="adjustable"
            accessibilityLabel="Hour of the day"
            accessibilityValue={{
              min: 0,
              max: LAST,
              now: at(),
              text: `${clock(at())}, ${degrees(now().temp)}, ${sky(now())}. ${next(at())}`,
            }}
            accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
            onAccessibilityAction={({ actionName }) => go(aim + (actionName === "increment" ? 1 : -1))}
            focusable
            onKeyDown={({ key }) => {
              const to = {
                ArrowRight: aim + 1,
                ArrowUp: aim + 1,
                ArrowLeft: aim - 1,
                ArrowDown: aim - 1,
                PageUp: aim + 6,
                PageDown: aim - 6,
                Home: 0,
                End: LAST,
              }[key];
              if (to !== undefined) go(to);
            }}
            pan={{ x }}
            panActivation={{ activeOffsetX: 1, failOffsetY: 14 }}
            onTouchStart={(e) => place(e.locationX - GRIP)}
            onTouchMove={(e) => read(e.locationX - GRIP)}
            onTouchEnd={lift}
            onTouchCancel={lift}
            onPanStart={() => {
              panning = true;
            }}
            onPanEnd={(e) => {
              panning = false;
              go(Math.round((e.value?.x ?? aim * step) / step));
            }}
            style={{ marginLeft: -GRIP, marginRight: -GRIP, borderRadius: 12, height: height + 30, cursor: "pointer" }}
            focusVisibleStyle={{ ...FOCUS, outlineOffset: 0 }}
          >
            <Image
              accessibilityElementsHidden
              src={chart(width, height, foot, theme, y)}
              style={{ position: "absolute", left: GRIP - 6, top: 0, width: width + 12, height: height + 6, pointerEvents: "none" }}
            />
            <Each of={[0, 6, 12, 18, LAST]}>
              {(h) => (
                <Text
                  accessibilityElementsHidden
                  style={{
                    position: "absolute",
                    left: GRIP + h() * step - (h() === 0 ? 0 : h() === LAST ? 48 : 24),
                    top: height + 9,
                    width: 48,
                    textAlign: h() === 0 ? "left" : h() === LAST ? "right" : "center",
                    fontSize: 12,
                    lineHeight: 16,
                    color: theme.quiet,
                    pointerEvents: "none",
                  }}
                >
                  {clock(h())}
                </Text>
              )}
            </Each>
            <View
              style={{
                position: "absolute",
                left: GRIP - 0.75,
                top: 24,
                width: 1.5,
                height: height - 24,
                backgroundColor: theme.ink,
                opacity: 0.28,
                translate: [mark, 0],
                pointerEvents: "none",
              }}
            />
            <View
              style={{
                position: "absolute",
                left: GRIP - 8,
                top: -8,
                width: 16,
                height: 16,
                borderRadius: 8,
                borderWidth: 3,
                borderColor: theme.panel,
                backgroundColor: theme.ink,
                translate: [mark, dot],
                pointerEvents: "none",
              }}
            />
            <View
              style={{
                position: "absolute",
                left: GRIP,
                top: 0,
                width: 48,
                height: 22,
                borderRadius: 11,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: theme.ink,
                translate: [tag, 0],
                pointerEvents: "none",
              }}
            >
              <Text
                accessibilityElementsHidden
                allowFontScaling={false}
                style={{ fontSize: 12, lineHeight: 16, fontWeight: "600", color: theme.panel }}
              >
                {clock(at())}
              </Text>
            </View>
          </View>

          <View style={{ flexDirection: "row", gap: 24 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <View style={{ width: 8, height: 8, borderRadius: 2, backgroundColor: theme.rain }} />
              <Text style={{ fontSize: 14, lineHeight: 20, color: theme.quiet }}>{`Rain ${now().rain}%`}</Text>
            </View>
            <Text style={{ fontSize: 14, lineHeight: 20, color: theme.quiet }}>{`Wind ${wind(now().wind)}`}</Text>
          </View>
        </View>
      </View>
    </View>
  );
}

function App() {
  // Made here, not in `Forecast`, which is laid out anew with the window.
  const view = createView();
  /** Below this the panel's figures would no longer fit: the page scrolls instead. */
  const tall = (size: { width: number; height: number }) => Math.max(size.height, size.width >= 720 ? 460 : 480);
  return (
    <Scroll style={{ flex: 1 }}>
      <Each of={[windowSize()]} key={(size) => `${size.width}x${size.height}`}>
        {(size) => (
          <Forecast view={view} width={size().width} height={tall(size())} theme={THEMES[colorScheme() === "dark" ? "dark" : "light"]} />
        )}
      </Each>
    </Scroll>
  );
}

mount(App);
