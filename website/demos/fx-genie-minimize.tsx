import {
  type AnimatedValue,
  Canvas,
  createAnimatedValue,
  Easing,
  type JSX,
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
import { Icon, type IconName, sliderFill, sliderLook } from "./palette";

// Windows that pour into their dock icon and back out. Each window is a real one
// (drag it, press what is in it); a `ShaderEffect` as large as the desktop bends
// its picture into a funnel. One animated value runs it, and a press on the way
// turns it back from where it is.
//
// Inspired by macOS Genie Minimise Effect for the Web: https://kitesmotion.com/a/macos-genie-minimise-effect-for-the-web-775318

const TILE = 50;
const GAP = 12;
const RADIUS = 14;
/** From the bottom of the desktop to the top of the icons. */
const DOCK = 16 + 10 + TILE;

const GENIE = /* wgsl */ `
struct Uniforms { origin: vec2f, drag: vec2f, window: vec2f, icon: vec2f, curve: f32 }

fn rounded(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let t = clamp(nsh.progress, 0.0, 1.0);
  if (t >= 1.0) { return vec4f(0.0); }
  let size = uniforms.window;
  let place = nsh.size * 0.5 + uniforms.origin + uniforms.drag;
  let mouth = vec2f(nsh.size.x * 0.5 + uniforms.icon.x, nsh.size.y - uniforms.icon.y);
  if (p.y > mouth.y && t > 0.0 && place.y + size.y < mouth.y) { return vec4f(0.0); }

  // First the sides bend towards the icon, then the window slides down between them.
  let bend = smoothstep(0.0, 0.46, t);
  let slide = pow(clamp((t - 0.10) / 0.90, 0.0, 1.0), 1.75);
  let fall = max(mouth.y - place.y, 80.0);
  let s = clamp((p.y - place.y) / fall, 0.0, 1.0);
  let down = pow(s, uniforms.curve);
  let pull = bend * down / max(down + pow(1.0 - s, uniforms.curve), 0.0001);
  let left = mix(place.x, mouth.x - ${TILE / 2 - 5}.0, pull);
  let right = mix(place.x + size.x, mouth.x + ${TILE / 2 - 5}.0, pull);
  let squeeze = (right - left) / size.x;
  let tall = size.y * mix(1.0, 0.82, slide);
  // The point of the window that shows here.
  let q = vec2f((p.x - left) / squeeze, (p.y - place.y - slide * fall) * size.y / tall);

  let d = rounded(q - size * 0.5, size * 0.5, ${RADIUS}.0) * min(squeeze, 1.0);
  let drop = rounded(q - size * 0.5 - vec2f(0.0, 10.0), size * 0.5, ${RADIUS}.0) * min(squeeze, 1.0);
  let shadow = 0.42 * exp(-max(drop, 0.0) / 13.0) * (1.0 - smoothstep(26.0, 60.0, drop)) * (1.0 - bend * 0.7);
  if (d > 1.0) { return vec4f(0.0, 0.0, 0.0, shadow); }

  // Squeezed, several of its pixels share one of the screen: read them all.
  let taps = i32(clamp(ceil(0.8 / squeeze), 1.0, 8.0));
  var sum = vec4f(0.0);
  for (var i = 0; i < taps; i++) {
    let off = ((f32(i) + 0.5) / f32(taps) - 0.5) / (squeeze * nsh.scale);
    let c = sample_content((place + q + vec2f(off, 0.0)) / nsh.size);
    sum += vec4f(c.rgb * c.a, c.a);
  }
  sum /= f32(taps);
  var color = sum.rgb / max(sum.a, 0.001);
  // The sheet rounds as it narrows: its sides turn away from the light.
  let across = abs(2.0 * q.x / size.x - 1.0);
  color *= 1.0 - (1.0 - squeeze) * (0.10 + 0.42 * across * across * across);
  let a = sum.a * smoothstep(0.0, 7.0, mix(7.0, mouth.y - p.y, bend));
  return vec4f(color, a + (1.0 - a) * shadow);
}`;

// ---- The windows ----

interface App {
  name: string;
  icon: IconName;
  tile: string;
  glyph: string;
  /** The window's size, and its corner from the middle of the desktop. */
  size: [number, number];
  at: (wide: boolean) => [number, number];
  look: { back: string; bar: string; ink: string };
  content: (props: { off: boolean }) => JSX.Element;
}

const TODO = ["Water the ferns", "Call the printer", "Pack for Friday"];

function Notes(props: { off: boolean }) {
  const done = signal<number[]>([0]);
  return (
    <View style={{ padding: 10, gap: 2 }}>
      <Each of={TODO}>
        {(item, index) => {
          const on = () => done().includes(index());
          return (
            <Button
              role="checkbox"
              disabled={props.off}
              accessibilityState={{ checked: on() }}
              onPress={() => done.set(on() ? done().filter((i) => i !== index()) : [...done(), index()])}
              class="hover:bg-black/5 active:bg-black/10 focus-visible:outline-2 focus-visible:outline-black/50"
              style={{ height: 40, flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 10, borderRadius: 9 }}
            >
              <View style={{ width: 20, height: 20, borderRadius: 6, borderWidth: 2, borderColor: "#7a5b12", backgroundColor: on() ? "#7a5b12" : "transparent", alignItems: "center", justifyContent: "center" }}>
                <If when={on()}>
                  <Icon name="check" size={14} tint="#ffe9a8" />
                </If>
              </View>
              <Text style={{ fontSize: 15, fontWeight: "500", color: "#3c2d08", opacity: on() ? 0.55 : 1, textDecorationLine: on() ? "line-through" : "none" }}>{item()}</Text>
            </Button>
          );
        }}
      </Each>
    </View>
  );
}

const PAINTS = [
  { name: "Coral", color: "#ff6b4a" },
  { name: "Sun", color: "#ffc72e" },
  { name: "Mint", color: "#26c99a" },
  { name: "Sky", color: "#3a8dff" },
  { name: "Plum", color: "#9b4dff" },
];

function Paint(props: { off: boolean }) {
  const pick = signal(3);
  const color = () => PAINTS[pick()].color;
  return (
    <View style={{ padding: 12, gap: 12 }}>
      <Canvas
        accessibilityLabel={`Pattern in ${PAINTS[pick()].name}`}
        style={{ height: 104, borderRadius: 10, overflow: "hidden", backgroundColor: "#e4e9f5" }}
        draw={(cx, { width, height }) => {
          cx.strokeStyle = color();
          cx.lineWidth = 9;
          for (let i = 0; i < 7; i++) {
            cx.beginPath();
            cx.arc(width / 2, height + 10, 18 + i * 20, Math.PI, Math.PI * 2);
            cx.stroke();
          }
        }}
      />
      <View role="radiogroup" accessibilityLabel="Color" style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Each of={PAINTS}>
          {(paint, index) => (
            <Button
              role="radio"
              disabled={props.off}
              accessibilityLabel={paint().name}
              accessibilityState={{ checked: pick() === index() }}
              onPress={() => pick.set(index())}
              hitSlop={6}
              class="focus-visible:outline-2 focus-visible:outline-black/60"
              style={{ width: 34, height: 34, borderRadius: 17, borderWidth: 3, borderColor: pick() === index() ? "#1c2333" : "#ffffff", backgroundColor: paint().color }}
            />
          )}
        </Each>
      </View>
    </View>
  );
}

function Tea(props: { off: boolean }) {
  const cups = signal(3);
  const step = (by: number, icon: IconName, label: string) => (
    <Button
      disabled={props.off}
      accessibilityLabel={label}
      onPress={() => cups.set(Math.max(0, cups() + by))}
      class="bg-white/15 hover:bg-white/25 active:bg-white/35 focus-visible:outline-2 focus-visible:outline-white/70"
      style={{ width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" }}
    >
      <Icon name={icon} size={20} tint="#ffffff" />
    </Button>
  );
  return (
    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 2, paddingBottom: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 16 }}>
        {step(-1, "minus", "One cup less")}
        <Text style={{ width: 66, textAlign: "center", fontSize: 50, fontWeight: "700", color: "#ffffff" }}>{cups()}</Text>
        {step(1, "plus", "One cup more")}
      </View>
      <Text style={{ fontSize: 13, fontWeight: "500", color: "#c9f5e4" }}>cups of tea today</Text>
    </View>
  );
}

const APPS: App[] = [
  { name: "Tea", icon: "leaf", tile: "#0c8f6c", glyph: "#ffffff", size: [226, 166], at: (wide) => (wide ? [-390, -205] : [-172, -262]), look: { back: "#0c8f6c", bar: "#0a7a5c", ink: "#ffffff" }, content: Tea },
  { name: "Paint", icon: "pipette", tile: "#eef2fb", glyph: "#3a6df0", size: [252, 214], at: (wide) => (wide ? [96, -250] : [-78, -166]), look: { back: "#f8faff", bar: "#e4e9f5", ink: "#1c2333" }, content: Paint },
  { name: "Notes", icon: "document", tile: "#ffd04d", glyph: "#6b4d08", size: [262, 182], at: (wide) => (wide ? [-150, -92] : [-168, 0]), look: { back: "#ffe9a8", bar: "#ffd868", ink: "#3c2d08" }, content: Notes },
];

// ---- The desktop ----

const seconds = signal(0.7);
const curve = signal(2.2);

/** What a window and its dock icon share. */
interface Shown {
  minimized: () => boolean;
  progress: AnimatedValue;
  opacity: AnimatedValue;
  toggle: () => Promise<void>;
}

function createShown(): Shown {
  const minimized = signal(false);
  const progress = createAnimatedValue(0);
  const opacity = createAnimatedValue(1);
  return {
    minimized,
    progress,
    opacity,
    toggle: async () => {
      const to = minimized() ? 0 : 1;
      minimized.set(to === 1);
      if (reduceMotion()) {
        opacity.timing(1 - to, { duration: 180 });
        return;
      }
      // From wherever it is, in the share of the time that is left.
      const left = Math.abs(to - (await progress.getValue()));
      if (minimized() !== (to === 1)) return;
      progress.timing(to, { duration: seconds() * 1000 * Math.max(left, 0.15), easing: left > 0.99 ? Easing.linear : Easing.out(Easing.quad) });
    },
  };
}

function AppWindow(props: { app: App; index: number; shown: Shown; order: number; onRaise: () => void }) {
  const { app, shown } = props;
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  const [width, height] = app.size;
  const origin = () => app.at(windowSize().width >= 900);
  // Half of it stays on the desktop, and all of it above the dock.
  const range = (at: number, room: number, size: number): [number, number] => [-room / 2 - at - size * 0.5, room / 2 - at - size * 0.5];
  const acrossRange = () => range(origin()[0], windowSize().width, width);
  const downRange = (): [number, number] => {
    const room = windowSize().height - (windowSize().width < 420 ? 92 : 66);
    return [-room / 2 - origin()[1] + 8, room / 2 - origin()[1] - DOCK - 22 - height];
  };
  const across = () => x.interpolate({ inputRange: acrossRange(), outputRange: acrossRange() });
  const along = () => y.interpolate({ inputRange: downRange(), outputRange: downRange() });
  const keep = (value: number | undefined, [low, high]: [number, number]) => Math.min(Math.max(value ?? 0, low), high);
  const Content = app.content;
  return (
    <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, right: 0, top: 0, bottom: 0, zIndex: props.order, opacity: shown.opacity }}>
      <ShaderEffect
        source={GENIE}
        progress={shown.progress}
        uniforms={{
          origin: origin(),
          drag: [across(), along()],
          window: app.size,
          icon: [(props.index - (APPS.length - 1) / 2) * (TILE + GAP), DOCK],
          curve: curve(),
        }}
        accessibilityElementsHidden={shown.minimized()}
        importantForAccessibility={shown.minimized() ? "no-hide-descendants" : "auto"}
        style={{ flex: 1, pointerEvents: shown.minimized() ? "none" : "box-none" }}
      >
        <View
          testID={`window-${app.name}`}
          accessibilityLabel={`${app.name} window`}
          onPressDown={props.onRaise}
          style={{
            position: "absolute",
            left: "50%",
            top: "50%",
            marginLeft: origin()[0],
            marginTop: origin()[1],
            width,
            height,
            borderRadius: RADIUS,
            overflow: "hidden",
            backgroundColor: app.look.back,
            translate: [across(), along()],
          }}
        >
          <View
            testID={`bar-${app.name}`}
            pan={{ x, y }}
            onPanStart={props.onRaise}
            onPanEnd={(e) => {
              x.set(keep(e.value?.x, acrossRange()));
              y.set(keep(e.value?.y, downRange()));
            }}
            style={{ height: 38, flexDirection: "row", alignItems: "center", backgroundColor: app.look.bar, paddingHorizontal: 12, cursor: "grab" }}
          >
            <Button
              testID={`minimize-${app.name}`}
              accessibilityLabel={`Minimize ${app.name}`}
              disabled={shown.minimized()}
              onPress={shown.toggle}
              hitSlop={12}
              class="hover:brightness-110 active:brightness-90 focus-visible:outline-2 focus-visible:outline-black/60"
              style={{ width: 20, height: 20, borderRadius: 10, backgroundColor: "#ffb224", borderWidth: 1, borderColor: "rgba(0, 0, 0, 0.18)", alignItems: "center", justifyContent: "center" }}
            >
              <Icon name="minus" size={14} tint="#6b4300" />
            </Button>
            <Text style={{ flex: 1, textAlign: "center", marginRight: 20, fontSize: 14, fontWeight: "600", color: app.look.ink }}>{app.name}</Text>
          </View>
          <Content off={shown.minimized()} />
        </View>
      </ShaderEffect>
    </View>
  );
}

function Desktop() {
  const windows = APPS.map(createShown);
  // Back to front.
  const order = signal(APPS.map((_, index) => index));
  const raise = (index: number) => {
    if (order()[order().length - 1] !== index) order.set([...order().filter((i) => i !== index), index]);
  };
  return (
    <View style={{ flex: 1, overflow: "hidden", backgroundColor: "#0e1016" }}>
      <Canvas
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "none" }}
        draw={(cx, { width, height }) => {
          const reach = Math.hypot(width, height);
          for (let i = 7; i > 0; i--) {
            cx.fillStyle = ["#10131b", "#131722", "#161b29", "#192031", "#1c2539", "#1f2a42", "#23304b"][7 - i];
            cx.beginPath();
            cx.arc(width * 0.5, height * 1.12, reach * (0.12 + i * 0.105), 0, Math.PI * 2);
            cx.fill();
          }
        }}
      />
      <View
        role="toolbar"
        accessibilityLabel="Dock"
        style={{ position: "absolute", bottom: 16, alignSelf: "center", flexDirection: "row", gap: GAP, padding: 10, borderRadius: 22, backgroundColor: "#2a3040", borderWidth: 1, borderColor: "#3a4256" }}
      >
        <Each of={APPS}>
          {(app, index) => {
            const shown = windows[index()];
            // The icon takes the window in with a small gulp.
            const gulp = shown.progress.interpolate({ inputRange: [0, 0.72, 0.9, 1], outputRange: [1, 1, 1.14, 1] });
            return (
              <Button
                testID={`dock-${app().name}`}
                accessibilityLabel={shown.minimized() ? `Restore ${app().name}` : `Minimize ${app().name}`}
                onPress={() => {
                  raise(index());
                  shown.toggle();
                }}
                class="active:brightness-75 focus-visible:outline-3 focus-visible:outline-white/60"
                style={{ width: TILE, height: TILE, borderRadius: 13, backgroundColor: app().tile, alignItems: "center", justifyContent: "center", scale: gulp }}
              >
                <Icon name={app().icon} size={26} tint={app().glyph} />
              </Button>
            );
          }}
        </Each>
      </View>
      <Each of={APPS}>
        {(app, index) => (
          <AppWindow app={app()} index={index()} shown={windows[index()]} order={1 + order().indexOf(index())} onRaise={() => raise(index())} />
        )}
      </Each>
    </View>
  );
}

function Parameter(props: { label: string; text: string; value: number; min: number; max: number; step: number; onChange: (value: number) => void }) {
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
        step={props.step}
        onChange={({ value }) => props.onChange(value as number)}
        rangeStyle={sliderFill(0, (props.value - props.min) / (props.max - props.min))}
        {...sliderLook()}
      />
    </View>
  );
}

function Demo() {
  setColorScheme("dark");
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Desktop />
      <View style={{ backgroundColor: "#14171d", borderTopWidth: 1, borderColor: "#23262e", alignItems: "center", paddingHorizontal: 16, paddingVertical: 12 }}>
        <View style={{ width: "100%", maxWidth: 1080, flexDirection: "row", columnGap: 24 }}>
          <Parameter label="Duration" text={`${seconds().toFixed(1)} s`} min={0.3} max={4} step={0.1} value={seconds()} onChange={seconds.set} />
          <Parameter label="Curve" text={curve().toFixed(1)} min={1.2} max={4} step={0.1} value={curve()} onChange={curve.set} />
        </View>
      </View>
    </View>
  );
}

mount(Demo);
