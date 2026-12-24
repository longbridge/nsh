// Inspired by Glass Slider by Reijo Palmiste: https://memorabl.es/work/glass-slider
//
// A lamp on the wall is its own dimmer: a glass bead on the tube, lit as far as the bead has been drawn. The wall, the
// shelf and what stands on it take their light from that stretch of the tube, by the distance to it, so the room itself
// shows the level. The control is a real slider; one shader draws the room, and knows one number.
//
// What to take: SCENE lights the room from the slider's one number. The slider in `App` has no look of its own, so it
// can lie over any drawing.
import {
  computed,
  createAnimatedValue,
  Easing,
  mount,
  reduceMotion,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Slider } from "nsh/base";

const ROOM = "Reading corner";
const SCENES = [
  { name: "Off", level: 0 },
  { name: "Evening", level: 28 },
  { name: "Reading", level: 85 },
];
/** Half the tube, and from the tube down to the shelf. */
const TUBE = 140;
const SHELF = 184;
const PANEL = 152;

const SCENE = /* wgsl */ `
struct Uniforms { level: f32, unit: f32, lamp: vec2f }

const TUBE = ${TUBE}.0;
const SHELF = ${SHELF}.0;
// How far the tube stands off the wall.
const OFF = 58.0;

fn box(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn hash(p: vec2f) -> f32 {
  return fract(sin(dot(p, vec2f(12.9898, 78.233))) * 43758.5453);
}

fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let w = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), w.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), w.x), w.y);
}

// What a straight stretch of light gives a point, d away from its line.
fn stretch(x: f32, from_x: f32, to_x: f32, d: f32) -> f32 {
  if (to_x <= from_x) { return 0.0; }
  return ((to_x - x) / length(vec2f(to_x - x, d)) - (from_x - x) / length(vec2f(from_x - x, d))) / (d * d);
}

// Dimmed, a lamp burns warmer.
fn color_of_light() -> vec3f {
  return mix(vec3f(1.0, 0.50, 0.20), vec3f(1.0, 0.80, 0.58), smoothstep(0.0, 0.8, uniforms.level));
}

fn bead() -> f32 {
  return mix(-TUBE, TUBE, uniforms.level);
}

fn wall(p: vec2f) -> vec3f {
  let d = length(vec2f(p.y, OFF));
  var lit = 0.0;
  if (p.y < SHELF) {
    lit = stretch(p.x, -TUBE, bead(), d);
  } else {
    // Under the shelf only light that passes its ends arrives.
    let k = p.y / max(p.y - SHELF, 0.5);
    lit = stretch(p.x, max(-TUBE, p.x + (152.0 - p.x) * k), bead(), d) + stretch(p.x, -TUBE, min(bead(), p.x + (-152.0 - p.x) * k), d);
  }
  let plaster = 1.0 + 0.05 * (noise(p * 0.06) - 0.5) + 0.035 * (noise(p * 0.35) - 0.5);
  let bounce = uniforms.level * 0.16 * exp(-dot(p, p) / 260000.0);
  let night = vec3f(0.062, 0.068, 0.084);
  return vec3f(0.62, 0.57, 0.51) * plaster * (color_of_light() * (lit * OFF * 62.0 + bounce) + night);
}

// Light on something that stands on the shelf; up is how much it faces upwards.
fn on_things(p: vec2f, up: f32) -> vec3f {
  let d = max(p.y, 0.0) + 14.0;
  let lit = stretch(p.x, -TUBE, bead(), length(vec2f(d, 16.0)));
  let bounce = uniforms.level * 0.22;
  return color_of_light() * (lit * 9500.0 * (0.16 + 0.84 * up) + bounce) + vec3f(0.062, 0.068, 0.084) * (0.6 + 0.8 * up);
}

fn leaf(p: vec2f, at: vec2f, angle: f32, size: f32) -> vec2f {
  let c = cos(angle);
  let s = sin(angle);
  let q = vec2f(c * (p.x - at.x) + s * (p.y - at.y), c * (p.y - at.y) - s * (p.x - at.x)) / size;
  // Two arcs that meet in a point.
  let d = length(vec2f(q.x, abs(q.y) + 0.62)) - 1.18;
  return vec2f(d * size, q.y);
}

fn things(under: vec3f, p: vec2f, soft: f32) -> vec3f {
  var c = under;
  if (p.y < 20.0 || p.y > SHELF + 14.0 || abs(p.x) > 156.0) { return c; }
  let floor_y = SHELF;

  // A branch in a stoneware vase.
  let root = vec2f(-84.0, floor_y - 66.0);
  let q = p - root;
  let h = clamp(-q.y / 62.0, 0.0, 1.0);
  let bow = 26.0 * h * h;
  if (q.y < 4.0 && q.y > -64.0) {
    let stem = abs(q.x - bow) - 0.9;
    c = mix(c, vec3f(0.24, 0.22, 0.15) * on_things(p, 0.6), 1.0 - smoothstep(-soft, soft, stem));
  }
  for (var i = 0; i < 7; i++) {
    let t = 0.22 + f32(i) * 0.128;
    let side = select(-1.0, 1.0, i % 2 == 0);
    let foot = vec2f(26.0 * t * t, -62.0 * t);
    let size = 10.5 - 4.0 * t;
    let angle = select(3.1416 + 0.55, -0.55, side > 0.0) + side * -0.35 * t;
    let l = leaf(q, foot + vec2f(cos(angle), sin(angle)) * size, angle, size);
    let shade = on_things(p, 0.42 + 0.22 * side * sign(l.y) * smoothstep(0.0, 0.12, abs(l.y)));
    c = mix(c, vec3f(0.33, 0.40, 0.29) * shade, 1.0 - smoothstep(-soft, soft, l.x));
  }
  let v = p - vec2f(-84.0, floor_y - 27.0);
  let body = (length(v / vec2f(29.0, 27.0)) - 1.0) * 27.0;
  let neck = box(v - vec2f(0.0, -30.0), vec2f(8.5, 11.0), 2.0);
  let join = max(9.0 - abs(body - neck), 0.0) / 9.0;
  let vase = max(min(body, neck) - join * join * 2.25, v.y - 27.0);
  let round_x = clamp(v.x / mix(29.0, 8.5, smoothstep(-20.0, -28.0, v.y)), -1.0, 1.0);
  let up = clamp(0.36 - v.y / 40.0, 0.05, 1.0) * (1.0 - 0.45 * round_x * round_x);
  c = mix(c, vec3f(0.74, 0.69, 0.61) * on_things(p, up), 1.0 - smoothstep(-soft, soft, vase));

  // A small bowl.
  let b = p - vec2f(-14.0, floor_y - 18.0);
  let bowl = max(length(b / vec2f(22.0, 18.5)) * 18.5 - 18.5, -b.y);
  let curve = clamp(0.30 - b.y / 60.0, 0.05, 1.0) * (1.0 - 0.4 * b.x * b.x / 484.0);
  c = mix(c, vec3f(0.30, 0.36, 0.38) * on_things(p, curve), 1.0 - smoothstep(-soft, soft, bowl));
  c = mix(c, vec3f(0.42, 0.48, 0.49) * on_things(p, 0.9), 1.0 - smoothstep(-soft, soft, box(b, vec2f(22.0, 0.9), 0.9)));

  // Four books, their spines a little rounded.
  var x = 42.0;
  for (var i = 0; i < 4; i++) {
    var wide = array<f32, 4>(17.0, 12.0, 21.0, 14.0);
    var tall = array<f32, 4>(76.0, 68.0, 84.0, 72.0);
    var cloth = array<vec3f, 4>(vec3f(0.17, 0.26, 0.30), vec3f(0.70, 0.62, 0.50), vec3f(0.52, 0.22, 0.14), vec3f(0.62, 0.47, 0.22));
    let half = vec2f(wide[i], tall[i]) * 0.5;
    let k = p - vec2f(x + half.x, floor_y - half.y);
    let d = box(k, half - vec2f(0.4, 0.0), 1.2);
    let side = k.x / half.x;
    var tint = cloth[i];
    // Two thin bands across the spine, in the page's color.
    let band = min(abs(k.y + half.y * 0.62), abs(k.y - half.y * 0.66));
    tint = mix(tint, vec3f(0.74, 0.66, 0.52), 0.55 * (1.0 - smoothstep(0.6, 0.6 + soft * 2.0, band)));
    let edge = smoothstep(2.4, 0.2, k.y + half.y);
    c = mix(c, tint * on_things(p, (0.30 - 0.16 * side * side) + 0.5 * edge), 1.0 - smoothstep(-soft, soft, d));
    x += wide[i] + 0.6;
  }

  // The shelf: its top edge takes the light, the front hardly any.
  let board = box(p - vec2f(0.0, SHELF + 5.0), vec2f(152.0, 5.0), 1.5);
  let grain = 0.94 + 0.10 * noise(vec2f(p.x * 0.05, p.y * 1.3));
  c = mix(
    c,
    vec3f(0.44, 0.30, 0.19) * grain * on_things(p, 0.10 + 0.75 * smoothstep(1.8, 0.4, p.y - SHELF)),
    1.0 - smoothstep(-soft, soft, board),
  );
  return c;
}

fn room(p: vec2f, soft: f32) -> vec3f {
  return things(wall(p), p, soft);
}

fn shade(uv: vec2f) -> vec4f {
  let p = (uv * nsh.size - uniforms.lamp) / uniforms.unit;
  let soft = 0.7 / (uniforms.unit * nsh.scale);
  let light = color_of_light();
  let at = bead();
  let on = smoothstep(0.0, 0.02, uniforms.level);
  var c = room(p, soft);

  // The tube, on two brass ends.
  let tube = box(p, vec2f(TUBE + 2.0, 4.0), 4.0);
  let dull = (vec3f(0.10, 0.095, 0.09) + wall(p) * 0.35) * (1.0 - 0.10 * p.y);
  let burning = smoothstep(at + 1.0, at - 5.0, p.x) * on;
  let glow = light * (2.2 + 4.0 * smoothstep(4.0, 0.0, abs(p.y)));
  c = mix(c, mix(dull, glow, burning), 1.0 - smoothstep(-soft, soft, tube));
  let past = max(max(-TUBE - p.x, p.x - at), 0.0);
  c += light * 0.34 * on * exp(-length(vec2f(past, max(abs(p.y) - 4.0, 0.0))) / 9.0);
  let end = box(vec2f(abs(p.x) - TUBE - 6.0, p.y), vec2f(6.0, 6.5), 2.0);
  let brass = vec3f(0.62, 0.46, 0.25) * (0.25 + 0.75 * smoothstep(6.0, -4.0, p.y)) * (vec3f(0.22) + light * uniforms.level * 1.1);
  c = mix(c, brass, 1.0 - smoothstep(-soft, soft, end));

  // The glass bead: the wall upside down in it, and the tube, magnified.
  let R = 22.0;
  let q = p - vec2f(at, 0.0);
  let r = length(q) / R;
  if (r < 1.0 + soft) {
    let n = q / R;
    let z = sqrt(max(1.0 - r * r, 0.0));
    let through = vec2f(at, 0.0) - q * (0.9 + 2.6 * (1.0 - z));
    var g = wall(through) * vec3f(0.80, 0.83, 0.84) * (0.55 + 0.45 * z);
    // The lit end swells to twice its size and curves with the glass.
    let thick = 9.5 * (0.55 + 0.45 * z);
    let into = smoothstep(9.0, -7.0, q.x + q.y * q.y * 0.05);
    let core = smoothstep(thick, thick - 5.0, abs(q.y)) * into * on;
    g = mix(g, light * 4.2, core);
    g += light * on
      * (0.55 * exp(-pow(length(q - vec2f(-6.0, 0.0)) / 11.0, 2.0)) + 0.5 * uniforms.level * exp(-pow(length((q - vec2f(14.5, 0.0)) / vec2f(3.5, 8.0)), 2.0)));
    // The rim gathers light, most of all next to the tube.
    let rim = smoothstep(0.74, 0.97, r) * smoothstep(1.0, 0.95, r);
    g += rim * (light * on * (0.35 + 1.1 * smoothstep(0.2, -0.9, n.x)) * (0.35 + 0.65 * uniforms.level) + vec3f(0.07, 0.075, 0.085));
    // A window somewhere behind us, faint in the glass.
    let pane = box(q - vec2f(-6.5, -12.0), vec2f(4.5, 2.6), 1.6);
    g += vec3f(0.16, 0.18, 0.21) * (1.0 - smoothstep(-1.0, 1.0, pane));
    c = mix(c, g, 1.0 - smoothstep(1.0 - soft / R, 1.0 + soft / R, r));
  }

  c = vec3f(1.0) - exp(-c * 1.25);
  c = pow(c, vec3f(0.88));
  c += vec3f((hash(floor(uv * nsh.size * nsh.scale)) - 0.5) / 200.0);
  return vec4f(c, 1.0);
}`;

function App() {
  setColorScheme("dark");
  const view = computed(() => {
    const { width, height } = windowSize();
    const space = height - PANEL - 32;
    const unit = Math.min(Math.max(Math.min(width / 380, space / 440), 0.7), 1.7);
    return { width, unit, lamp: { x: width / 2, y: Math.max(space * 0.41, 70 * unit) } };
  });

  const value = signal(SCENES[1].level);
  /** The light itself: it follows the hand at once, and glides to a level that was picked. */
  const light = createAnimatedValue(value() / 100);
  let gliding = false;
  const glide = async (to: number) => {
    gliding = true;
    const { finished } = await light.spring(to / 100, { stiffness: 190, damping: 27 });
    if (finished) gliding = false;
  };
  const change = (to: number) => {
    const far = Math.abs(to - value());
    value.set(to);
    if (reduceMotion()) light.set(to / 100);
    else if (gliding || far > 7) glide(to);
    else light.set(to / 100);
  };
  const pick = (to: number) => {
    value.set(to);
    if (reduceMotion()) light.set(to / 100);
    else {
      gliding = true;
      light.timing(to / 100, { duration: 420, easing: Easing.bezier(0.25, 0.8, 0.3, 1) }).then(({ finished }) => {
        if (finished) gliding = false;
      });
    }
  };

  return (
    <View style={{ flex: 1, backgroundColor: "#15130f", overflow: "hidden" }}>
      <Shader
        source={SCENE}
        uniforms={{ level: light, unit: view().unit, lamp: [view().lamp.x, view().lamp.y] }}
        style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }}
      />

      <Slider
        testID="lamp"
        value={value()}
        step={1}
        onChange={({ value: next }) => change(next as number)}
        accessibilityLabel={`${ROOM} light`}
        style={{
          position: "absolute",
          left: view().lamp.x - TUBE * view().unit,
          top: view().lamp.y - 28 * view().unit,
          width: 2 * TUBE * view().unit,
          height: 56 * view().unit,
        }}
        trackClass="h-full justify-center cursor-pointer"
        trackStyle={{ height: 56 * view().unit }}
        indicatorStyle={{ height: 8 * view().unit }}
        thumbClass="rounded-full cursor-grab focus-visible:outline-2 focus-visible:outline-offset-3 focus-visible:outline-white"
        thumbStyle={{ width: 44 * view().unit, height: 44 * view().unit }}
      />

      <View style={{ position: "absolute", left: 0, right: 0, bottom: 16, alignItems: "center", pointerEvents: "box-none" }}>
        <View
          style={{
            width: Math.min(view().width - 32, 400),
            height: PANEL,
            borderRadius: 26,
            padding: 20,
            justifyContent: "space-between",
            backgroundColor: "#1f1c18",
            borderWidth: 1,
            borderColor: "#332e27",
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 18, fontWeight: "600", color: "#f4efe7" }}>{ROOM}</Text>
            <Text style={{ fontSize: 18, fontWeight: "500", color: value() === 0 ? "#a69d90" : "#f4efe7", fontVariant: ["tabular-nums"] }}>
              {value() === 0 ? "Off" : `${Math.round(value())}%`}
            </Text>
          </View>
          <View style={{ flexDirection: "row", gap: 8 }}>
            {SCENES.map((scene) => (
              <Button
                onPress={() => pick(scene.level)}
                accessibilityState={{ pressed: value() === scene.level }}
                class="focus-visible:outline-2 focus-visible:outline-white active:scale-97"
                style={{
                  flex: 1,
                  height: 48,
                  borderRadius: 14,
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: value() === scene.level ? "#f0e4d2" : "#2d2822",
                  transitionProperty: "background-color",
                  transitionDuration: 160,
                }}
              >
                <Text style={{ fontSize: 15, fontWeight: "500", color: value() === scene.level ? "#211c15" : "#e6dfd4" }}>
                  {scene.name}
                </Text>
              </Button>
            ))}
          </View>
        </View>
      </View>
    </View>
  );
}

mount(App);
