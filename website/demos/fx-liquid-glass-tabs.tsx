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
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";
import { focusRing, Icon, type IconName } from "./palette";

// A tab bar of Liquid Glass. One shader draws the whole piece: it reads what is
// behind the bar (`sample_backdrop`), frosts it, bends it along the edges and
// lights the rim, then draws the bar's own icons and labels (`sample_content`)
// over it and the selected pill. Springs and the drag feed its uniforms
// natively. The avatar's menu is the same shape grown taller, not a second one.
//
// The glass stays dark enough for white labels over any picture. Tabs are used
// all day, so the pill is there in a fifth of a second, and at once from the
// keyboard.
//
// Recreated from Liquid Glass tab bar with expanding status menu by rit3zh: https://kitesmotion.com/a/liquid-glass-tab-bar-with-expanding-status-menu-930074
const BAR = 64;
const ROW = 46;
const MENU = { width: 232, height: ROW * 3 + 16 };
/** How far around its box the shader draws: the shadow and the lifted pill. */
const PAD = 28;
const INSET = 4;
const REFRACTION = 20;
const FROST = 12;

const GLASS = /* wgsl */ `
struct Uniforms {
  x: f32, trail: f32, step: f32, last: f32, held: f32, open: f32,
  refraction: f32, frost: f32, pad: f32, menu: vec2f,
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

// Dark glass: however bright the picture is, lightness stays under a third, so
// white labels keep their contrast. Some of the color passes through.
fn material(c: vec3f) -> vec3f {
  let l = dot(c, LUMA);
  let body = vec3f(0.12 + 0.24 * (1.0 - exp(-2.05 * l))) + (c - vec3f(l)) * 0.55;
  return clamp(body, vec3f(0.0), vec3f(1.0));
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
    // Resting, the pill is a lighter patch of the bar. Lifted, it is a clearer
    // lens: what is behind comes through larger, still too soft to compete.
    let resting = mix(color, vec3f(1.0), 0.12);
    let at = lens.center + q * 0.94 - bend * 0.75;
    let clear = material(disc(at, 9.0, 24, turn)) * 1.1;
    var body = mix(resting, clear, lens.lift);
    // The lens bends the page, never the labels: they stay whole under it.
    body = over(vec4f(content.rgb, content.a * lens.lift), body);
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
  { label: "Today", icon: "sun" },
  { label: "Stories", icon: "text" },
  { label: "Places", icon: "leaf" },
  { label: "Saved", icon: "heart" },
];

const STATUSES = [
  { label: "Online", color: "#5fc795" },
  { label: "Idle", color: "#e3b35e" },
  { label: "Do not disturb", color: "#e07a72" },
];

// ---- The journal behind the glass ----

const TEXT = "#eceef1";
const MUTED = "#a3a8b0";

interface Story {
  title: string;
  place: string;
  minutes: number;
  /** Sky above, sky at the horizon, far hills, near hills. */
  light: [string, string, string, string];
  /** Where the sun stands, from 0 to 1 across and down. */
  sun: [number, number];
}
const STORIES: Story[] = [
  { title: "The slow road to Marram Bay", place: "Marram Bay", minutes: 8, light: ["#6d7f9c", "#e6bf9f", "#8c7f8c", "#454a5c"], sun: [0.68, 0.5] },
  { title: "Four mornings in the high meadows", place: "Alder Pass", minutes: 6, light: ["#7f9ba3", "#dcd9bd", "#83998a", "#445a52"], sun: [0.3, 0.38] },
  { title: "Where the ferry waits for the fog", place: "Isle of Senn", minutes: 5, light: ["#74828f", "#c3c9c9", "#8794a0", "#4a5764"], sun: [0.5, 0.42] },
  { title: "Tea at the edge of the dunes", place: "Tarfa", minutes: 9, light: ["#8a7f94", "#e3b999", "#b38d7c", "#6b5250"], sun: [0.74, 0.4] },
  { title: "A winter lake, and nobody on it", place: "Lake Orrin", minutes: 4, light: ["#5d7292", "#c2c8d8", "#7c8dab", "#3c4a66"], sun: [0.24, 0.46] },
  { title: "The last orchard before the border", place: "Velm", minutes: 7, light: ["#8393a0", "#e2cda4", "#98966f", "#525a45"], sun: [0.56, 0.36] },
];

const saved = signal<Record<number, boolean>>({ 2: true });

/** A landscape in soft light: two rows of hills under a low sun. */
function Picture(props: { index: number; style: ViewStyle }) {
  const draw = (cx: CanvasRenderingContext2D, w: number, h: number) => {
    const { light, sun } = STORIES[props.index];
    const sky = cx.createLinearGradient(0, 0, 0, h * 0.72);
    sky.addColorStop(0, light[0]);
    sky.addColorStop(1, light[1]);
    cx.fillStyle = sky;
    cx.fillRect(0, 0, w, h);
    const x = w * sun[0];
    const y = h * sun[1];
    const glow = cx.createRadialGradient(x, y, 0, x, y, w * 0.42);
    glow.addColorStop(0, "rgba(255,244,222,0.75)");
    glow.addColorStop(0.16, "rgba(255,240,214,0.34)");
    glow.addColorStop(1, "rgba(255,236,206,0)");
    cx.fillStyle = glow;
    cx.fillRect(0, 0, w, h);
    const lean = props.index % 2 ? 1 : -1;
    const hill = (from: number, rise: number, color: string, low: string) => {
      const ground = cx.createLinearGradient(0, h * (from - rise), 0, h);
      ground.addColorStop(0, color);
      ground.addColorStop(1, low);
      cx.fillStyle = ground;
      cx.beginPath();
      cx.moveTo(0, h * (from + rise * 0.5 * lean));
      cx.bezierCurveTo(w * 0.3, h * (from - rise * lean), w * 0.62, h * (from + rise * lean), w, h * (from - rise * 0.6 * lean));
      cx.lineTo(w, h);
      cx.lineTo(0, h);
      cx.closePath();
      cx.fill();
    };
    hill(0.64, 0.09, light[2], light[2]);
    hill(0.82, 0.07 * -lean, light[3], light[3]);
  };
  return (
    <Canvas
      accessibilityLabel={`Picture: ${STORIES[props.index].place}`}
      style={{ borderRadius: 14, overflow: "hidden", ...props.style }}
      draw={(cx, { width, height }) => draw(cx, width, height)}
    />
  );
}

function Heart(props: { index: number }) {
  const on = () => !!saved()[props.index];
  return (
    <Button
      accessibilityLabel={`Save ${STORIES[props.index].title}`}
      accessibilityState={{ selected: on() }}
      onPress={() => saved.set({ ...saved(), [props.index]: !on() })}
      style={{ width: 44, height: 44, marginRight: -12, borderRadius: 22, alignItems: "center", justifyContent: "center" }}
      activeStyle={{ scale: 0.92 }}
      focusVisibleStyle={focusRing()}
    >
      <Icon name="heart" size={20} tint={on() ? "#e58a84" : "#7d838c"} />
    </Button>
  );
}

function Row(props: { index: number }) {
  const story = () => STORIES[props.index];
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
      <Picture index={props.index} style={{ width: 76, height: 76 }} />
      <View style={{ flex: 1, gap: 4 }}>
        <Text style={{ fontSize: 16, lineHeight: 21, fontWeight: "600", color: TEXT, numberOfLines: 2 }}>{story().title}</Text>
        <Text style={{ fontSize: 13, color: MUTED }}>{`${story().place} · ${story().minutes} min`}</Text>
      </View>
      <Heart index={props.index} />
    </View>
  );
}

function Rows(props: { of: number[] }) {
  return (
    <View style={{ gap: 18 }}>
      <Each of={props.of}>{(index) => <Row index={index()} />}</Each>
    </View>
  );
}

function Today() {
  return (
    <View style={{ gap: 28 }}>
      <View style={{ gap: 14 }}>
        <Picture index={0} style={{ width: "100%", aspectRatio: 1.05, borderRadius: 20 }} />
        <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
          <View style={{ flex: 1, gap: 5 }}>
            <Text style={{ fontSize: 22, lineHeight: 28, fontWeight: "700", color: TEXT }}>{STORIES[0].title}</Text>
            <Text style={{ fontSize: 14, color: MUTED }}>{`${STORIES[0].place} · ${STORIES[0].minutes} min`}</Text>
          </View>
          <Heart index={0} />
        </View>
      </View>
      <Rows of={[1, 2, 3, 4, 5]} />
    </View>
  );
}

function Places() {
  return (
    <View style={{ gap: 24 }}>
      <Each of={STORIES}>
        {(story, index) => (
          <View style={{ gap: 10 }}>
            <Picture index={index()} style={{ width: "100%", aspectRatio: 1.7, borderRadius: 18 }} />
            <Text style={{ fontSize: 17, fontWeight: "600", color: TEXT }}>{story().place}</Text>
          </View>
        )}
      </Each>
    </View>
  );
}

function Saved() {
  const kept = () => STORIES.map((_, index) => index).filter((index) => saved()[index]);
  return (
    <If when={kept().length} else={<Text style={{ fontSize: 16, lineHeight: 23, color: MUTED }}>Nothing saved yet. Tap the heart next to a story to keep it here.</Text>}>
      <Rows of={kept()} />
    </If>
  );
}

const PAGES = [Today, () => <Rows of={STORIES.map((_, index) => index)} />, Places, Saved];

const tab = signal(0);

/** The page of the chosen tab, from its top. It changes at once: only the pill moves. */
function Page(props: { index: number }) {
  const Body = PAGES[props.index];
  return (
    <Scroll testID="feed" style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 20, paddingTop: 44, paddingBottom: 124, alignItems: "center" }}>
      <View style={{ width: "100%", maxWidth: 560, gap: 18 }}>
        <Text role="header" style={{ fontSize: 32, fontWeight: "700", color: TEXT }}>
          {TABS[props.index].label}
        </Text>
        <Body />
      </View>
    </Scroll>
  );
}

// ---- The bar ----

function GlassBar() {
  const width = () => Math.min(400, windowSize().width - 32);
  const step = () => (width() - BAR - INSET) / TABS.length;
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

  // Return or Space is on its way to a press.
  let typed = false;
  const select = (index: number, velocity?: number) => {
    const still = reduceMotion() || typed;
    typed = false;
    tab.set(index);
    const to = index * step();
    if (still) {
      x.set(to);
      trail.set(to);
      return;
    }
    x.spring(to, { stiffness: 1500, damping: 74, velocity });
    trail.spring(to, { stiffness: 900, damping: 58 });
  };

  const show = async (next: boolean) => {
    open.set(next);
    if (next) rows.set(true);
    const still = reduceMotion() || typed;
    typed = false;
    if (still) grown.set(next ? 1 : 0);
    else await grown.spring(next ? 1 : 0, { stiffness: 900, damping: 58 });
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
            refraction: REFRACTION,
            frost: FROST,
            pad: PAD,
            menu: [MENU.width, MENU.height],
          }}
          onKeyDown={(e) => {
            typed = e.key === "Enter" || e.key === " " || e.key === "Escape";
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
                  <Text style={{ fontSize: 12, fontWeight: "600", color: "#ffffff" }}>{item().label}</Text>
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
              <View style={{ width: 42, height: 42, borderRadius: 21, overflow: "hidden", backgroundColor: "#d9c3a5", alignItems: "center" }}>
                <View style={{ position: "absolute", top: 9, width: 15, height: 15, borderRadius: 8, backgroundColor: "#5b5366" }} />
                <View style={{ position: "absolute", top: 27, width: 28, height: 28, borderRadius: 14, backgroundColor: "#5b5366" }} />
              </View>
              <View style={{ position: "absolute", right: 9, bottom: 9, width: 15, height: 15, borderRadius: 8, borderWidth: 2, borderColor: "#23262e", backgroundColor: STATUSES[status()].color }} />
            </Button>
            <View
              testID="pill"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              pan={{ x }}
              onPanStart={() => held.timing(1, { duration: reduceMotion() ? 0 : 100 })}
              onPanEnd={(e) => {
                const at = Math.min(Math.max(e.value?.x ?? 0, 0), last());
                x.set(at);
                trail.set(at);
                typed = false;
                held.timing(0, { duration: reduceMotion() ? 0 : 200 });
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

function App() {
  setColorScheme("dark");
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Each of={[tab()]} key={(index) => index}>
        {(index) => <Page index={index()} />}
      </Each>
      <GlassBar />
    </View>
  );
}

mount(App);
