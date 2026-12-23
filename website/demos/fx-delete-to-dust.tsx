import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  Easing,
  mount,
  reduceMotion,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Slider } from "nsh/base";
import { Icon, Segmented, sliderFill, sliderLook } from "./palette";

// A photo that is deleted for real: it breaks into grains that the wind takes,
// or burns away from an edge. `ShaderEffect` draws the card, an ordinary view,
// through a shader; one animated `progress` runs it, so Undo plays the same
// change backwards from wherever it is.
//
// Inspired by Delete a Photo and It Disintegrates into Dust: https://kitesmotion.com/a/delete-a-photo-and-it-disintegrates-into-dust-201649

/** How far beyond the card grains and embers fly. */
const PAD = 130;

// What both ways share, their uniforms too: switching sets no value the other lacks.
const COMMON = /* wgsl */ `
struct Uniforms { grain: f32, drift: f32, rough: f32, glow: f32 }
fn hash(p: vec2f, seed: u32) -> f32 {
  let q = bitcast<vec2u>(vec2i(floor(p)));
  var h = q.x * 0x9E3779B1u ^ q.y * 0x85EBCA77u ^ seed * 0xC2B2AE3Du;
  h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
  h = (h ^ (h >> 12u)) * 0x297A2D39u;
  return f32((h ^ (h >> 15u)) >> 8u) / 16777216.0;
}

fn noise(p: vec2f, seed: u32) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  let top = mix(hash(i, seed), hash(i + vec2f(1.0, 0.0), seed), s.x);
  let low = mix(hash(i + vec2f(0.0, 1.0), seed), hash(i + vec2f(1.0, 1.0), seed), s.x);
  return mix(top, low, s.y);
}

// Fades what flies out before the end of what the shader may draw.
fn margin(p: vec2f) -> f32 {
  let out = max(max(-p, p - nsh.size), vec2f(0.0));
  return 1.0 - smoothstep(nsh.overflow * 0.55, nsh.overflow * 0.98, max(out.x, out.y));
}
`;

// The card is a grid of grains, dealt out to LAYERS sheets by chance. Each sheet
// drifts its own way, so a point asks each one: which grain of yours is over me
// now? A sheet's drift has a closed form that can be turned around, and nothing
// is simulated or stored per grain.
const DUST = /* wgsl */ `
const LAYERS = 14;
const WIND = vec2f(0.894, -0.447);
${COMMON}
fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  if (nsh.progress <= 0.0) { return sample_content(uv); }
  // The wind's front crosses the card from its top right corner.
  let far = dot(vec2f(nsh.size.x, 0.0), WIND);
  let span = far - dot(vec2f(0.0, nsh.size.y), WIND);
  let width = span * 0.75;
  let ragged = (noise(p / 34.0, 5u) - 0.5) * 50.0 + (noise(p / 9.0, 6u) - 0.5) * 16.0;
  let front = nsh.progress * (span + width * 1.5 + 60.0) - 45.0 - (far - dot(p, WIND)) + ragged;
  if (front < -36.0) { return sample_content(uv); }

  var out = vec4f(0.0);
  for (var i = 0; i < LAYERS; i++) {
    let one = vec2f(f32(i), 7.0);
    let turn = (hash(one, 1u) - 0.5) * 1.5;
    let way = vec2f(WIND.x * cos(turn) - WIND.y * sin(turn), WIND.x * sin(turn) + WIND.y * cos(turn));
    let reach = uniforms.drift * (0.35 + 1.1 * hash(one, 2u));
    // A grain goes reach * age^2 along its way, and its age grows with how long
    // the front has passed it: solved for the age of the grain that is here.
    let since = front - 34.0 * hash(one, 3u);
    let k = reach * dot(way, WIND);
    var age = 0.0;
    if (since > 0.0) { age = (sqrt(width * width + 4.0 * k * since) - width) / (2.0 * k); }
    let side = vec2f(-way.y, way.x);
    let sway = (noise(p / 46.0 + one * 3.7, 9u) - 0.5) * 70.0 * age * age;
    let home = p - way * reach * age * age - side * sway;
    let cell = floor(home / uniforms.grain);
    if (i32(hash(cell, 4u) * f32(LAYERS)) != i) { continue; }

    // Full squares while the card is whole, then round and ever smaller.
    let loose = smoothstep(0.0, 0.10, age);
    let gone = age + 0.45 * hash(cell, 8u);
    let q = (home / uniforms.grain - cell - 0.5);
    let along = dot(q, way) * (1.0 + 2.0 * k * age / width);
    let r = length(vec2f(along, dot(q, side)));
    let radius = 0.62 * (1.0 - 0.55 * smoothstep(0.1, 1.1, gone));
    let edge = 0.7 / (nsh.scale * uniforms.grain);
    let round = 1.0 - smoothstep(radius - edge, radius + edge, r);
    let cover = mix(1.0, round, loose) * (1.0 - smoothstep(0.45, 1.15, gone));
    if (cover <= 0.0) { continue; }
    // A loose grain is one color; it catches the light as it turns.
    let at = mix(home, (cell + 0.5) * uniforms.grain, loose);
    let c = sample_content(at / nsh.size);
    let glint = 1.0 + loose * (hash(cell, 10u) - 0.42) * 0.7;
    let a = c.a * cover * (1.0 - out.a);
    out += vec4f(min(c.rgb * glint, vec3f(1.0)) * a, a);
    if (out.a > 0.985) { break; }
  }
  return vec4f(out.rgb / max(out.a, 0.001), out.a * margin(p));
}`;

// Paper burns from the lower edge: it browns, chars, glows along a thin rim and
// is gone. Embers leave the rim and rise.
const BURN = /* wgsl */ `
${COMMON}
// How far the fire is past a point: below 0 not yet burnt, in points.
fn fire(p: vec2f) -> f32 {
  let n = (noise(p / 70.0, 1u) - 0.5) * 1.5 + (noise(p / 26.0, 2u) - 0.5) * 0.7 + (noise(p / 9.0, 3u) - 0.5) * 0.26 + (noise(p / 3.4, 4u) - 0.5) * 0.08;
  let corner = abs(p.x / nsh.size.x - 0.42) * 60.0;
  let reach = 80.0 * uniforms.rough;
  return nsh.progress * (nsh.size.y + 230.0 + reach) - 70.0 - reach * 0.5 - (nsh.size.y - p.y) - corner + n * reach * 1.4;
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  if (nsh.progress <= 0.0) { return sample_content(uv); }
  let past = fire(p);
  // Close to the rim the paper curls: the picture is drawn towards it.
  let near = exp(-max(-past, 0.0) / 16.0);
  let c = sample_content((p + vec2f(0.0, -7.0) * near * near) / nsh.size);
  let there = sample_content(uv).a;
  let flicker = 0.72 + 0.56 * noise(p / 11.0 + vec2f(0.0, nsh.progress * 60.0), 12u);

  // The paper, from browned to charred.
  let brown = smoothstep(-52.0, -14.0, past);
  let coal = smoothstep(-19.0, -4.0, past);
  let grey = dot(c.rgb, vec3f(0.3, 0.59, 0.11));
  var color = mix(c.rgb, vec3f(0.62, 0.36, 0.16) * (grey * 0.9 + 0.12), brown * 0.8);
  color = mix(color, vec3f(0.05, 0.03, 0.025) * (0.6 + noise(p / 2.5, 13u)), coal);
  // The rim: white hot at the very edge, then orange and red into the char.
  let heat = exp(-max(-past, 0.0) / 2.6) * flicker;
  let warm = exp(-max(-past, 0.0) / 15.0) * flicker;
  let glow = uniforms.glow;
  color += glow * (vec3f(1.0, 0.78, 0.36) * heat * 1.3 + vec3f(1.0, 0.30, 0.05) * warm * 0.62);
  let paper = there * (1.0 - smoothstep(-0.6, 0.6, past));

  // Light in the air beyond the rim, only where paper was.
  let air = there * exp(-max(past, 0.0) / 13.0) * (1.0 - smoothstep(20.0, 46.0, past)) * 0.62 * glow * flicker;
  var alpha = paper + (1.0 - paper) * min(air, 1.0);
  color = mix(mix(vec3f(1.0, 0.24, 0.04), vec3f(1.0, 0.72, 0.30), exp(-max(past, 0.0) / 4.0)), color, paper / max(alpha, 0.001));

  // Embers: sparse cells of three sheets that rise from where the rim passed.
  for (var i = 0; i < 3; i++) {
    let f = f32(i);
    let cellSize = 11.0 + f * 5.0;
    let rise = 1.1 + f * 0.55;
    let lift = nsh.progress * nsh.size.y * rise;
    let sway = (noise(vec2f(f * 11.0, p.y / 50.0 + nsh.progress * 9.0), 21u) - 0.5) * 46.0;
    let q = p + vec2f(sway, lift);
    let cell = floor(q / cellSize);
    let pick = hash(cell, 30u + u32(i));
    if (pick < 0.80) { continue; }
    let center = (cell + 0.25 + 0.5 * vec2f(hash(cell, 40u), hash(cell, 41u))) * cellSize;
    let size = (0.5 + 1.3 * hash(cell, 42u)) * (1.0 - 0.18 * f);
    let past_here = fire(clamp(p, vec2f(0.0), nsh.size));
    let live = smoothstep(4.0, 18.0, past_here) * (1.0 - smoothstep(40.0, 150.0 * (0.4 + hash(cell, 43u)), past_here));
    let above = (1.0 - smoothstep(0.0, 90.0, -p.y)) * (1.0 - smoothstep(-4.0, 10.0, p.y - nsh.size.y));
    let spark = (1.0 - smoothstep(size * 0.5, size, distance(q, center))) + 0.30 * exp(-distance(q, center) / (size * 1.6)) * (1.0 - smoothstep(0.0, cellSize * 0.25, distance(q, center)));
    let a = min(spark * live * above * min(glow, 1.0) * smoothstep(0.0, 0.12, nsh.progress) * (1.0 - smoothstep(0.88, 1.0, nsh.progress)), 1.0);
    let ember = mix(vec3f(1.0, 0.42, 0.10), vec3f(1.0, 0.86, 0.52), hash(cell, 44u));
    let next = a + alpha * (1.0 - a);
    color = (ember * a + color * alpha * (1.0 - a)) / max(next, 0.001);
    alpha = next;
  }
  return vec4f(min(color, vec3f(1.0)), alpha * margin(p));
}`;

// ---- The photo: an evening by a lake, drawn here ----

const ridge = (cx: CanvasRenderingContext2D, w: number, h: number, base: number, height: number, seed: number, color: string) => {
  cx.fillStyle = color;
  cx.beginPath();
  cx.moveTo(0, h);
  for (let i = 0; i <= 60; i++) {
    const t = i / 60;
    const peak = Math.sin(t * 5.1 + seed) * 0.5 + Math.sin(t * 11.7 + seed * 2.3) * 0.3 + Math.sin(t * 27 + seed * 4.1) * 0.12;
    cx.lineTo(t * w, h * base - peak * h * height);
  }
  cx.lineTo(w, h);
  cx.fill();
};

const pine = (cx: CanvasRenderingContext2D, x: number, foot: number, size: number) => {
  for (let i = 0; i < 4; i++) {
    const top = foot - size + i * size * 0.2;
    const half = size * (0.1 + i * 0.055);
    cx.beginPath();
    cx.moveTo(x, top);
    cx.lineTo(x + half, top + size * 0.34);
    cx.lineTo(x - half, top + size * 0.34);
    cx.fill();
  }
};

function drawLake(cx: CanvasRenderingContext2D, { width: w, height: h }: { width: number; height: number }) {
  const shore = h * 0.66;
  const sky = cx.createLinearGradient(0, 0, 0, shore);
  sky.addColorStop(0, "#27306b");
  sky.addColorStop(0.45, "#a34a86");
  sky.addColorStop(0.75, "#ff7f5c");
  sky.addColorStop(1, "#ffd37a");
  cx.fillStyle = sky;
  cx.fillRect(0, 0, w, shore + 1);
  cx.fillStyle = "#fff0c2";
  cx.beginPath();
  cx.arc(w * 0.64, h * 0.43, w * 0.105, 0, Math.PI * 2);
  cx.fill();
  for (let i = 0; i < 5; i++) {
    cx.fillStyle = i % 2 ? "rgba(255, 196, 150, 0.34)" : "rgba(255, 150, 140, 0.30)";
    cx.beginPath();
    cx.roundRect(w * (0.05 + ((i * 0.37) % 0.6)), h * (0.13 + i * 0.058), w * (0.3 + (i % 3) * 0.11), h * 0.014, h * 0.007);
    cx.fill();
  }
  ridge(cx, w, shore, 0.86, 0.13, 1.2, "#8d4a86");
  ridge(cx, w, shore, 0.95, 0.1, 3.4, "#5a3576");
  ridge(cx, w, shore, 1.02, 0.07, 5.2, "#372659");
  const water = cx.createLinearGradient(0, shore, 0, h);
  water.addColorStop(0, "#f49a6c");
  water.addColorStop(0.3, "#9d4c86");
  water.addColorStop(1, "#1d2050");
  cx.fillStyle = water;
  cx.fillRect(0, shore, w, h - shore);
  for (let i = 0; i < 13; i++) {
    const spread = w * (0.07 + ((i * 7) % 5) * 0.022 + i * 0.006);
    cx.fillStyle = `rgba(255, 226, 160, ${0.75 - i * 0.045})`;
    cx.beginPath();
    cx.roundRect(w * 0.64 - spread + ((i * 13) % 7) - 3, shore + 5 + i * h * 0.021, spread * 2, h * 0.006, h * 0.003);
    cx.fill();
  }
  cx.fillStyle = "#150f33";
  for (const [x, size] of [[0.03, 0.42], [0.12, 0.56], [0.22, 0.38], [0.3, 0.25], [0.93, 0.36], [1.0, 0.5]]) pine(cx, x * w, h * 0.86, size * h);
  cx.beginPath();
  cx.moveTo(0, h);
  cx.lineTo(0, h * 0.82);
  cx.bezierCurveTo(w * 0.3, h * 0.83, w * 0.38, h * 0.93, w * 0.62, h * 0.93);
  cx.bezierCurveTo(w * 0.8, h * 0.93, w * 0.86, h * 0.83, w, h * 0.82);
  cx.lineTo(w, h);
  cx.fill();
}

// ---- The demo ----

type Way = "Dust" | "Burn";
const WAYS: Way[] = ["Dust", "Burn"];

const way = signal<Way>("Dust");
const seconds = signal(1.8);
const grain = signal(2);
const drift = signal(130);
const rough = signal(60);
const glow = signal(100);

function Photo() {
  const deleted = signal(false);
  const progress = createAnimatedValue(0);
  const shown = createAnimatedValue(1);
  const width = () => Math.min(windowSize().width - 72, (windowSize().height - 330) * 0.8, 360);

  const toggle = () => {
    const next = !deleted();
    deleted.set(next);
    if (reduceMotion()) {
      shown.timing(next ? 0 : 1, { duration: 200 });
      return;
    }
    shown.set(1);
    // Linear as it goes: each grain and the fire have a pace of their own.
    progress.timing(next ? 1 : 0, { duration: seconds() * (next ? 1000 : 700), easing: next ? Easing.linear : Easing.inOut(Easing.quad) });
  };

  return (
    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 24, overflow: "hidden" }}>
      <View>
        <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, alignItems: "center", justifyContent: "center" }}>
          <Text
            accessibilityElementsHidden={!deleted()}
            importantForAccessibility={deleted() ? "auto" : "no-hide-descendants"}
            style={{ fontSize: 15, color: "#9a9ea5", opacity: deleted() ? 1 : 0, transitionProperty: "opacity", transitionDuration: 300, transitionDelay: deleted() && !reduceMotion() ? seconds() * 800 : 0 }}
          >
            Photo deleted
          </Text>
        </View>
        <View style={{ opacity: shown, pointerEvents: "none" }}>
          <ShaderEffect
            testID="photo"
            source={way() === "Dust" ? DUST : BURN}
            progress={progress}
            maxSampleOffset={PAD}
            uniforms={{ grain: grain(), drift: drift(), rough: rough() / 100, glow: glow() / 100 }}
            accessibilityElementsHidden={deleted()}
            importantForAccessibility={deleted() ? "no-hide-descendants" : "auto"}
          >
            <View style={{ width: width(), borderRadius: 22, backgroundColor: "#f6f1e7", padding: 10, gap: 10 }}>
              <Canvas
                accessibilityLabel="Photo: a lake at dusk, pines on the shore"
                style={{ width: "100%", aspectRatio: 0.92, borderRadius: 14, overflow: "hidden" }}
                draw={drawLake}
              />
              <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between", paddingHorizontal: 6, paddingBottom: 6 }}>
                <Text style={{ fontSize: 17, fontWeight: "700", color: "#231a3f" }}>Last light</Text>
                <Text style={{ fontSize: 13, color: "#76695e" }}>Pine Lake, 8:42 PM</Text>
              </View>
            </View>
          </ShaderEffect>
        </View>
      </View>
      <Button
        testID="delete"
        accessibilityLabel={deleted() ? "Undo" : "Delete photo"}
        onPress={toggle}
        class={
          deleted()
            ? "bg-white/10 hover:bg-white/15 active:bg-white/20 focus-visible:outline-3 focus-visible:outline-white/50"
            : "bg-[#e5484d] hover:bg-[#ec5d5e] active:bg-[#ca3c41] focus-visible:outline-3 focus-visible:outline-white/50"
        }
        style={{ height: 44, minWidth: 132, flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 8, paddingHorizontal: 20, borderRadius: 22 }}
      >
        <Icon name={deleted() ? "undo" : "trash"} size={18} tint="#ffffff" />
        <Text style={{ fontSize: 15, fontWeight: "600", color: "#ffffff" }}>{deleted() ? "Undo" : "Delete"}</Text>
      </Button>
    </View>
  );
}

function Parameter(props: { label: string; text: string; value: number; min: number; max: number; step?: number; onChange: (value: number) => void }) {
  return (
    <View style={{ flexGrow: 1, flexBasis: 150 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, fontWeight: "500", color: "#eceef1" }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: "#9a9ea5", fontVariant: ["tabular-nums"] }}>{props.text}</Text>
      </View>
      <Slider
        accessibilityLabel={props.label}
        value={props.value}
        min={props.min}
        max={props.max}
        step={props.step ?? 1}
        onChange={({ value }) => props.onChange(value as number)}
        rangeStyle={sliderFill(0, (props.value - props.min) / (props.max - props.min))}
        {...sliderLook()}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Photo />
      <View style={{ backgroundColor: "#14171d", borderTopWidth: 1, borderColor: "#23262e", alignItems: "center", paddingHorizontal: 16, paddingVertical: 12 }}>
        <View style={{ width: "100%", maxWidth: 1080, flexDirection: "row", flexWrap: "wrap", alignItems: "center", columnGap: 24, rowGap: 6 }}>
          <View style={{ flexGrow: 1, flexBasis: 150 }}>
            <Segmented options={WAYS} value={way()} onChange={way.set} />
          </View>
          <Parameter label="Duration" text={`${seconds().toFixed(1)} s`} min={0.5} max={4} step={0.1} value={seconds()} onChange={seconds.set} />
          <If
            when={way() === "Dust"}
            else={
              <>
                <Parameter label="Roughness" text={`${rough()}%`} min={10} max={100} value={rough()} onChange={rough.set} />
                <Parameter label="Glow" text={`${glow()}%`} min={20} max={160} value={glow()} onChange={glow.set} />
              </>
            }
          >
            <Parameter label="Grain" text={`${grain().toFixed(1)} pt`} min={1} max={8} step={0.5} value={grain()} onChange={grain.set} />
            <Parameter label="Drift" text={`${drift()} pt`} min={40} max={220} value={drift()} onChange={drift.set} />
          </If>
        </View>
      </View>
    </View>
  );
}

mount(App);
