import { mount, reduceMotion, Scroll, setColorScheme, Shader, ShaderTransition, signal, Text, View, windowSize } from "nsh";
import { Button, Slider } from "nsh/base";
import { desktop, focusRing, sliderFill, sliderLook } from "./palette";

// A tap sends a ripple from that point: it bends the picture it crosses and
// leaves the next one behind. `ShaderTransition` takes a picture of what its
// children drew before and of what they draw now, and runs the ripple between
// the two natively, so it works for any view. Here the children are
// landscapes, each drawn once by a shader of its own and kept, so the next
// one is ready the moment it is asked for.
// Inspired by Ripple transition between photos: https://kitesmotion.com/a/ripple-transition-between-photos-089819
const PAGE = "#0e1016";
const SURFACE = "#14171d";
const TEXT = "#eceef1";
const MUTED = "#9a9ea5";

const RIPPLE = /* wgsl */ `
struct Uniforms { center: vec2f, strength: f32, density: f32 }

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let c = uniforms.center * nsh.size;
  let far = length(max(c, nsh.size - c));
  let away = p - c;
  let d = length(away);
  let dir = away / max(d, 0.001);

  // The front runs past the farthest corner; its trail of waves fades out.
  let t = nsh.progress;
  let trail = 0.42 * far;
  let front = (1.0 - pow(1.0 - t, 1.7)) * (far + trail);
  let behind = front - d;
  let calm = 1.0 - smoothstep(0.55, 1.0, t);
  let envelope = smoothstep(-26.0, 14.0, behind) * exp(-max(behind, 0.0) / (trail * 0.42)) * calm;
  let phase = behind * uniforms.density;
  let wave = sin(phase) * envelope;
  let slope = cos(phase) * envelope;

  // The waves are lenses: they push the picture along their direction, blue
  // a little farther than red.
  let bend = dir * wave * uniforms.strength;
  let split = dir * slope * uniforms.strength * 0.10;
  let r = clamp((p - bend - split) / nsh.size, vec2f(0.001), vec2f(0.999));
  let g = clamp((p - bend) / nsh.size, vec2f(0.001), vec2f(0.999));
  let b = clamp((p - bend + split) / nsh.size, vec2f(0.001), vec2f(0.999));
  let was = vec3f(sample_from(r).r, sample_from(g).g, sample_from(b).b);
  let now = vec3f(sample_to(r).r, sample_to(g).g, sample_to(b).b);
  let turned = smoothstep(-6.0, 44.0, behind + wave * 14.0);
  var color = mix(was, now, turned);

  // Light from the top left catches the crests.
  let lit = dot(dir, normalize(vec2f(-0.6, -0.8)));
  color += vec3f(0.012 * uniforms.strength) * slope * (0.35 + 0.65 * lit);
  color += vec3f(0.22) * exp(-pow((behind - 8.0) / 9.0, 2.0)) * calm * smoothstep(0.0, 0.06, t);
  return vec4f(color, 1.0);
}`;

const LANDSCAPE = /* wgsl */ `
struct Uniforms { scene: i32 }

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

fn fbm(q: vec2f) -> f32 {
  var p = q;
  var sum = 0.0;
  var a = 0.5;
  for (var i = 0; i < 6; i++) {
    sum += a * noise(p);
    p = p * 2.03 + vec2f(17.3, 9.1);
    a *= 0.5;
  }
  return sum;
}

fn over(under: vec3f, color: vec3f, edge: f32) -> vec3f {
  let aa = 1.0 / (nsh.size.y * nsh.scale);
  return mix(under, color, smoothstep(-aa, aa, edge));
}

// Warm dunes under a low sun: long crests, one side in the light.
fn dunes(x: f32, y: f32) -> vec3f {
  var c = mix(vec3f(0.36, 0.20, 0.42), vec3f(0.98, 0.56, 0.38), smoothstep(-0.05, 0.50, y));
  c = mix(c, vec3f(1.0, 0.82, 0.54), smoothstep(0.32, 0.62, y));
  let sun = length(vec2f(x - 0.22, y - 0.40));
  c += vec3f(0.42, 0.22, 0.08) * exp(-sun * 4.5);
  c = over(c, vec3f(1.0, 0.93, 0.76), 0.095 - sun);
  for (var i = 0; i < 5; i++) {
    let k = f32(i);
    let s = x * (0.75 + k * 0.10) + k * 3.7;
    let w = noise(vec2f(s * 1.5, k * 5.0));
    let crest = 0.50 + k * 0.105 - (0.17 - k * 0.012) * w - 0.025 * noise(vec2f(s * 5.0, k));
    let lean = noise(vec2f(s * 1.5 + 0.03, k * 5.0)) - w;
    let depth = (y - crest) * 3.2;
    let near = k / 4.0;
    let lit = mix(vec3f(0.98, 0.64, 0.42), vec3f(0.80, 0.36, 0.24), near);
    let dim = mix(vec3f(0.74, 0.38, 0.40), vec3f(0.26, 0.11, 0.20), near);
    let ripples = 0.03 * sin((y * 190.0 + fbm(vec2f(x * 5.0, y * 9.0 + k)) * 26.0)) * near;
    let sand = mix(lit, dim, clamp(0.45 - lean * 16.0 + depth * 0.8, 0.0, 1.0)) + ripples;
    c = over(c, sand, y - crest);
  }
  return c;
}

fn night_sky(x: f32, y: f32) -> vec3f {
  var c = mix(vec3f(0.035, 0.05, 0.14), vec3f(0.16, 0.27, 0.46), smoothstep(0.0, 0.56, y));
  // A band of aurora.
  let sway = 0.17 + 0.07 * sin(x * 2.4 + 0.6) + 0.05 * noise(vec2f(x * 3.0, 2.0));
  let curtain = exp(-max(sway - y, 0.0) * 9.0) * exp(-max(y - sway, 0.0) * 26.0) * (0.45 + 0.75 * noise(vec2f(x * 26.0, 7.0)));
  c += mix(vec3f(0.12, 0.85, 0.62), vec3f(0.45, 0.35, 0.95), smoothstep(0.02, 0.22, sway - y)) * curtain * 0.62;
  let cell = vec2f(x, y) * 58.0;
  let id = vec2i(floor(cell));
  let at = vec2f(hash(id), hash(id + vec2i(91, 7))) * 0.6 + 0.2;
  let star = step(0.88, hash(id + vec2i(13, 57))) * smoothstep(0.11, 0.0, length(fract(cell) - at));
  c += vec3f(star) * smoothstep(0.52, 0.1, y);
  return c;
}

fn lake_shore(x: f32, y: f32) -> vec3f {
  var c = night_sky(x, y);
  // Peaks one before the other, lit from the left; the ridge between the two
  // sides wanders as it comes down.
  let grain = fbm(vec2f(x * 15.0, y * 19.0));
  let edge = (fbm(vec2f(x * 7.0, 3.0)) - 0.5) * 0.12 + (noise(vec2f(x * 60.0, 8.0)) - 0.5) * 0.008;
  for (var i = 0; i < 7; i++) {
    let id = vec2i(i, 23);
    let mid = f32((i * 3) % 7 - 3) * 0.32 + 0.13 + 0.16 * (hash(id) - 0.5);
    let top = 0.20 + 0.022 * f32(6 - i) * 0.5 + 0.13 * hash(id + vec2i(0, 9)) + f32(i) * 0.014;
    let crest = top + abs(x - mid) * (0.56 + 0.22 * hash(id + vec2i(5, 2))) + edge;
    let down = y - top;
    let ridge = x - mid + (fbm(vec2f(y * 17.0, f32(i) * 4.0)) - 0.5) * 0.9 * max(down, 0.0) + (grain - 0.5) * 0.06;
    let light = smoothstep(0.008, -0.008, ridge);
    let snow = smoothstep(0.24, 0.15, down + (grain - 0.5) * 0.36);
    let rock = mix(vec3f(0.07, 0.115, 0.23), vec3f(0.15, 0.23, 0.39), clamp(grain * 0.7 + light * 0.45, 0.0, 1.0));
    let ice = mix(vec3f(0.23, 0.34, 0.55), vec3f(0.70, 0.86, 0.94), light * (0.72 + 0.4 * grain));
    let haze = smoothstep(0.40, 0.62, y) * 0.75;
    c = over(c, mix(mix(rock, ice, snow), vec3f(0.17, 0.28, 0.45), haze), y - crest);
  }
  let front = 0.575 - 0.07 * fbm(vec2f(x * 3.0 + 3.1, 9.0)) - 0.016 * noise(vec2f(x * 95.0, 1.0));
  c = over(c, vec3f(0.035, 0.07, 0.13), y - front);
  return c;
}

// Peaks under an aurora, mirrored in a still lake.
fn lake(x: f32, y: f32) -> vec3f {
  let shore = 0.60;
  if (y < shore) { return lake_shore(x, y); }
  let depth = (y - shore) / (1.0 - shore);
  let ripple = (noise(vec2f(x * 7.0, y * 95.0)) - 0.5) * (0.012 + 0.05 * depth);
  var c = lake_shore(x + ripple, clamp(shore - (y - shore) * 1.35 + ripple, 0.0, shore - 0.002));
  c = c * vec3f(0.66, 0.76, 0.84) + vec3f(0.01, 0.025, 0.05);
  c += vec3f(0.18, 0.30, 0.38) * exp(-(y - shore) * 160.0);
  return c * (1.0 - 0.35 * depth);
}

// Rows of firs going back into the mist.
fn firs(x: f32, y: f32) -> vec3f {
  var c = mix(vec3f(0.60, 0.78, 0.74), vec3f(0.93, 0.93, 0.82), smoothstep(0.0, 0.45, y));
  let sun = length(vec2f(x + 0.25, y - 0.24));
  c += vec3f(0.22, 0.17, 0.06) * exp(-sun * 5.0);
  c = over(c, vec3f(1.0, 0.98, 0.90), 0.055 - sun);
  for (var i = 0; i < 6; i++) {
    let k = f32(i);
    let near = k / 5.0;
    let ground = 0.40 + k * 0.105 - 0.19 * fbm(vec2f(x * (1.6 - near * 0.5) + k * 7.3, k)) + 0.05;
    let count = mix(64.0, 15.0, sqrt(near));
    var tree = 0.0;
    // Each fir reaches into the cells beside its own.
    for (var j = -1; j <= 1; j++) {
      let id = floor(x * count) + f32(j);
      let h = hash(vec2i(i32(id), i * 31 + 5));
      let mid = (id + 0.3 + 0.4 * hash(vec2i(i32(id), i * 17 + 3))) / count;
      let tall = (0.7 + 1.5 * h) / count * 1.7;
      let up = (ground - y) / tall;
      let tiers = 0.70 + 0.30 * fract(up * (3.0 + 3.0 * near));
      let half = (1.0 - up) * 0.62 / count * tiers;
      tree = max(tree, step(up, 1.0) * smoothstep(0.0, 1.5 / (nsh.size.y * nsh.scale), half - abs(x - mid)));
    }
    let tone = mix(vec3f(0.55, 0.72, 0.68), vec3f(0.035, 0.12, 0.13), pow(near, 0.75));
    let mist = mix(vec3f(0.80, 0.88, 0.82), tone, clamp(0.35 + near * 0.65, 0.0, 1.0));
    let body = mix(tone, mist, smoothstep(0.0, 0.16, y - ground) * (1.0 - near * 0.8));
    c = mix(c, tone, tree);
    c = over(c, body, y - ground);
  }
  return c;
}

// A bright sea with a sandbar and tall clouds.
fn coast(x: f32, y: f32) -> vec3f {
  let line = 0.52;
  var c = mix(vec3f(0.12, 0.44, 0.84), vec3f(0.66, 0.88, 0.96), smoothstep(0.0, line, y));
  let puff = fbm(vec2f(x * 2.1 + 3.4, y * 4.4 + 1.0));
  let rise = fbm(vec2f(x * 2.1 + 3.4, y * 4.4 + 0.72));
  let cloud = smoothstep(0.48, 0.66, puff + 0.22 * smoothstep(0.10, 0.44, y) - 0.10);
  c = mix(c, mix(vec3f(0.72, 0.80, 0.90), vec3f(1.0), clamp(0.6 + (puff - rise) * 5.0, 0.0, 1.0)), cloud * 0.94 * smoothstep(line, line - 0.10, y));
  let hill = line - 0.085 * smoothstep(0.55, 0.0, abs(x - 0.52)) * (0.6 + 0.8 * fbm(vec2f(x * 7.0, 3.0)));
  c = over(c, mix(vec3f(0.20, 0.42, 0.42), vec3f(0.36, 0.56, 0.44), fbm(vec2f(x * 22.0, y * 34.0))), y - hill);
  if (y > line) {
    let depth = (y - line) / (1.0 - line);
    var sea = mix(vec3f(0.03, 0.34, 0.62), vec3f(0.10, 0.72, 0.74), smoothstep(0.0, 0.62, depth));
    let far = 1.0 / (depth + 0.05);
    sea += vec3f(0.16) * smoothstep(0.62, 0.86, noise(vec2f(x * 9.0 * far * 0.5, far * 11.0))) * (1.0 - depth);
    c = sea;
    let beach = 0.83 + 0.05 * sin(x * 2.2 + 0.7) + 0.022 * noise(vec2f(x * 6.0, 1.0));
    let shallow = smoothstep(beach - 0.16, beach, y);
    c = mix(c, vec3f(0.45, 0.88, 0.80), shallow * 0.8);
    c = mix(c, vec3f(1.0), 0.85 * smoothstep(0.014, 0.0, abs(y - beach + 0.012 * noise(vec2f(x * 26.0, 4.0)))));
    let sand = mix(vec3f(0.78, 0.65, 0.46), vec3f(0.97, 0.88, 0.70), smoothstep(beach, beach + 0.06, y)) - 0.05 * noise(vec2f(x, y) * 260.0);
    c = over(c, sand, y - beach);
  }
  return c;
}

fn shade(uv: vec2f) -> vec4f {
  // Heights go from 0 to 1; the width follows the box, so nothing stretches.
  let x = (uv.x - 0.5) * nsh.size.x / nsh.size.y;
  var c = vec3f(0.0);
  switch uniforms.scene {
    case 0: { c = dunes(x, uv.y); }
    case 1: { c = lake(x, uv.y); }
    case 2: { c = firs(x, uv.y); }
    default: { c = coast(x, uv.y); }
  }
  // Fine grain, and darker feet for the caption.
  c += (hash(vec2i(uv * nsh.size * nsh.scale)) - 0.5) * 0.022;
  c *= 1.0 - 0.5 * smoothstep(0.70, 1.0, uv.y);
  return vec4f(c, 1.0);
}`;

const SCENES = [
  { name: "Long Shadow Dunes", detail: "An hour before dark" },
  { name: "Glasswater Lake", detail: "Clear, two below" },
  { name: "Firs in the Mist", detail: "First light" },
  { name: "Sandbar Bay", detail: "Low tide at noon" },
];

/** A parameter: its name and value over a slider. */
function Param(props: { label: string; value: number; min: number; max: number; step?: number; show: string; onChange: (value: number) => void }) {
  return (
    <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, color: MUTED }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: TEXT, fontVariant: ["tabular-nums"] }}>{props.show}</Text>
      </View>
      <Slider
        value={props.value}
        min={props.min}
        max={props.max}
        step={props.step}
        onChange={({ value }) => props.onChange(value as number)}
        accessibilityLabel={props.label}
        rangeStyle={sliderFill(0, (props.value - props.min) / (props.max - props.min))}
        {...sliderLook()}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const scene = signal(0);
  const center = signal<[number, number]>([0.5, 0.5]);
  const strength = signal(22);
  const density = signal(6);
  const duration = signal(1400);
  let box = { width: 1, height: 1 };
  const show = (index: number, at: [number, number] = [0.5, 0.5]) => {
    if (index === scene()) return;
    center.set(at);
    scene.set(index);
  };
  const next = () => (scene() + 1) % SCENES.length;
  const height = () => Math.max(300, Math.min(560, windowSize().height - (windowSize().width >= 640 ? 170 : 330)));
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ padding: 16, alignItems: "center", minHeight: windowSize().height, justifyContent: "center" }}>
      <View style={{ width: "100%", maxWidth: 920, gap: 12 }}>
        <View
          testID="picture"
          role="button"
          accessibilityLabel={`${SCENES[scene()].name}. Show the next picture`}
          onLayout={({ bounds }) => (box = bounds.size)}
          onPress={(e) => show(next(), e.clickCount ? [e.position.x / box.width, e.position.y / box.height] : undefined)}
          style={{ height: height(), borderRadius: 24, overflow: "hidden", backgroundColor: SURFACE, cursor: "pointer" }}
          focusVisibleStyle={focusRing(2)}
        >
          <ShaderTransition
            source={reduceMotion() ? undefined : RIPPLE}
            value={scene()}
            duration={reduceMotion() ? 250 : duration()}
            uniforms={reduceMotion() ? undefined : { center: center(), strength: strength(), density: density() / 100 }}
            style={{ flex: 1 }}
          >
            <Each of={SCENES}>
              {(item, index) => (
                <Shader
                  source={LANDSCAPE}
                  uniforms={{ scene: index() }}
                  accessibilityElementsHidden
                  style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, justifyContent: "flex-end", padding: 22, opacity: scene() === index() ? 1 : 0 }}
                >
                  <Text style={{ fontSize: 24, fontWeight: "700", color: "#ffffff" }}>{item().name}</Text>
                  <Text style={{ fontSize: 15, color: "rgba(255,255,255,0.82)" }}>{item().detail}</Text>
                </Shader>
              )}
            </Each>
          </ShaderTransition>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", paddingLeft: 6 }}>
          <Text style={{ fontSize: 13, color: MUTED }}>{desktop ? "Click anywhere on the picture" : "Tap anywhere on the picture"}</Text>
          <View style={{ flexDirection: "row" }}>
            <Each of={SCENES}>
              {(item, index) => (
                <Button
                  accessibilityLabel={item().name}
                  accessibilityState={{ selected: scene() === index() }}
                  onPress={() => show(index())}
                  style={{ width: desktop ? 26 : 36, height: desktop ? 26 : 44, borderRadius: 13, alignItems: "center", justifyContent: "center" }}
                  focusVisibleStyle={focusRing()}
                >
                  <View
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: 4,
                      backgroundColor: scene() === index() ? TEXT : "#474c57",
                      transitionProperty: "colors",
                      transitionDuration: 200,
                    }}
                  />
                </Button>
              )}
            </Each>
          </View>
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 28, rowGap: 12, borderRadius: 24, backgroundColor: SURFACE, padding: 20 }}>
          <Param label="Strength" value={strength()} min={0} max={50} show={`${strength()} pt`} onChange={(v) => strength.set(v)} />
          <Param label="Density" value={density()} min={2} max={14} show={`${density()}`} onChange={(v) => density.set(v)} />
          <Param label="Duration" value={duration()} min={400} max={3000} step={100} show={`${(duration() / 1000).toFixed(1)} s`} onChange={(v) => duration.set(v)} />
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
