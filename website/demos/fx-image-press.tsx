// Inspired by Image Compressor by Gabriel Obholz: https://memorabl.es/work/image-compressor
//
// A picture that is too big to send. It lies there as a soft block as thick as
// its file is large, in front of a slot as high as the limit. Press it down
// with a finger until it fits, then it goes through. Its surface shows what the
// smaller file will look like. The compression and the sending are simulated,
// and a picture of the visitor's own never leaves the page.
//
// What to take: `createSending` is the job and its limits. `Block` draws a
// picture and a height, from animated values; the finger, the slider and the
// button all move the same height.
import {
  type AnimatedValue,
  announce,
  cleanup,
  createAnimatedValue,
  Easing,
  effect,
  Image,
  mount,
  Picker,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button, Slider } from "nsh/base";

// ---- The picture that is there at first ------------------------------------

/** Hills behind hills in flat color, by day or in the evening: `hills(uv, evening)`. */
const HILLS = /* wgsl */ `
fn hash(p: vec2f) -> f32 {
  var q = fract(vec3f(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

fn ridge(x: f32, i: i32) -> f32 {
  if (i == 0) { return 0.47 - 0.085 * sin(x * 2.3 + 0.5) - 0.030 * sin(x * 5.1 + 1.0); }
  if (i == 1) { return 0.56 - 0.075 * sin(x * 2.9 + 3.3) - 0.018 * sin(x * 7.0); }
  if (i == 2) { return 0.68 - 0.085 * sin(x * 2.5 + 1.2) + 0.012 * sin(x * 6.3 + 2.0); }
  return 0.86 - 0.080 * sin(x * 2.2 + 4.1);
}

fn hills(uv: vec2f, evening: f32) -> vec3f {
  let p = vec2f(uv.x * 1.48, uv.y);
  let soft = 0.0016;
  var c = mix(mix(vec3f(0.66, 0.79, 0.81), vec3f(0.95, 0.91, 0.80), smoothstep(0.0, 0.5, p.y)), mix(vec3f(0.42, 0.40, 0.56), vec3f(0.96, 0.70, 0.55), smoothstep(0.0, 0.5, p.y)), evening);
  let sun = mix(vec2f(1.04, 0.22), vec2f(0.50, 0.33), evening);
  c = mix(c, mix(vec3f(0.99, 0.96, 0.86), vec3f(0.99, 0.86, 0.68), evening), smoothstep(soft, -soft, distance(p, sun) - 0.082));
  for (var i = 0; i < 4; i++) {
    let k = f32(i) / 3.0;
    let y = ridge(p.x, i);
    let day = mix(vec3f(0.60, 0.73, 0.70), vec3f(0.13, 0.31, 0.30), pow(k, 0.85));
    let late = mix(vec3f(0.72, 0.50, 0.55), vec3f(0.20, 0.17, 0.29), pow(k, 0.8));
    // Paler at the foot, where the haze lies.
    let tone = mix(mix(day, late, evening), mix(vec3f(0.90, 0.88, 0.78), vec3f(0.94, 0.68, 0.57), evening), 0.42 * (1.0 - 0.75 * k) * smoothstep(0.0, 0.26, p.y - y));
    if (i == 3) {
      // A row of cypresses on the slope behind.
      for (var t = 0; t < 7; t++) {
        let at = 0.19 + 0.052 * f32(t) + 0.016 * hash(vec2f(f32(t), 3.0)) + step(3.5, f32(t)) * 0.44;
        let tall = 0.066 + 0.040 * hash(vec2f(f32(t), 8.0));
        let up = (ridge(at, 2) + 0.012 - p.y) / tall;
        let wide = 0.0105 * sqrt(clamp(up * 3.0, 0.0, 1.0)) * sqrt(clamp(1.0 - up, 0.0, 1.0)) * 1.25;
        let tree = smoothstep(soft, -soft, abs(p.x - at) - wide) * step(0.0, up) * step(up, 1.0);
        c = mix(c, mix(vec3f(0.12, 0.27, 0.26), vec3f(0.19, 0.15, 0.27), evening), tree);
      }
    }
    c = mix(c, tone, smoothstep(-soft, soft, p.y - y));
  }
  return c + vec3f((hash(floor(uv * vec2f(900.0, 600.0))) - 0.5) * 0.018);
}
`;

// ---- The block, the wall and its slit --------------------------------------

/** Half the block's width and depth, and where the wall stands behind it. */
const HALF = { x: 170, y: 115 };
const WALL = 150;
// The camera looks straight ahead from above, so what stands upright stays
// upright, and floor, block and slit run to one point.
const FAR = 1100;
const EYE = 720;
/** The stage, and how far below the horizon its top is. */
const STAGE = { width: 500, height: 376, top: 468 };

const BLOCK = /* wgsl */ `
struct Uniforms { height: f32, slot: f32, away: f32, dent: f32, dent_x: f32, dent_y: f32, loss: f32, fits: f32, shown: f32, drawn: f32 }
${HILLS}
const HALF: vec2f = vec2f(170.0, 115.0);
const WALL: f32 = 150.0;
const FAR: f32 = 1100.0;
const EYE: f32 = 720.0;

fn rect(p: vec2f, b: vec2f, r: f32) -> f32 {
  let d = abs(p) - b + vec2f(r);
  return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - r;
}

fn top(p: vec2f) -> f32 {
  let d = p - vec2f(uniforms.dent_x, uniforms.dent_y);
  let edge = clamp(-rect(p, HALF, 12.0) / 14.0, 0.0, 1.0);
  let round = (1.0 - sqrt(max(1.0 - (1.0 - edge) * (1.0 - edge), 0.0))) * min(uniforms.height * 0.22, 7.0);
  return uniforms.height - round - uniforms.dent * min(uniforms.height * 0.20, 9.0) * exp(-dot(d, d) / 3600.0);
}

// Pressed, the sides give way a little.
fn block(q: vec3f) -> f32 {
  let up = clamp(q.z / max(uniforms.height * 0.78 - 1.0, 1.0), 0.0, 1.0);
  let belly = (0.6 + 4.0 * uniforms.dent) * sin(up * 3.1416) * min(uniforms.height / 40.0, 1.0);
  return max(rect(q.xy, HALF + vec2f(belly), 12.0), max((q.z - top(q.xy)) * 0.85, -q.z));
}

// The picture: the visitor's own, or drawn (1: by day, 2: in the evening).
fn at_point(uv: vec2f) -> vec3f {
  if (uniforms.drawn > 0.5) { return hills(uv, uniforms.drawn - 1.0); }
  return sample_content(uv).rgb;
}

// What the smaller file looks like: blocks, and fewer steps of light.
fn picture(p: vec2f) -> vec3f {
  let uv = clamp(p / HALF * vec2f(0.5, -0.5) + vec2f(0.5), vec2f(0.003), vec2f(0.997));
  let sharp = at_point(uv);
  if (uniforms.loss <= 0.0) { return sharp; }
  let cells = vec2f(120.0, 80.0);
  let rough = at_point((floor(uv * cells) + vec2f(0.5)) / cells);
  return mix(sharp, floor(rough * 18.0 + vec3f(0.5)) / 18.0, uniforms.loss);
}

fn shade(uv: vec2f) -> vec4f {
  let k = nsh.size.x / 500.0;
  let s = vec2f((uv.x - 0.5) * 500.0, uv.y * nsh.size.y / k + 468.0);
  let eye = vec3f(0.0, -FAR, EYE);
  let ray = normalize(vec3f(s.x, FAR, -s.y));
  let pixel = 1.0 / (k * nsh.scale);
  let sun = normalize(vec3f(-0.38, -0.42, 0.82));

  // The wall, or the floor in front of it.
  let w = eye + ray * ((WALL + FAR) / ray.y);
  let slit = max(rect(vec2f(w.x, w.z + 20.0), vec2f(180.0, uniforms.slot + 20.0), 4.0), -w.z);
  let floor_point = eye + ray * (-EYE / ray.z);
  let corner = smoothstep(46.0, 0.0, w.z) * step(0.0, w.z) + smoothstep(60.0, 0.0, WALL - floor_point.y) * step(w.z, 0.0);
  let wall = mix(vec3f(0.760, 0.800, 0.785), vec3f(0.800, 0.835, 0.818), clamp(w.z / 170.0, 0.0, 1.0));
  let ground = vec3f(0.905, 0.892, 0.862);
  var c = mix(ground, wall, smoothstep(-pixel, pixel, w.z)) * (1.0 - 0.055 * corner);

  // One shadow, away from the light, without an end.
  let near = max(rect(floor_point.xy - vec2f(6.0 + 0.10 * uniforms.height, uniforms.away), HALF - vec2f(6.0), 18.0), 0.0) / (15.0 + 0.16 * uniforms.height);
  let shadow = 0.36 * exp(-near * near) * uniforms.shown;
  if (w.z < 0.0) { c = mix(c, vec3f(0.30, 0.29, 0.29), shadow); }

  // The slit: a thin rim that says whether it fits, dark behind.
  var reach = (WALL + FAR) / ray.y;
  let rim = mix(vec3f(0.77, 0.30, 0.20), vec3f(0.18, 0.49, 0.36), uniforms.fits);
  c = mix(c, rim, smoothstep(3.0 + pixel, 3.0, slit) * step(0.0, w.z));
  let dark = mix(vec3f(0.250, 0.270, 0.270), vec3f(0.130, 0.145, 0.150), clamp(w.z / 24.0, 0.0, 1.0));
  let hole = smoothstep(pixel, 0.0, slit) * step(0.0, w.z);
  c = mix(c, dark, hole);
  if (hole > 0.5) { reach = 100000.0; }

  // The block.
  let origin = eye - vec3f(0.0, uniforms.away, 0.0);
  let low = (vec3f(-HALF - vec2f(8.0), 0.0) - origin) / ray;
  let high = (vec3f(HALF + vec2f(8.0), uniforms.height + 0.5) - origin) / ray;
  let first = max(max(min(low.x, high.x), min(low.y, high.y)), min(low.z, high.z));
  let final_t = min(min(max(low.x, high.x), max(low.y, high.y)), max(low.z, high.z));
  if (uniforms.shown > 0.0 && first < final_t && first < reach) {
    var at = first;
    var d = 1.0;
    var closest = 1000.0;
    for (var i = 0; i < 56; i++) {
      d = block(origin + ray * at);
      closest = min(closest, d);
      if (d < 0.06 || at > final_t) { break; }
      at += d * 0.82;
    }
    let cover = clamp(1.0 - (closest - 0.06) / pixel, 0.0, 1.0) * uniforms.shown;
    if (at < reach && cover > 0.0) {
      let q = origin + ray * min(at, final_t);
      let e = 0.7;
      let n = normalize(vec3f(block(q + vec3f(e, 0.0, 0.0)) - block(q - vec3f(e, 0.0, 0.0)), block(q + vec3f(0.0, e, 0.0)) - block(q - vec3f(0.0, e, 0.0)), block(q + vec3f(0.0, 0.0, e)) - block(q - vec3f(0.0, 0.0, e))));
      let light = max(dot(n, sun), 0.0);
      let lid = smoothstep(0.35, 0.75, n.z) * smoothstep(1.4, 0.4, rect(q.xy, HALF, 12.0));
      // A few sheets of warm paper, as many however thin it gets.
      let up = clamp(q.z / max(uniforms.height, 1.0), 0.0, 1.0);
      let sheets = 9.0;
      let from_line = (0.5 - abs(fract(up * sheets) - 0.5)) * uniforms.height / sheets;
      let line = smoothstep(0.7, 0.1, from_line) * clamp(uniforms.height / sheets / 3.0, 0.0, 1.0) * step(0.06, up) * step(up, 0.95);
      let side = vec3f(0.985, 0.962, 0.915) * (0.80 + 0.33 * light) * (1.0 - 0.10 * line) * (0.90 + 0.10 * smoothstep(0.0, 0.25, up));
      let lit = picture(q.xy) * (1.0 + 0.8 * (light - sun.z));
      var body = mix(side, lit, lid);
      // Dark as it goes in.
      body = mix(body, vec3f(0.130, 0.145, 0.150), smoothstep(WALL - 4.0, WALL + 40.0, q.y + uniforms.away));
      c = mix(c, body, cover);
    }
  }
  return vec4f(clamp(c, vec3f(0.0), vec3f(1.0)), 1.0);
}`;

// ---- The job ---------------------------------------------------------------

interface Picture {
  name: string;
  /** In MB. */
  size: number;
  /** One of the visitor's own; else drawn, `kind` 1 or 2. */
  src?: string;
  kind: number;
  /** Simulates a connection lost the first time. */
  fails?: boolean;
}

interface Place {
  name: string;
  /** In MB. */
  limit: number;
}

const PLACES: Place[] = [
  { name: "Mail", limit: 5 },
  { name: "Chat", limit: 2 },
  { name: "Web form", limit: 1 },
];

const PICTURES: Picture[] = [
  { name: "Hills, morning.jpg", size: 12, kind: 1 },
  { name: "Hills, evening, second try with the sun lower.jpg", size: 8.6, kind: 2, fails: true },
];

type State = "ready" | "sending" | "sent" | "failed";

const tenth = (n: number) => Math.round(n * 10) / 10;

/** What is sent, where to, and how small. Replace the timer by a real upload. */
function createSending(onEnd: (state: State) => void) {
  const picture = signal(PICTURES[0]!);
  const place = signal(PLACES[0]!);
  const size = signal(picture().size);
  const state = signal<State>("ready");
  let lost = false;
  let next = 1;
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));
  const least = () => Math.max(0.1, tenth(picture().size * 0.04));
  const show = (to: Picture) => {
    clearTimeout(timer);
    lost = false;
    picture.set(to);
    size.set(to.size);
    state.set("ready");
  };
  return {
    picture, place, size, state, least, show,
    fits: () => size() <= place().limit,
    resize(to: number) {
      if (state() === "failed") state.set("ready");
      size.set(tenth(Math.max(least(), Math.min(picture().size, to))));
    },
    send() {
      state.set("sending");
      timer = setTimeout(() => {
        const fails = picture().fails && !lost;
        lost = true;
        state.set(fails ? "failed" : "sent");
        onEnd(state());
      }, 1300);
    },
    stop() {
      clearTimeout(timer);
      state.set("ready");
    },
    another: () => show(PICTURES[next++ % PICTURES.length]!),
  };
}

/** How it will look, from the megabytes left of it. */
const looks = (size: number, full: number) => {
  const left = size / full;
  if (left > 0.6) return "Looks the same";
  if (left > 0.3) return "Hard to tell apart";
  if (left > 0.12) return "A little rough up close";
  return "Blocks show";
};

// ---- Parts -----------------------------------------------------------------

const PAGE = "#f5f3ee";
const FIELD = "#e6e3db";
const INK = "#20302d";
const MUTED = "#5b6562";
const GREEN = "#1f4a41";
const RED = "#a5341f";
const FOCUS = { outlineWidth: 2, outlineColor: "#2b6fd6", outlineOffset: 2 } as const;

/** The stage: the picture as a block of `height`, before a slot of `slot`. */
function Block(props: {
  picture: Picture;
  width: number;
  height: AnimatedValue;
  slot: AnimatedValue;
  away: AnimatedValue;
  shown: AnimatedValue;
  dent: AnimatedValue;
  dentX: AnimatedValue;
  dentY: AnimatedValue;
  loss: number;
  fits: boolean;
  onError: () => void;
}) {
  const size = () => ({ width: props.width, height: (props.width * STAGE.height) / STAGE.width });
  return (
    <ShaderEffect
      source={BLOCK}
      uniforms={{
        height: props.height,
        slot: props.slot,
        away: props.away,
        dent: props.dent,
        dent_x: props.dentX,
        dent_y: props.dentY,
        loss: props.loss,
        fits: props.fits ? 1 : 0,
        shown: props.shown,
        drawn: props.picture.src ? 0 : props.picture.kind,
      }}
      style={size()}
    >
      <If when={props.picture.src}>
        <Image src={props.picture.src!} onError={props.onError} style={{ ...size(), objectFit: "cover" }} />
      </If>
    </ShaderEffect>
  );
}

// ---- The app ---------------------------------------------------------------

function App() {
  setColorScheme("light");
  const width = () => Math.max(300, Math.min(620, windowSize().width - 24, ((windowSize().height - 250) * STAGE.width) / STAGE.height));
  const scale = () => width() / STAGE.width;

  const sending = createSending((state) => {
    if (state === "sent") announce(`${sending.picture().name} is sent`);
    else {
      announce("Not sent. The connection was lost.");
      away.spring(0, { stiffness: 170, damping: 24 });
    }
  });
  const { picture, place, size, state } = sending;

  // Height is size: the largest picture is as high as the stage takes.
  const unit = () => 104 / Math.max(12, picture().size);
  const thick = (megabytes: number) => Math.max(2, megabytes * unit());
  const height = createAnimatedValue(thick(size()));
  const slot = createAnimatedValue(thick(place().limit) + 3);
  const away = createAnimatedValue(0);
  const shown = createAnimatedValue(1);
  const dent = createAnimatedValue(0);
  const dentX = createAnimatedValue(0);
  const dentY = createAnimatedValue(0);
  const finger = createAnimatedValue(0);
  const still = () => reduceMotion();
  const glide = (value: AnimatedValue, to: number, duration = 260) =>
    value.timing(to, { duration: still() ? 0 : duration, easing: Easing.out(Easing.cubic) });

  effect(() => {
    glide(slot, thick(place().limit) + 3);
  });

  // By hand. The top follows the finger: a point of height is this far on the screen.
  const rise = () => scale();
  const held = signal(false);
  let touch = { x: 0, y: 0 };
  let last = { x: 0, y: 0 };
  let from = 0;
  const under = (x: number) => dentX.set(Math.max(-HALF.x, Math.min(HALF.x, (x - width() / 2) / scale())));
  const press = () => {
    // The height follows the finger to the point, the size in tenths.
    const to = (from - (last.y - touch.y) / rise()) / unit();
    sending.resize(to);
    height.set(thick(Math.max(sending.least(), Math.min(picture().size, to))));
    under(last.x);
  };
  const resize = (to: number) => {
    problem.set("");
    sending.resize(to);
    glide(height, thick(size()));
  };

  const problem = signal("");
  const over = signal(false);
  const busy = () => state() === "sending" || state() === "sent";
  const send = () => {
    sending.send();
    glide(away, 330, 700);
  };
  const stop = () => {
    sending.stop();
    if (still()) away.set(0);
    else away.spring(0, { stiffness: 170, damping: 24 });
  };
  const arrive = (show: () => void) => {
    const old = picture().src;
    problem.set("");
    show();
    if (old) URL.revokeObjectURL(old);
    away.set(0);
    height.set(thick(size()));
    shown.set(still() ? 1 : 0);
    glide(shown, 1, 220);
  };
  const take = (files: { file: File | null; name: string; type: string }[]) => {
    const found = files.find((f) => f.file && f.type.startsWith("image/"));
    if (!found) {
      if (files.length) problem.set("That is not a picture.");
      return;
    }
    const file = found.file!;
    arrive(() => sending.show({ name: found.name, size: Math.max(0.1, tenth(file.size / 1e6)), src: URL.createObjectURL(file), kind: 0 }));
  };
  const unreadable = () => {
    arrive(() => sending.show(PICTURES[0]!));
    problem.set("That picture cannot be read.");
  };
  const browse = async () => take(await Picker.pickFiles({ filters: [{ name: "Images", extensions: ["jpg", "jpeg", "png", "webp"] }] }));

  const mb = (n: number) => `${n.toFixed(1)} MB`;
  const main = () => {
    if (state() === "sending") return { label: "Stop", onPress: stop, solid: false };
    if (state() === "sent") return { label: "Next picture", onPress: () => arrive(sending.another), solid: false };
    if (!sending.fits()) return { label: `Press to ${place().limit} MB`, onPress: () => resize(place().limit), solid: true };
    return { label: state() === "failed" ? "Try again" : "Send", onPress: send, solid: true };
  };
  const line = () => {
    if (problem()) return problem();
    switch (state()) {
      case "sending": return `Sending ${mb(size())}`;
      case "sent": return `Sent, ${mb(size())}`;
      case "failed": return "Not sent. The connection was lost.";
      default: return sending.fits() ? looks(size(), picture().size) : `Too big. Press the picture down to ${place().limit} MB.`;
    }
  };
  const bad = () => !!problem() || state() === "failed" || (state() === "ready" && !sending.fits());

  // The words on the wall stand where the shader puts the wall.
  const onWall = (z: number) => (((EYE - z) * FAR) / (FAR + WALL) - STAGE.top) * scale();

  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }}>
      <View style={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 20 }}>
        <View style={{ width: width(), gap: 14 }}>
          <View
            onFileDragEnter={() => over.set(true)}
            onFileDragLeave={() => over.set(false)}
            onFileDrop={(e) => {
              over.set(false);
              if (state() !== "sending") take(e.files);
            }}
            style={{
              width: width(),
              height: STAGE.height * scale(),
              borderRadius: 16,
              overflow: "hidden",
              outlineWidth: over() ? 3 : 0,
              outlineColor: "#2b6fd6",
              outlineOffset: 3,
            }}
          >
            <Block
              picture={picture()}
              width={width()}
              height={height}
              slot={slot}
              away={away}
              shown={shown}
              dent={dent}
              dentX={dentX}
              dentY={dentY}
              loss={Math.max(0, Math.min(1, 1.15 - (size() / picture().size) * 4.2)) * 0.85}
              fits={sending.fits()}
              onError={unreadable}
            />
            <View style={{ position: "absolute", left: 0, right: 0, top: onWall(158), alignItems: "center", pointerEvents: "none" }}>
              <Text
                style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: INK }}
              >{`${place().name}, up to ${place().limit} MB`}</Text>
            </View>
            <View
              testID="block"
              accessibilityElementsHidden
              pan={{ y: finger }}
              onTouchStart={(e) => {
                touch = last = { x: e.locationX, y: e.pageY };
                if (busy()) return;
                under(e.locationX);
                dent.timing(1, { duration: still() ? 0 : 120 });
              }}
              onPanStart={() => {
                if (busy()) return;
                problem.set("");
                from = thick(size());
                held.set(true);
                press();
              }}
              onTouchMove={(e) => {
                last = { x: e.locationX, y: e.pageY };
                if (held()) press();
              }}
              onTouchEnd={() => dent.spring(0, { stiffness: 210, damping: 24 })}
              onPanEnd={() => {
                held.set(false);
                dent.spring(0, { stiffness: 210, damping: 24 });
              }}
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: "38%",
                bottom: 0,
                cursor: busy() ? "default" : held() ? "grabbing" : "grab",
              }}
            />
          </View>

          <View style={{ paddingHorizontal: 4, gap: 10 }}>
            <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 12 }}>
              <Text
                style={{ fontSize: 38, lineHeight: 42, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"], letterSpacing: -0.8 }}
              >
                {mb(size())}
              </Text>
              <View style={{ flex: 1, paddingBottom: 4 }}>
                <Text style={{ fontSize: 13, lineHeight: 17, color: INK, numberOfLines: 1 }}>{picture().name}</Text>
                <View style={{ flexDirection: "row", gap: 8 }}>
                  <Text style={{ fontSize: 13, lineHeight: 17, color: MUTED }}>{`Was ${mb(picture().size)}`}</Text>
                  <Button
                    onPress={browse}
                    disabled={state() === "sending"}
                    accessibilityLabel="Choose another picture"
                    hitSlop={10}
                    focusVisibleStyle={FOCUS}
                    activeStyle={{ opacity: 0.6 }}
                    style={{ borderRadius: 3 }}
                  >
                    <Text
                      style={{ fontSize: 13, lineHeight: 17, color: state() === "sending" ? MUTED : INK, textDecorationLine: "underline" }}
                    >
                      Choose another
                    </Text>
                  </Button>
                </View>
              </View>
            </View>
            <View>
              <Slider
                accessibilityLabel="Size in megabytes"
                min={sending.least()}
                max={picture().size}
                step={0.1}
                value={size()}
                disabled={busy()}
                onChange={(e) => {
                  sending.resize(Number(e.value));
                  height.set(thick(size()));
                }}
                trackStyle={{ height: 24, justifyContent: "center" }}
                indicatorStyle={{ height: 4, borderRadius: 2, backgroundColor: "#d5d1c6" }}
                rangeStyle={{ backgroundColor: sending.fits() ? "#2e7d5c" : "#c44c33", borderRadius: 2 }}
                thumbClass="focus-visible:outline-2 focus-visible:outline-offset-3 focus-visible:outline-[#20302d]"
                thumbStyle={{
                  width: 20,
                  height: 20,
                  borderRadius: 10,
                  backgroundColor: "#ffffff",
                  boxShadow: "0 0 0 1px #20302d33, 0 2px 5px #20302d33",
                }}
              />
              <If when={place().limit < picture().size}>
                <View
                  style={{
                    position: "absolute",
                    top: 22,
                    left: `${((place().limit - sending.least()) / (picture().size - sending.least())) * 100}%`,
                    width: 2,
                    height: 7,
                    marginLeft: -1,
                    borderRadius: 1,
                    backgroundColor: MUTED,
                  }}
                />
              </If>
            </View>
            <View accessibilityLiveRegion="polite">
              <Text style={{ fontSize: 14, lineHeight: 20, color: bad() ? RED : INK }}>{line()}</Text>
            </View>
            <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", gap: 10 }}>
              <View
                role="radiogroup"
                accessibilityLabel="Send to"
                style={{ flexDirection: "row", padding: 3, borderRadius: 11, backgroundColor: FIELD }}
              >
                <Each of={PLACES}>
                  {(to) => (
                    <Button
                      onPress={() => place.set(to())}
                      disabled={busy()}
                      role="radio"
                      accessibilityState={{ checked: place() === to() }}
                      accessibilityLabel={`${to().name}, up to ${to().limit} MB`}
                      focusVisibleStyle={FOCUS}
                      style={{
                        height: platform.desktop ? 32 : 40,
                        paddingHorizontal: 12,
                        borderRadius: 8,
                        justifyContent: "center",
                        backgroundColor: place() === to() ? "#ffffff" : "#ffffff00",
                        transitionProperty: "colors",
                        transitionDuration: 130,
                      }}
                    >
                      <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: place() === to() ? INK : MUTED }}>
                        {to().name}
                      </Text>
                    </Button>
                  )}
                </Each>
              </View>
              <Button
                onPress={main().onPress}
                hoverStyle={{ backgroundColor: main().solid ? "#2b6055" : "#dad6cc" }}
                activeStyle={{ scale: 0.97 }}
                focusVisibleStyle={FOCUS}
                style={{
                  height: platform.desktop ? 38 : 46,
                  minWidth: 116,
                  paddingHorizontal: 16,
                  borderRadius: 10,
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: main().solid ? GREEN : FIELD,
                  transitionProperty: "colors, transform",
                  transitionDuration: 130,
                }}
              >
                <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "500", color: main().solid ? "#ffffff" : INK }}>
                  {main().label}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
