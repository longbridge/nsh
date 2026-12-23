import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  effect,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  shadersAvailable,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button, Slider } from "nsh/base";
import { Icon, type IconName, sliderFill, sliderLook } from "./palette";

// A tab bar of Liquid Glass. One shader draws the whole piece: it reads what is
// behind the bar (`sample_backdrop`), frosts it, bends it along the edges and
// lights the rim, then draws the bar's own icons and labels (`sample_content`)
// through the lens of the selected pill. Springs and the drag feed its uniforms
// natively. The avatar's menu is the same shape grown taller, not a second one.
//
// Inspired by Liquid Glass Tab Bar with Expanding Status Menu: https://kitesmotion.com/a/liquid-glass-tab-bar-with-expanding-status-menu-930074
const BAR = 64;
const ROW = 46;
const MENU = { width: 232, height: ROW * 3 + 16 };
/** How far around its box the shader draws: the shadow and the lifted pill. */
const PAD = 28;
const INSET = 4;

const GLASS = /* wgsl */ `
struct Uniforms {
  x: f32, trail: f32, step: f32, last: f32, held: f32, open: f32,
  refraction: f32, frost: f32, dim: f32, pad: f32, menu: vec2f,
}
const BAR = ${BAR}.0;
const INSET = ${INSET}.0;
const LUMA = vec3f(0.2126, 0.7152, 0.0722);

fn rounded(p: vec2f, center: vec2f, half: vec2f, radius: f32) -> f32 {
  let r = min(radius, min(half.x, half.y));
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// The piece of glass: the bar, and a column that grows out of its end. The two
// join with a fillet, only in the corner between them.
fn glass(p: vec2f) -> f32 {
  let size = nsh.size;
  let bar = rounded(p, vec2f(size.x * 0.5, size.y - BAR * 0.5), vec2f(size.x, BAR) * 0.5, BAR * 0.5);
  if (uniforms.open <= 0.001) { return bar; }
  let grown = vec2f(BAR) + (uniforms.menu + vec2f(-BAR, 0.0)) * vec2f(uniforms.open);
  let column = rounded(p, size - grown * 0.5, grown * 0.5, BAR * 0.5);
  let corner = smoothstep(size.y - BAR * 0.4, size.y - BAR, p.y) * smoothstep(0.0, 40.0, size.x - p.x);
  let k = 30.0 * corner * smoothstep(0.0, 0.35, uniforms.open) + 0.001;
  let h = max(k - abs(bar - column), 0.0) / k;
  return min(bar, column) - h * h * k * 0.25;
}

struct Pill { center: vec2f, half: vec2f, lift: f32 }

// The pill between a quick and a slow spring: their gap is its stretch. While it
// moves or is held it lifts off the bar, larger and clear.
fn pill() -> Pill {
  // Past the ends the pill gives a little, like rubber.
  let over = uniforms.x - clamp(uniforms.x, 0.0, uniforms.last);
  let at = clamp(uniforms.x, 0.0, uniforms.last) + over / (1.0 + abs(over) * 0.12);
  let gap = (uniforms.trail - at) * (1.0 - clamp(uniforms.held, 0.0, 1.0));
  let stretch = min(abs(gap) / uniforms.step, 1.0);
  let lift = clamp(max(uniforms.held, stretch * 2.2), 0.0, 1.0);
  let center = vec2f(INSET + uniforms.step * 0.5 + at + gap * 0.5, nsh.size.y - BAR * 0.5);
  let half = vec2f(uniforms.step * 0.5 + abs(gap) * 0.5, BAR * 0.5 - INSET - stretch * 5.0);
  return Pill(center, half + vec2f(7.0, 7.0) * lift, lift);
}

fn behind(p: vec2f) -> vec4f {
  return sample_backdrop(p / nsh.size);
}

// A disc of samples on a golden spiral, turned by a different angle at every
// pixel: what is too fine for the samples becomes an even grain, not dots.
fn disc(p: vec2f, radius: f32, count: i32, turn: f32) -> vec3f {
  var sum = vec4f(0.0);
  for (var i = 0; i < count; i++) {
    let t = (f32(i) + 0.5) / f32(count);
    let a = f32(i) * 2.39996 + turn;
    let c = behind(p + vec2f(cos(a), sin(a)) * sqrt(t) * radius);
    sum += vec4f(c.rgb * c.a, c.a) * exp(-2.2 * t);
  }
  return sum.rgb / max(sum.a, 0.001);
}

// What the glass takes in: the picture lightly frosted, and the color of all
// that is around it, which makes the piece glow with its surroundings.
fn frosted(p: vec2f, turn: f32) -> vec3f {
  // The menu, a larger piece with lines to read, frosts more than the bar.
  let menu = uniforms.open * smoothstep(nsh.size.y - BAR + 8.0, nsh.size.y - BAR - 24.0, p.y);
  let radius = uniforms.frost + 12.0 * max(menu, 0.0);
  return mix(disc(p, radius, 24, turn), disc(p, 44.0 + radius, 32, turn), 0.6);
}

// Dark glass: lightness runs along a curve that lifts black and holds white
// back, so white labels stay readable, and color passes through whole.
fn material(c: vec3f) -> vec3f {
  let l = dot(c, LUMA);
  let body = vec3f(0.165 + 0.497 * (1.0 - exp(-2.05 * l))) + (c - vec3f(l)) * 1.2;
  return mix(clamp(body, vec3f(0.0), vec3f(1.0)), vec3f(0.07, 0.08, 0.10), uniforms.dim);
}

fn over(top: vec4f, under: vec3f) -> vec3f {
  return mix(under, top.rgb, top.a);
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let aa = 0.7 / nsh.scale;
  let d = glass(p);
  let lens = pill();
  let e = rounded(p, lens.center, lens.half, 100.0);
  let inside = 1.0 - smoothstep(-aa, aa, d);
  let in_pill = (1.0 - smoothstep(-aa, aa, e)) * max(inside, lens.lift);

  // Outside: a soft shadow, a little lower than the glass.
  let fade = 1.0 - smoothstep(uniforms.pad * 0.55, uniforms.pad, min(d, e));
  let shadow = 0.14 * exp(-max(glass(p - vec2f(0.0, 7.0)), 0.0) / 11.0) * fade;
  if (inside + in_pill <= 0.0) { return vec4f(0.0, 0.0, 0.0, shadow); }

  let pixel = p * nsh.scale;
  let turn = 6.2832 * fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
  let g = 0.5;
  var color = vec3f(0.0);

  if (inside > 0.0) {
    var n = vec2f(glass(p + vec2f(g, 0.0)) - glass(p - vec2f(g, 0.0)), glass(p + vec2f(0.0, g)) - glass(p - vec2f(0.0, g)));
    n /= max(length(n), 0.001);
    let depth = max(-d, 0.0);
    // The edge band gathers what lies further in, more towards the outline.
    let band = 1.0 - clamp(depth / 20.0, 0.0, 1.0);
    let bent = p - n * band * band * uniforms.refraction;
    color = material(frosted(bent, turn));
    // Thickness, then the rim: a hairline lit from above and answered below.
    color *= 1.0 - 0.05 * smoothstep(1.0, 4.0, depth) * (1.0 - smoothstep(5.0, 20.0, depth)) * max(-n.y, 0.0);
    let line = smoothstep(1.5, 0.5, depth);
    color += (vec3f(0.08) + color * 0.22) * line * (0.2 + 0.8 * n.y * n.y);
  }

  // The bar's own content. The menu's rows show once the glass is there.
  var content = sample_content(uv);
  let rows = smoothstep(nsh.size.y - BAR - 1.0, nsh.size.y - BAR + 1.0, p.y);
  content.a *= max(rows, smoothstep(0.55, 1.0, uniforms.open)) * inside;
  color = over(vec4f(content.rgb, content.a), color);

  if (in_pill > 0.0) {
    let q = p - lens.center;
    var m = vec2f(rounded(q + vec2f(g, 0.0), vec2f(0.0), lens.half, 100.0) - rounded(q - vec2f(g, 0.0), vec2f(0.0), lens.half, 100.0),
      rounded(q + vec2f(0.0, g), vec2f(0.0), lens.half, 100.0) - rounded(q - vec2f(0.0, g), vec2f(0.0), lens.half, 100.0));
    m /= max(length(m), 0.001);
    let depth = max(-e, 0.0);
    let band = 1.0 - clamp(depth / 20.0, 0.0, 1.0);
    let bend = m * band * band * uniforms.refraction;
    // Resting, the pill is a lighter patch of the bar. Lifted, it is a clear
    // lens: what is behind comes through larger, its colors apart at the rim.
    let resting = mix(color, vec3f(1.0), 0.15);
    let at = lens.center + q * 0.94 - bend * 0.75;
    let split = bend * 0.12;
    let r = behind(at + split);
    let c = behind(at);
    let b = behind(at - split);
    var clear = vec3f(r.r, c.g, b.b) * 0.90 + vec3f(0.10);
    clear = mix(clear, vec3f(0.07, 0.08, 0.10), uniforms.dim * 0.6);
    var body = mix(resting, clear, lens.lift);
    // Icons and labels grow with the lens.
    let through = lens.center + q / (1.0 + 0.14 * lens.lift) - bend * 0.1 * lens.lift;
    let glyph = sample_content(through / nsh.size);
    // Over something bright the lens turns them dark.
    let ink = mix(vec3f(1.0), vec3f(0.08, 0.09, 0.12), smoothstep(0.58, 0.72, dot(body, LUMA)));
    body = over(vec4f(ink, glyph.a * lens.lift), body);
    let line = smoothstep(1.6, 0.4, depth);
    body += (vec3f(0.12) + body * 0.4) * line * (0.2 + 0.8 * abs(dot(m, normalize(vec2f(-0.4, -1.0))))) * (0.15 + 0.85 * lens.lift);
    color = mix(color, body, in_pill);
  } else {
    // A lifted pill throws a little shade on the bar.
    color *= 1.0 - 0.22 * lens.lift * exp(-e / 5.0);
  }
  let alpha = max(inside, in_pill);
  return vec4f(color, alpha + (1.0 - alpha) * shadow);
}`;

const TABS: { label: string; icon: IconName }[] = [
  { label: "Posters", icon: "photos" },
  { label: "Search", icon: "search" },
  { label: "Saved", icon: "heart" },
  { label: "Sounds", icon: "media" },
];

const STATUSES = [
  { label: "Online", color: "#34d27b" },
  { label: "Idle", color: "#ffb43a" },
  { label: "Do not disturb", color: "#ff5c5c" },
];

// ---- The posters behind the glass: flat shapes, drawn here ----

const INKS = [
  ["#ff5a36", "#ffd23f", "#2b1a5a", "#fff3df"],
  ["#1746d1", "#ff8fb8", "#ffe14d", "#eef3ff"],
  ["#0a8f6a", "#d5f25a", "#043b36", "#fff6e3"],
  ["#ef2f6c", "#3ad0ff", "#3b0d3a", "#ffe9f0"],
  ["#f5b700", "#e2341d", "#173b57", "#fffaf0"],
  ["#6b3df0", "#ff9a3d", "#12c2a9", "#f3ecff"],
];
const TITLES = ["Night Swim", "Paper Moon", "Greenhouse", "Slow Signal", "Dry Season", "Cold Open", "Low Tide", "Field Notes"];

type Paint = (cx: CanvasRenderingContext2D, w: number, h: number, ink: string[]) => void;
const disc = (cx: CanvasRenderingContext2D, x: number, y: number, r: number, color: string) => {
  cx.fillStyle = color;
  cx.beginPath();
  cx.arc(x, y, r, 0, Math.PI * 2);
  cx.fill();
};
const POSTERS: Paint[] = [
  // Rings.
  (cx, w, h, ink) => {
    for (let i = 7; i > 0; i--) disc(cx, w / 2, h * 0.52, (w * 0.52 * i) / 7, ink[i % 2 ? 1 : 2]);
  },
  // A sun behind blinds.
  (cx, w, h, ink) => {
    disc(cx, w * 0.5, h * 0.44, w * 0.38, ink[1]);
    cx.fillStyle = ink[2];
    for (let i = 0; i < 7; i++) cx.fillRect(0, h * (0.42 + i * 0.085), w, h * (0.012 + i * 0.009));
  },
  // Quarter circles on a grid.
  (cx, w, h, ink) => {
    const s = w / 3;
    for (let i = 0; i < 12; i++) {
      const x = (i % 3) * s;
      const y = Math.floor(i / 3) * s;
      const turn = (i * 7) % 4;
      cx.fillStyle = ink[1 + ((i * 5) % 3)];
      cx.beginPath();
      cx.moveTo(x + (turn === 1 || turn === 2 ? s : 0), y + (turn > 1 ? s : 0));
      cx.arc(x + (turn === 1 || turn === 2 ? s : 0), y + (turn > 1 ? s : 0), s, (turn * Math.PI) / 2, ((turn + 1) * Math.PI) / 2);
      cx.fill();
    }
  },
  // Dots that grow.
  (cx, w, h, ink) => {
    for (let i = 0; i < 48; i++) {
      const row = Math.floor(i / 6);
      disc(cx, (w * ((i % 6) + 0.5)) / 6, (h * (row + 0.5)) / 8, w * (0.018 + row * 0.0085), ink[(i + row) % 5 ? 1 : 3]);
    }
  },
  // Stripes cut by a disc.
  (cx, w, h, ink) => {
    for (let i = 0; i < 5; i++) {
      cx.fillStyle = ink[1 + (i % 3)];
      cx.fillRect(w * (0.1 + i * 0.17), h * 0.08, w * 0.1, h * 0.84);
    }
    disc(cx, w * 0.62, h * 0.66, w * 0.27, ink[0]);
    disc(cx, w * 0.62, h * 0.66, w * 0.19, ink[3]);
  },
];

function Poster(props: { index: number }) {
  const ink = () => INKS[props.index % INKS.length];
  return (
    <View style={{ flex: 1, gap: 8 }}>
      <Canvas
        accessibilityLabel={`Poster: ${TITLES[props.index % TITLES.length]}`}
        style={{ width: "100%", aspectRatio: 0.78, borderRadius: 14, overflow: "hidden", backgroundColor: ink()[0] }}
        draw={(cx, { width, height }) => POSTERS[(props.index * 3) % POSTERS.length](cx, width, height, ink())}
      />
      <Text style={{ fontSize: 14, fontWeight: "600", color: "#eceef1" }}>{TITLES[props.index % TITLES.length]}</Text>
    </View>
  );
}

// ---- The bar ----

const refraction = signal(20);
const frost = signal(1);
const dim = signal(0);
const stiffness = signal(420);

function GlassBar() {
  const width = () => Math.min(400, windowSize().width - 32);
  const step = () => (width() - BAR - INSET) / TABS.length;
  const tab = signal(0);
  const status = signal(0);
  const open = signal(false);
  // The rows stay until the glass has closed over them.
  const rows = signal(false);

  const x = createAnimatedValue(0);
  const trail = createAnimatedValue(0);
  const held = createAnimatedValue(0);
  const grown = createAnimatedValue(0);
  const last = () => step() * (TABS.length - 1);
  const thumb = x.interpolate({ inputRange: [0, 2000], outputRange: [0, 2000] });

  // A new width moves the pill with its tab, at once.
  effect(() => {
    const at = step() * untracked(tab);
    x.set(at);
    trail.set(at);
  });

  const select = (index: number, velocity?: number) => {
    tab.set(index);
    const to = index * step();
    if (reduceMotion()) {
      x.set(to);
      trail.set(to);
      return;
    }
    const k = stiffness();
    x.spring(to, { stiffness: k, damping: 1.55 * Math.sqrt(k), velocity });
    trail.spring(to, { stiffness: k * 0.45, damping: 1.7 * Math.sqrt(k * 0.45) });
  };

  const show = async (next: boolean) => {
    open.set(next);
    if (next) rows.set(true);
    if (reduceMotion()) grown.set(next ? 1 : 0);
    else await grown.spring(next ? 1 : 0, next ? { stiffness: 260, damping: 24 } : { stiffness: 320, damping: 34 });
    if (!open()) rows.set(false);
  };

  return (
    <>
      <If when={open()}>
        <View accessibilityLabel="Close the status menu" onPress={() => show(false)} style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }} />
      </If>
      <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, right: 0, bottom: 20, alignItems: "center" }}>
        <ShaderEffect
          testID="glass"
          source={GLASS}
          maxSampleOffset={PAD}
          uniforms={{
            x,
            trail,
            step: step(),
            last: last(),
            held,
            open: grown,
            refraction: refraction(),
            frost: Math.max(frost(), 0.01),
            dim: dim() / 100,
            pad: PAD,
            menu: [MENU.width, MENU.height],
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape" && open()) show(false);
          }}
          style={{ pointerEvents: "box-none", width: width(), height: BAR + MENU.height, justifyContent: "flex-end" }}
        >
          <If when={rows()}>
            <View
              role="menu"
              accessibilityLabel="Status"
              style={{ position: "absolute", right: 0, bottom: BAR, width: MENU.width, height: MENU.height, padding: 8 }}
            >
              <Each of={STATUSES}>
                {(item, index) => (
                  <Button
                    role="menuitemradio"
                    accessibilityState={{ checked: status() === index() }}
                    onPress={() => {
                      status.set(index());
                      show(false);
                    }}
                    class="hover:bg-white/10 active:bg-white/20 focus-visible:bg-white/20"
                    style={{ height: ROW, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 14, borderRadius: 23 }}
                  >
                    <View style={{ width: 12, height: 12, borderRadius: 6, backgroundColor: item().color }} />
                    <Text style={{ flex: 1, fontSize: 16, fontWeight: "500", color: "#ffffff" }}>{item().label}</Text>
                    <If when={status() === index()}>
                      <Icon name="check" size={18} tint="#ffffff" />
                    </If>
                  </Button>
                )}
              </Each>
            </View>
          </If>
          <View style={{ height: BAR, flexDirection: "row", paddingLeft: INSET }}>
            <Each of={TABS}>
              {(item, index) => (
                <Button
                  testID={`tab-${index()}`}
                  role="tab"
                  accessibilityLabel={item().label}
                  accessibilityState={{ selected: tab() === index() }}
                  onPress={() => select(index())}
                  class="focus-visible:bg-white/20"
                  style={{
                    width: step(),
                    height: BAR - INSET * 2,
                    marginTop: INSET,
                    alignItems: "center",
                    justifyContent: "center",
                    gap: 3,
                    borderRadius: BAR / 2,
                    backgroundColor: !shadersAvailable() && tab() === index() ? "#3a4150" : undefined,
                  }}
                >
                  <Icon name={item().icon} size={23} tint="#ffffff" />
                  <Text style={{ fontSize: 11, fontWeight: "600", color: "#ffffff" }}>{item().label}</Text>
                </Button>
              )}
            </Each>
            <Button
              testID="status"
              accessibilityLabel={`Status: ${STATUSES[status()].label}`}
              accessibilityState={{ expanded: open() }}
              onPress={() => show(!open())}
              style={{ width: BAR, height: BAR, alignItems: "center", justifyContent: "center" }}
            >
              <View style={{ width: 42, height: 42, borderRadius: 21, overflow: "hidden", backgroundColor: "#ffcf5c", alignItems: "center" }}>
                <View style={{ position: "absolute", top: 9, width: 15, height: 15, borderRadius: 8, backgroundColor: "#3a1d6e" }} />
                <View style={{ position: "absolute", top: 27, width: 28, height: 28, borderRadius: 14, backgroundColor: "#3a1d6e" }} />
              </View>
              <View style={{ position: "absolute", right: 9, bottom: 9, width: 15, height: 15, borderRadius: 8, borderWidth: 2, borderColor: "#23262e", backgroundColor: STATUSES[status()].color }} />
            </Button>
            <View
              testID="pill"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              pan={{ x }}
              onPanStart={() => held.timing(1, { duration: reduceMotion() ? 0 : 140 })}
              onPanEnd={(e) => {
                const at = Math.min(Math.max(e.value?.x ?? 0, 0), last());
                x.set(at);
                trail.set(at);
                held.timing(0, { duration: reduceMotion() ? 0 : 320 });
                const to = Math.round((at + e.velocity.x * 0.08) / step());
                select(Math.min(Math.max(to, 0), TABS.length - 1), e.velocity.x);
              }}
              style={{ position: "absolute", left: INSET, top: 0, width: step(), height: BAR, cursor: "grab", translate: [thumb, 0] }}
            />
          </View>
        </ShaderEffect>
      </View>
    </>
  );
}

function Parameter(props: { label: string; value: number; max: number; min?: number; unit?: string; onChange: (value: number) => void }) {
  const min = () => props.min ?? 0;
  return (
    <View style={{ flexGrow: 1, flexBasis: 150 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, fontWeight: "500", color: "#eceef1" }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: "#9a9ea5", fontVariant: ["tabular-nums"] }}>{`${props.value}${props.unit ?? ""}`}</Text>
      </View>
      <Slider
        accessibilityLabel={props.label}
        value={props.value}
        min={min()}
        max={props.max}
        onChange={({ value }) => props.onChange(value as number)}
        rangeStyle={sliderFill(0, (props.value - min()) / (props.max - min()))}
        {...sliderLook()}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const columns = () => (windowSize().width < 640 ? 2 : 4);
  const rows = () => Array.from({ length: columns() === 2 ? 12 : 7 }, (_, row) => row);
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <View style={{ flex: 1 }}>
        <Scroll testID="feed" style={{ flex: 1 }} contentStyle={{ padding: 16, paddingBottom: 120, alignItems: "center" }}>
          <View style={{ width: "100%", maxWidth: 1080, gap: 18 }}>
            <Each of={rows()}>
              {(row) => (
                <View style={{ flexDirection: "row", gap: 14 }}>
                  <Each of={Array.from({ length: columns() }, (_, i) => i)}>{(i) => <Poster index={row() * columns() + i() + (row() % 2)} />}</Each>
                </View>
              )}
            </Each>
          </View>
        </Scroll>
        <GlassBar />
      </View>
      <View style={{ backgroundColor: "#14171d", borderTopWidth: 1, borderColor: "#23262e", alignItems: "center", paddingHorizontal: 16, paddingVertical: 12 }}>
        <View style={{ width: "100%", maxWidth: 1080, flexDirection: "row", flexWrap: "wrap", columnGap: 24, rowGap: 6 }}>
          <Parameter label="Refraction" max={40} value={refraction()} unit=" pt" onChange={refraction.set} />
          <Parameter label="Frost" max={30} value={frost()} unit=" pt" onChange={frost.set} />
          <Parameter label="Dim" max={80} value={dim()} unit="%" onChange={dim.set} />
          <Parameter label="Stiffness" min={80} max={800} value={stiffness()} onChange={stiffness.set} />
        </View>
      </View>
    </View>
  );
}

mount(App);
