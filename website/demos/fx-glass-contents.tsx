// Inspired by Liquid Glass tab bar with expanding status menu by rit3zh: https://kitesmotion.com/a/liquid-glass-tab-bar-with-expanding-status-menu-930074
//
// A bar of glass at the foot of a long read: how far it is, the chapter on the
// page and the minutes left. A tap or a pull upwards grows the same piece of
// glass into the list of chapters. One shader draws it: it reads the page
// behind (`sample_backdrop`), frosts and bends it, and lays the bar's own text
// (`sample_content`) over it. The finger moves one animated value and a spring
// finishes the move, so the glass can be caught and turned back on its way.
//
// The glass stays dark enough for white text over any page. A chapter is there
// at once: pages of text do not fly past.
//
// What to take: GLASS is the shader of the bar; it needs the page behind it and
// the bar's text as its child. The rest of the bar is in `App`.
import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  mount,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";
import { focusRing, Icon } from "./palette";

const BAR = 60;
const ROW = 48;
const PAD = 28; // how far around its box the shader draws: the shadow
const EDGE = 8; // the space around the chapters

const TEXT = "#eceef1";
const BODY = "#c6cad0";
const MUTED = "#a3a8b0";

const GLASS = /* wgsl */ `
struct Uniforms { open: f32, read: f32, bar: f32, pad: f32 }
const LUMA = vec3f(0.2126, 0.7152, 0.0722);
const REFRACTION = 18.0;
const FROST = 18.0;

fn rounded(p: vec2f, center: vec2f, half: vec2f, radius: f32) -> f32 {
  let r = min(radius, min(half.x, half.y));
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// The piece of glass: the bar, growing upwards.
fn glass(p: vec2f) -> f32 {
  let size = nsh.size;
  let tall = mix(uniforms.bar, size.y, clamp(uniforms.open, 0.0, 1.0));
  return rounded(p, vec2f(size.x * 0.5, size.y - tall * 0.5), vec2f(size.x, tall) * 0.5, 28.0);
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

// What the glass takes in: the page frosted, and the color of all around it.
fn frosted(p: vec2f, turn: f32) -> vec3f {
  return mix(disc(p, FROST, 40, turn), disc(p, 44.0 + FROST, 40, turn), 0.7);
}

// Dark glass: however bright the picture is, lightness stays under a third, so
// white labels keep their contrast. Some of the color passes through.
fn material(c: vec3f) -> vec3f {
  let l = dot(c, LUMA);
  let body = vec3f(0.12 + 0.24 * (1.0 - exp(-2.05 * l))) + (c - vec3f(l)) * 0.55;
  return clamp(body, vec3f(0.0), vec3f(1.0));
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let aa = 0.7 / nsh.scale;
  let d = glass(p);
  let inside = 1.0 - smoothstep(-aa, aa, d);

  // Outside: a soft shadow, a little lower than the glass.
  let fade = 1.0 - smoothstep(uniforms.pad * 0.55, uniforms.pad, d);
  let shadow = 0.22 * exp(-max(glass(p - vec2f(0.0, 6.0)), 0.0) / 11.0) * fade;
  if (inside <= 0.0) { return vec4f(0.0, 0.0, 0.0, shadow); }

  let pixel = p * nsh.scale;
  let turn = 6.2832 * fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
  let g = 0.5;
  var n = vec2f(glass(p + vec2f(g, 0.0)) - glass(p - vec2f(g, 0.0)), glass(p + vec2f(0.0, g)) - glass(p - vec2f(0.0, g)));
  n /= max(length(n), 0.001);
  let depth = max(-d, 0.0);
  // The edge band gathers what lies further in, more towards the outline.
  let band = 1.0 - clamp(depth / 20.0, 0.0, 1.0);
  var color = material(frosted(p - n * band * band * REFRACTION, turn));
  let line = smoothstep(1.5, 0.5, depth);
  color += (vec3f(0.08) + color * 0.22) * line * (0.2 + 0.8 * n.y * n.y);

  // How much is read: a ring, filled from the top.
  let q = p - vec2f(30.0, nsh.size.y - uniforms.bar * 0.5);
  let ring = 1.0 - smoothstep(-aa, aa, abs(length(q) - 9.5) - 1.5);
  let angle = fract(atan2(q.x, -q.y) / 6.2831853 + 1.0);
  let done = 1.0 - smoothstep(-0.008, 0.008, angle - clamp(uniforms.read, 0.0, 1.0) * 1.016 + 0.008);
  color = mix(color, vec3f(1.0), ring * mix(0.22, 0.95, done));

  let content = sample_content(uv);
  color = mix(color, content.rgb, content.a);
  return vec4f(color, inside + (1.0 - inside) * shadow);
}`;

// ---- The page: a sample story ----

const MINUTES = 8;
const CHAPTERS: { title: string; text: string[] }[] = [
  {
    title: "Leaving late",
    text: [
      "The bus to the coast goes twice a day, and we missed the first one on purpose. The second leaves at four, when the market has packed up and the driver has time to talk.",
      "By the last houses the light had turned the color of weak tea. Nobody had a book open. People looked out, as you do at a fire.",
    ],
  },
  {
    title: "The salt path",
    text: [
      "From the stop it is an hour on foot. The path keeps to the old dike, a hand wider than it needs to be, with the marsh on one side and the fields on the other.",
      "You hear the bay before you see it. It is not a roar. It is closer to someone turning over in the next room.",
      "Halfway there is a bench with a view of nothing in particular. We sat on it for longer than we had walked.",
    ],
  },
  {
    title: "A room with one window",
    text: [
      "The house takes four guests and had two. Our room had a bed, a chair and one window, and the window had all the furniture one could want: a slope of grass, a strip of sand, the water.",
      "There was no key. When we asked, our host thought about it and said that there had been one, once.",
    ],
  },
  {
    title: "What the tide leaves",
    text: [
      "In the morning the bay was gone. The sea goes out here for two miles, and in its place lies a floor of ribbed sand with the sky in it.",
      "We walked out on it in borrowed boots and came back with our pockets full: a cork, a green stone, half a plate with a blue rim.",
      "Everything the tide leaves is worn to the same softness. It seemed a good way to be found.",
    ],
  },
  {
    title: "Supper at Ada's",
    text: [
      "There is one table and it is Ada's. You eat what she has made, and she has made it for whoever comes, so there is always too much.",
      "She told us which boats had been whose. Outside it went from blue to a deeper blue, and somebody lit the lamp without being asked.",
    ],
  },
  {
    title: "The first bus back",
    text: [
      "The first bus leaves at seven. We were at the stop at half past six, which is the only time in our lives we have been early for anything.",
      "The driver was the same. He looked at the boots, which we had forgotten to give back, and said that they all come back for that reason.",
    ],
  },
];
const LIST = CHAPTERS.length * ROW + EDGE * 2;

/** The bay at dusk: soft bands of hill and water under a low sun. */
const bay = (cx: CanvasRenderingContext2D, w: number, h: number) => {
  const band = (from: number, to: number, top: string, low: string) => {
    const paint = cx.createLinearGradient(0, h * from, 0, h * to);
    paint.addColorStop(0, top);
    paint.addColorStop(1, low);
    cx.fillStyle = paint;
  };
  band(0, 0.62, "#66789a", "#e6bf9f");
  cx.fillRect(0, 0, w, h);
  const glow = cx.createRadialGradient(w * 0.66, h * 0.46, 0, w * 0.66, h * 0.46, w * 0.45);
  glow.addColorStop(0, "rgba(255,244,222,0.8)");
  glow.addColorStop(0.14, "rgba(255,240,214,0.34)");
  glow.addColorStop(1, "rgba(255,236,206,0)");
  cx.fillStyle = glow;
  cx.fillRect(0, 0, w, h);
  band(0.5, 0.64, "#97879a", "#8b7d8f");
  cx.beginPath();
  cx.moveTo(0, h * 0.52);
  cx.bezierCurveTo(w * 0.22, h * 0.47, w * 0.4, h * 0.6, w * 0.62, h * 0.625);
  cx.lineTo(0, h * 0.625);
  cx.fill();
  band(0.62, 1, "#b79f9c", "#5b6480");
  cx.fillRect(0, h * 0.62, w, h * 0.38);
  band(0.78, 1, "#4b5065", "#3a3f52");
  cx.beginPath();
  cx.moveTo(w, h * 0.76);
  cx.bezierCurveTo(w * 0.7, h * 0.78, w * 0.5, h * 0.93, w * 0.16, h);
  cx.lineTo(w, h);
  cx.fill();
};

function App() {
  setColorScheme("dark");
  let scroller!: ScrollRef;
  const tops: number[] = [];
  const chapter = signal(0);
  const left = signal(MINUTES);
  const length = signal(1);
  const scrolled = createAnimatedValue(0);

  // How far the glass is pulled up: 0 the bar, -LIST the chapters.
  const pull = createAnimatedValue(0);
  const grown = pull.interpolate({ inputRange: [-LIST, 0], outputRange: [1, 0] });
  const open = signal(false);
  // The chapters stay until the glass has closed over them.
  const rows = signal(false);
  // Return, Space or Escape is on its way: no motion for the keyboard.
  let typed = false;

  const settle = async (next: boolean, velocity?: number) => {
    const still = reduceMotion() || typed;
    typed = false;
    open.set(next);
    if (next) rows.set(true);
    const to = next ? -LIST : 0;
    if (still) pull.set(to);
    else await pull.spring(to, { stiffness: 700, damping: 53, velocity });
    if (!open()) rows.set(false);
  };
  const go = (index: number) => {
    chapter.set(index);
    scroller.scrollTo({ y: index === 0 ? 0 : tops[index] - 40, animated: false });
    settle(false);
  };
  const follow = (y: number, content: number, height: number) => {
    length.set(Math.max(1, content - height));
    let at = 0;
    tops.forEach((top, index) => {
      if (y + 120 >= top) at = index;
    });
    // The last chapter is short: it counts once the page is at its end.
    chapter.set(y >= length() - 1 ? CHAPTERS.length - 1 : at);
    left.set(Math.ceil((1 - Math.min(1, Math.max(0, y / length()))) * MINUTES));
  };

  const width = () => Math.min(420, windowSize().width - 32);
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Scroll
        ref={scroller}
        scrollValue={scrolled}
        scrollEventThrottle={50}
        onScroll={(e) => follow(e.offset.y, e.contentSize.height, e.size.height)}
        style={{ flex: 1 }}
        contentStyle={{ paddingHorizontal: 24, paddingTop: 44, paddingBottom: 220, alignItems: "center" }}
      >
        <View
          onLayout={({ bounds }) => length.set(Math.max(1, bounds.size.height + 264 - windowSize().height))}
          style={{ width: "100%", maxWidth: 560 }}
        >
          <Text style={{ fontSize: 14, color: MUTED }}>{`Field notes · ${MINUTES} min`}</Text>
          <Text role="header" style={{ fontSize: 32, lineHeight: 39, fontWeight: "700", color: TEXT, marginTop: 8 }}>
            The slow road to Marram Bay
          </Text>
          <Canvas
            accessibilityLabel="Picture: the bay at dusk"
            style={{ width: "100%", aspectRatio: 1.35, borderRadius: 18, overflow: "hidden", marginTop: 24 }}
            draw={(cx, size) => bay(cx, size.width, size.height)}
          />
          <Each of={CHAPTERS}>
            {(item, index) => (
              <View onLayout={({ bounds }) => (tops[index()] = bounds.origin.y + 44)} style={{ paddingTop: 36, gap: 16 }}>
                <Text role="header" style={{ fontSize: 22, lineHeight: 28, fontWeight: "700", color: TEXT }}>{item().title}</Text>
                <Each of={item().text}>{(text) => <Text style={{ fontSize: 18, lineHeight: 29, color: BODY }}>{text()}</Text>}</Each>
              </View>
            )}
          </Each>
        </View>
      </Scroll>

      {/* The page steps back while the chapters are open; a press on it closes them. */}
      <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "none", backgroundColor: "#0e1016", opacity: pull.interpolate({ inputRange: [-LIST, 0], outputRange: [0.5, 0] }) }} />
      <If when={open()}>
        <View accessibilityLabel="Close the chapters" onPress={() => settle(false)} style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }} />
      </If>

      <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, right: 0, bottom: 20, alignItems: "center" }}>
        <ShaderEffect
          source={GLASS}
          maxSampleOffset={PAD}
          uniforms={{ open: grown, read: scrolled.interpolate({ inputRange: [0, length()], outputRange: [0, 1] }), bar: BAR, pad: PAD }}
          onKeyDown={(e) => {
            typed = e.key === "Enter" || e.key === " " || e.key === "Escape";
            if (e.key === "Escape" && open()) settle(false);
          }}
          style={{ pointerEvents: "box-none", width: width(), height: BAR + LIST, justifyContent: "flex-end" }}
        >
          <View
            pan={{ y: pull }}
            onPanStart={() => {
              typed = false;
              rows.set(true);
            }}
            onPanEnd={(e) => settle((e.value?.y ?? 0) + e.velocity.y * 0.12 < -LIST / 2, e.velocity.y)}
            style={{ pointerEvents: "box-none", width: width(), height: BAR + LIST, justifyContent: "flex-end" }}
          >
            <If when={rows()}>
              <View accessibilityLabel="Chapters" style={{ position: "absolute", left: 0, right: 0, top: 0, height: LIST, padding: EDGE, pointerEvents: open() ? "auto" : "none" }}>
                <Each of={CHAPTERS}>
                  {(item, index) => (
                    <Button
                      testID={`chapter-${index()}`}
                      accessibilityState={{ selected: chapter() === index() }}
                      onPress={() => go(index())}
                      style={{ height: ROW, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 14, borderRadius: 20, backgroundColor: chapter() === index() ? "rgba(255,255,255,0.1)" : undefined }}
                      hoverStyle={{ backgroundColor: "rgba(255,255,255,0.07)" }}
                      activeStyle={{ backgroundColor: "rgba(255,255,255,0.16)" }}
                      focusVisibleStyle={{ backgroundColor: "rgba(255,255,255,0.18)" }}
                    >
                      <Text style={{ width: 16, fontSize: 15, color: "#c9ccd2" }}>{String(index() + 1)}</Text>
                      <Text style={{ flex: 1, fontSize: 16, fontWeight: chapter() === index() ? "600" : "400", color: "#ffffff", numberOfLines: 1 }}>{item().title}</Text>
                    </Button>
                  )}
                </Each>
              </View>
            </If>
            <Button
              testID="bar"
              accessibilityLabel={`Chapters. ${CHAPTERS[chapter()].title}, ${left() ? `${left()} ${left() === 1 ? "minute" : "minutes"} left` : "finished"}`}
              accessibilityState={{ expanded: open() }}
              onPress={() => settle(!open())}
              style={{ height: BAR, flexDirection: "row", alignItems: "center", gap: 12, paddingLeft: 54, paddingRight: 20, borderRadius: 28 }}
              focusVisibleStyle={focusRing()}
            >
              <Text style={{ flex: 1, fontSize: 16, fontWeight: "600", color: "#ffffff", numberOfLines: 1 }}>{CHAPTERS[chapter()].title}</Text>
              <Text style={{ fontSize: 14, color: "#d3d6db" }}>{left() ? `${left()} min left` : "Finished"}</Text>
              <Icon name={open() ? "chevron-down" : "chevron-up"} size={18} tint="#d3d6db" />
            </Button>
          </View>
        </ShaderEffect>
      </View>
    </View>
  );
}

mount(App);
