// Inspired by Mini-player that expands like Apple Music by Nathan Schroeder: https://kitesmotion.com/a/mini-player-that-expands-like-apple-music-281378
//
// A mini player that opens into Now Playing. One animated value, how far down
// the player is, drives everything: the panel a shader draws, the cover, title
// and artist that both states share, the two sets of controls and the list
// behind. The finger moves that value directly, up as well as down, and a
// spring without bounce takes it the rest of the way at the finger's speed, so
// the player can be caught and turned back wherever it is.
// Playback is simulated: there is no sound.
//
// What to take: in `Player`, the value `y`, what follows from it (`top`, `o` and
// `between`) and `settle`, which lets go of it; then the view that pans `y`, with
// its two layers and the cover. The list behind it can be any page.

import {
  type AnimatedNode,
  Canvas,
  cleanup,
  createAnimatedValue,
  Easing,
  effect,
  type JSX,
  mount,
  Path2D,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button, Slider } from "nsh/base";

const PAGE = "#0e1016";
const SURFACE = "#14171d";
const TEXT = "#eceef1";
const MUTED = "#9a9ea5";

const BAR = 62; // the mini player's height
const MARGIN = 10; // and the space around it
const THUMB = 44; // its cover
const TOP = 72; // the large cover's distance from the panel's top
const SIDE = 28; // the space beside what Now Playing shows

const TITLE = { size: 24, line: 30, mini: 15 / 24 }; // the title, and its scale in the bar
const ARTIST = { size: 17, line: 22, mini: 13 / 17 };

const TRACKS = [
  { title: "Harbor at Six", artist: "Copper Lanterns", length: 214, tint: "#a8604a" },
  { title: "Slow Orbit", artist: "Vela North", length: 187, tint: "#4a5688" },
  { title: "Paper Kites", artist: "Odd Weather", length: 243, tint: "#43807c" },
  { title: "Second Staircase", artist: "The Quiet Annex", length: 176, tint: "#94647c" },
  { title: "Low Hills", artist: "Marrow & Pine", length: 268, tint: "#587a58" },
  { title: "Night Bus Home", artist: "Copper Lanterns", length: 201, tint: "#957048" },
  { title: "Tin Roof Rain", artist: "Sable June", length: 232, tint: "#4a7090" },
  { title: "All the Small Doors", artist: "Vela North", length: 195, tint: "#73649a" },
];

// The covers: one quiet landscape each, by its light and its hills. Changing
// the track slides the next cover in over the one before.
const COVER = /* wgsl */ `
struct Uniforms { was: i32, now: i32, turn: f32, way: f32, radius: f32 }

struct Scene { high: vec3f, low: vec3f, far: vec3f, near: vec3f, sun: vec3f, lean: f32 }

fn scene(i: i32) -> Scene {
  switch i {
    case 0: { return Scene(vec3f(0.55, 0.36, 0.42), vec3f(0.95, 0.69, 0.50), vec3f(0.60, 0.33, 0.35), vec3f(0.31, 0.18, 0.25), vec3f(0.10, -0.05, 0.30), 0.0); }
    case 1: { return Scene(vec3f(0.15, 0.18, 0.33), vec3f(0.42, 0.46, 0.66), vec3f(0.25, 0.29, 0.47), vec3f(0.12, 0.15, 0.27), vec3f(-0.34, -0.38, 0.17), 0.6); }
    case 2: { return Scene(vec3f(0.31, 0.54, 0.55), vec3f(0.85, 0.87, 0.75), vec3f(0.36, 0.56, 0.54), vec3f(0.14, 0.33, 0.35), vec3f(0.36, -0.28, 0.20), -0.7); }
    case 3: { return Scene(vec3f(0.62, 0.49, 0.60), vec3f(0.94, 0.79, 0.78), vec3f(0.64, 0.46, 0.55), vec3f(0.37, 0.25, 0.36), vec3f(-0.20, -0.16, 0.24), 0.9); }
    case 4: { return Scene(vec3f(0.62, 0.73, 0.68), vec3f(0.92, 0.89, 0.71), vec3f(0.48, 0.61, 0.46), vec3f(0.24, 0.38, 0.29), vec3f(0.38, -0.34, 0.18), -1.0); }
    case 5: { return Scene(vec3f(0.25, 0.23, 0.31), vec3f(0.80, 0.60, 0.42), vec3f(0.42, 0.33, 0.34), vec3f(0.17, 0.15, 0.21), vec3f(-0.10, 0.06, 0.22), 0.4); }
    case 6: { return Scene(vec3f(0.36, 0.46, 0.56), vec3f(0.74, 0.81, 0.84), vec3f(0.45, 0.56, 0.65), vec3f(0.22, 0.31, 0.41), vec3f(0.10, -0.42, 0.16), -0.4); }
    default: { return Scene(vec3f(0.44, 0.41, 0.62), vec3f(0.85, 0.77, 0.87), vec3f(0.54, 0.48, 0.70), vec3f(0.29, 0.25, 0.43), vec3f(0.24, -0.20, 0.26), 0.8); }
  }
}

fn cut(d: f32) -> f32 { let w = 1.5 / (nsh.size.x * nsh.scale) * 2.0; return smoothstep(w, -w, d); }

fn art(i: i32, p: vec2f) -> vec3f {
  let s = scene(i);
  var c = mix(s.high, s.low, smoothstep(-1.0, 0.45, p.y));
  let away = length(p - s.sun.xy);
  c += (vec3f(1.0, 0.94, 0.84) - c) * 0.35 * exp(-away * 2.4);
  c = mix(c, vec3f(1.0, 0.95, 0.86), cut(away - s.sun.z) * 0.88);
  let far = 0.24 - 0.13 * sin(p.x * 1.9 + 0.8) * s.lean;
  c = mix(c, mix(s.far, s.low, 0.22 * smoothstep(0.5, 0.0, p.y - far)), cut(far - p.y));
  let near = 0.58 + 0.12 * sin(p.x * 1.5 - 0.5) * s.lean;
  return mix(c, s.near, cut(near - p.y));
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * 2.0 - 1.0;
  let t = clamp(uniforms.turn, 0.0, 1.0);
  let edge = uniforms.way * (1.0 - t) * 2.0;
  let next = p.x - edge;
  var c = art(uniforms.was, p + vec2f(uniforms.way * t * 0.6, 0.0)) * (1.0 - 0.45 * t);
  if (abs(next) <= 1.0) { c = art(uniforms.now, vec2f(next, p.y)); }
  let half = nsh.size * 0.5;
  let q = abs(p * half) - half + vec2f(uniforms.radius);
  let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - uniforms.radius;
  let aa = 0.75 / nsh.scale;
  return vec4f(c, 1.0 - smoothstep(-aa, aa, d));
}`;

// The panel: a bar floating over the list when `open` is 0, the whole stage
// when it is 1, and its shadow. The view moves with the player, so its top
// edge and the cover are never a frame apart; EDGE is the room the shadow has.
const EDGE = 28;
const PANEL = /* wgsl */ `
struct Uniforms { was: vec3f, now: vec3f, turn: f32, open: f32, bar: f32, margin: f32, edge: f32, stage: f32 }

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size - vec2f(0.0, uniforms.edge);
  let o = clamp(uniforms.open, 0.0, 1.0);
  let settle = smoothstep(0.0, 0.35, o);
  let inset = uniforms.margin * (1.0 - settle);
  // Once it leaves the bottom it reaches past the stage, which clips it.
  let low = mix(uniforms.bar, uniforms.stage + uniforms.edge * 2.0, smoothstep(0.0, 0.10, o));
  let start = vec2f(inset, 0.0);
  let end = vec2f(nsh.size.x - inset, low);
  let half = (end - start) * 0.5;
  // Rounded on its way, square once it fills the stage.
  let r = mix(20.0, 30.0, settle) * (1.0 - smoothstep(0.94, 1.0, o));
  let q = abs(p - (start + end) * 0.5) - half + vec2f(r);
  let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
  let aa = 0.75 / nsh.scale;
  let inside = 1.0 - smoothstep(-aa, aa, d);

  let tint = mix(uniforms.was, uniforms.now, clamp(uniforms.turn, 0.0, 1.0));
  let down = clamp(p.y / uniforms.stage, 0.0, 1.0);
  let bar = mix(vec3f(0.135, 0.150, 0.185), tint, 0.16);
  let page = mix(tint * 0.72 + 0.03, mix(vec3f(0.055, 0.062, 0.085), tint, 0.12), smoothstep(0.0, 0.85, down));
  var c = mix(bar, page, settle);
  // Less than one step of color, at random: a slow gradient without bands.
  c += (fract(52.9829189 * fract(dot(floor(uv * nsh.size * nsh.scale), vec2f(0.06711056, 0.00583715)))) - 0.5) / 255.0;
  c += vec3f(0.09) * smoothstep(-1.4, -0.3, d) * (1.0 - 0.6 * settle);

  let shadow = 0.42 * exp(-max(d, 0.0) / 9.0) * smoothstep(uniforms.edge, uniforms.edge * 0.4, d);
  return vec4f(c * inside / max(inside + (1.0 - inside) * shadow, 0.001), inside + (1.0 - inside) * shadow);
}`;

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(Math.floor(seconds) % 60).padStart(2, "0")}`;

const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const smoothstep = (from: number, to: number, v: number) => {
  const t = Math.min(1, Math.max(0, (v - from) / (to - from)));
  return t * t * (3 - 2 * t);
};

/** Line icons in a box of 20 points. */
const ICONS = {
  play: "M6.5 4.5 15.5 10 6.5 15.5Z",
  pause: "M5.5 4.5H8.5V15.5H5.5ZM11.5 4.5H14.5V15.5H11.5Z",
  "chevron-down": "M5 7.5 10 12.5 15 7.5",
  heart: "M10 16.5C3 11.5 3.2 4.8 7 4.8C8.6 4.8 9.5 5.8 10 7C10.5 5.8 11.4 4.8 13 4.8C16.8 4.8 17 11.5 10 16.5",
};
type IconName = keyof typeof ICONS;

function Icon(props: { name: IconName; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        if (props.name === "play" || props.name === "pause") {
          cx.fillStyle = props.tint;
          cx.fill(new Path2D(ICONS[props.name]));
          return;
        }
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D(ICONS[props.name]));
      }}
    />
  );
}

/** The keyboard's focus. */
const FOCUS: ViewStyle = { outlineStyle: "solid", outlineWidth: 2, outlineColor: "#ffffff" };

/** The parts of the position's slider: a thin rail and a round thumb, larger for a finger. */
const THUMB_SIZE = platform.desktop ? 14 : 20;
const SLIDER = {
  trackClass: `justify-center cursor-pointer ${platform.desktop ? "h-5 px-[7px]" : "h-8 px-[10px]"}`,
  indicatorClass: `rounded-full ${platform.desktop ? "h-1.5" : "h-2"}`,
  indicatorStyle: { backgroundColor: "#33363c", boxShadow: "inset 0 0 0 1px #3d4046, inset 0 1px 1px rgba(0,0,0,0.25)" },
  rangeClass: "rounded-full",
  rangeStyle: { backgroundImage: "linear-gradient(180deg, #ced2da 0%, #bfc4cd 100%)", borderWidth: 1, borderColor: "#b4b9c3" },
  thumbClass:
    "rounded-full transition duration-150 motion-reduce:transition-none hover:brightness-105 active:brightness-95 " +
    "focus-visible:outline-2 focus-visible:outline-white focus-visible:outline-offset-2",
  thumbStyle: {
    width: THUMB_SIZE,
    height: THUMB_SIZE,
    borderWidth: 1,
    borderColor: "#c6c9cf",
    backgroundColor: "#dfe1e5",
    backgroundImage: "linear-gradient(180deg, #eceef0 0%, #d6d9de 100%)",
    boxShadow: "0 1px 2px rgba(0,0,0,0.4)",
  },
};

/** Two triangles: the next track, or (`back`) the one before. */
function Skip(props: { size: number; back?: boolean }) {
  return (
    <View style={{ flexDirection: "row", transform: [{ scaleX: props.back ? -1 : 1 }] }}>
      <Icon name="play" size={props.size} tint={TEXT} />
      <View style={{ marginLeft: -props.size * 0.42 }}>
        <Icon name="play" size={props.size} tint={TEXT} />
      </View>
    </View>
  );
}

function Glyph(props: { label: string; size: number; onPress: () => void; children: JSX.Element }) {
  return (
    <Button
      accessibilityLabel={props.label}
      onPress={props.onPress}
      style={{
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        alignItems: "center",
        justifyContent: "center",
        transitionProperty: "transform, colors",
        transitionDuration: 140,
      }}
      hoverStyle={{ backgroundColor: "rgba(255,255,255,0.07)" }}
      activeStyle={{ scale: 0.94, backgroundColor: "rgba(255,255,255,0.12)" }}
      focusVisibleStyle={FOCUS}
    >
      {props.children}
    </Button>
  );
}

/** Marks the track that is on: three bars, low while it is paused. */
function Playing(props: { playing: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 2.5, height: 16 }}>
      <Each of={[9, 15, 11]}>
        {(height) => (
          <View
            style={{
              width: 3,
              height: height(),
              borderRadius: 1.5,
              backgroundColor: TEXT,
              transformOrigin: "bottom",
              scale: [1, props.playing ? 1 : 4 / height()],
              transitionProperty: "transform",
              transitionDuration: 180,
            }}
          />
        )}
      </Each>
    </View>
  );
}

/** What plays. `App` holds it: the player is made again when the window changes its size. */
function createPlayback() {
  return {
    track: signal(0),
    /** The track before, while the covers change, and the way they go. */
    before: signal(0),
    way: signal(1),
    playing: signal(true),
    /** In seconds. */
    at: signal(38),
    open: signal(false),
    liked: signal<Record<number, boolean>>({ 0: true }),
  };
}
type Playback = ReturnType<typeof createPlayback>;

function Player(props: { playback: Playback; width: number; height: number }) {
  const { track, before, way, playing, at, open, liked } = props.playback;
  const W = props.width;
  const H = props.height;
  const DOWN = H - BAR - MARGIN;
  const BIG = Math.min(W - 2 * SIDE, Math.round(H * 0.43));

  // How far down the player is, in points: 0 open, DOWN the mini player.
  const y = createAnimatedValue(open() ? 0 : DOWN);
  const top = y.interpolate({ inputRange: [-240, 0, DOWN, DOWN + 160], outputRange: [-14, 0, DOWN, DOWN + 5] });
  const o = y.interpolate({ inputRange: [0, DOWN], outputRange: [1, 0] });
  const between = (from: number, to: number, a: number, b: number): AnimatedNode =>
    o.interpolate({ inputRange: [from, to], outputRange: [a, b] });
  // The title and artist go round the cover's corner as it grows: down its
  // right side first, then in under it. `v` is how far open the player is.
  const curve = (at: (v: number) => number) => {
    const stops = Array.from({ length: 41 }, (_, i) => i / 40);
    return o.interpolate({ inputRange: stops, outputRange: stops.map(at) });
  };
  const words = (v: number) =>
    lerp(
      (BAR - TITLE.line * TITLE.mini - ARTIST.line * ARTIST.mini) / 2,
      lerp((BAR + THUMB) / 2, TOP + BIG, v) + 10 + 12 * v,
      smoothstep(0, 0.16, v),
    );
  const beside = curve((v) => lerp(lerp(MARGIN + 9 + THUMB, (W + BIG) / 2, v) + 12, SIDE, smoothstep(0.12, 0.34, v)));
  const titleTop = curve(words);
  const artistTop = curve((v) => words(v) + TITLE.line * lerp(TITLE.mini, 1, v) + 3 * v);
  // In the bar they end before its buttons.
  const room = (scale: number) => Math.min(W - 2 * SIDE - 52, (W - 2 * MARGIN - 9 - THUMB - 12 - 8 - 88) / scale);
  // The track's change (0 to 1) and how small the cover is while paused.
  const turn = createAnimatedValue(1);
  const rest = createAnimatedValue(0);

  const settle = (up: boolean, velocity?: number) => {
    open.set(up);
    const to = up ? 0 : DOWN;
    if (reduceMotion()) y.timing(to, { duration: 1 });
    else y.spring(to, { stiffness: 700, damping: 53, velocity });
  };
  const play = (index: number, direction = 1) => {
    const next = (index + TRACKS.length) % TRACKS.length;
    at.set(0);
    playing.set(true);
    if (next === track()) return;
    before.set(track());
    track.set(next);
    way.set(direction);
    turn.set(0);
    if (reduceMotion()) turn.set(1);
    else turn.timing(1, { duration: 300, easing: Easing.out(Easing.cubic) });
  };
  effect(() => {
    const to = playing() ? 0 : 1;
    if (reduceMotion()) rest.set(to);
    else rest.spring(to, { stiffness: 320, damping: 36 });
  });
  // The simulated playback: a second at a time.
  const timer = setInterval(() => {
    if (!playing()) return;
    if (at() + 1 >= TRACKS[track()].length) play(track() + 1);
    else at.set(at() + 1);
  }, 1000);
  cleanup(() => clearInterval(timer));

  const song = () => TRACKS[track()];
  const toggle = (size: number) => (
    <Icon name={playing() ? "pause" : "play"} size={size} tint={TEXT} />
  );
  return (
    <View style={{ width: W, height: H, borderRadius: full() ? 0 : 32, overflow: "hidden", backgroundColor: SURFACE }}>
      <View
        accessibilityElementsHidden={open()}
        style={{ flex: 1, pointerEvents: open() ? "none" : "auto", scale: o.interpolate({ inputRange: [0, 1], outputRange: [1, 0.96] }) }}
      >
        <Scroll style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 12, paddingTop: 44, paddingBottom: BAR + MARGIN + 16 }}>
          <Text role="header" style={{ fontSize: 32, fontWeight: "700", color: TEXT, paddingHorizontal: 8 }}>Late Shift</Text>
          <Text style={{ fontSize: 15, color: MUTED, paddingHorizontal: 8, marginTop: 4, marginBottom: 16 }}>
            {`${TRACKS.length} songs, ${Math.round(TRACKS.reduce((sum, item) => sum + item.length, 0) / 60)} min`}
          </Text>
          <Each of={TRACKS}>
            {(item, index) => (
              <Button
                accessibilityLabel={`${item().title}, ${item().artist}`}
                onPress={() => play(index(), index() < track() ? -1 : 1)}
                style={{ flexDirection: "row", alignItems: "center", gap: 14, height: 72, paddingHorizontal: 8, borderRadius: 14 }}
                hoverStyle={{ backgroundColor: "rgba(255,255,255,0.04)" }}
                activeStyle={{ backgroundColor: "rgba(255,255,255,0.08)" }}
                focusVisibleStyle={FOCUS}
              >
                <Shader
                  source={COVER}
                  uniforms={{ was: index(), now: index(), turn: 1, way: 1, radius: 9 }}
                  style={{ width: 54, height: 54 }}
                />
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: 16, fontWeight: "600", color: TEXT, numberOfLines: 1 }}>{item().title}</Text>
                  <Text style={{ fontSize: 13, color: MUTED, numberOfLines: 1 }}>{item().artist}</Text>
                </View>
                <If
                  when={track() === index()}
                  else={<Text style={{ fontSize: 13, color: MUTED, fontVariant: ["tabular-nums"] }}>{clock(item().length)}</Text>}
                >
                  <Playing playing={playing()} />
                </If>
              </Button>
            )}
          </Each>
        </Scroll>
      </View>

      {/* The list fades out under the mini player, and darkens as it opens. */}
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 0,
          height: 130,
          pointerEvents: "none",
          backgroundImage: "linear-gradient(180deg, rgba(14,16,22,0), rgba(14,16,22,0.8))",
          opacity: between(0, 1, 1, 0),
        }}
      />
      <View
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          width: W,
          height: H,
          pointerEvents: "none",
          backgroundColor: "#090a0e",
          opacity: between(0, 1, 0, 0.6),
        }}
      />

      <View
        pan={{ y }}
        onPanEnd={(e) => settle((e.value?.y ?? 0) + e.velocity.y * 0.18 < DOWN / 2, e.velocity.y)}
        style={{ position: "absolute", left: 0, top: 0, width: W, height: H, translate: [0, top] }}
      >
        <Shader
          source={PANEL}
          uniforms={{ was: TRACKS[before()].tint, now: song().tint, turn, open: o, bar: BAR, margin: MARGIN, edge: EDGE, stage: H }}
          style={{ position: "absolute", left: 0, top: -EDGE, width: W, height: H + EDGE * 2, pointerEvents: "none" }}
        />

        {/* Now Playing */}
        <View
          accessibilityElementsHidden={!open()}
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: W,
            height: H,
            paddingHorizontal: SIDE,
            paddingTop: TOP + BIG + 22,
            paddingBottom: Math.max(20, H * 0.035),
            justifyContent: "space-between",
            pointerEvents: open() ? "auto" : "none",
            opacity: between(0.75, 1, 0, 1),
          }}
        >
          <View style={{ position: "absolute", left: 0, right: 0, top: 14, alignItems: "center" }}>
            <Glyph label="Close Now Playing" size={44} onPress={() => settle(false)}>
              <Icon name="chevron-down" size={24} tint="rgba(255,255,255,0.75)" />
            </Glyph>
          </View>
          {/* The title and artist come to rest here. */}
          <View
            style={{
              height: TITLE.line + 3 + ARTIST.line,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "flex-end",
              marginRight: -10,
            }}
          >
            <Button
              accessibilityLabel="Favorite"
              accessibilityState={{ selected: !!liked()[track()] }}
              onPress={() => liked.set({ ...liked(), [track()]: !liked()[track()] })}
              style={{ width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" }}
              activeStyle={{ scale: 0.92 }}
              focusVisibleStyle={FOCUS}
            >
              <Icon name="heart" size={24} tint={liked()[track()] ? "#f0958c" : "rgba(255,255,255,0.6)"} />
            </Button>
          </View>
          <View style={{ gap: 2 }}>
            <View style={{ marginHorizontal: -10 }}>
              <Slider
                value={at()}
                max={song().length}
                onChange={({ value }) => at.set(value as number)}
                accessibilityLabel="Playback position"
                {...SLIDER}
              />
            </View>
            <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
              <Text style={{ fontSize: 13, color: "rgba(255,255,255,0.7)", fontVariant: ["tabular-nums"] }}>{clock(at())}</Text>
              <Text
                style={{ fontSize: 13, color: "rgba(255,255,255,0.7)", fontVariant: ["tabular-nums"] }}
              >{`-${clock(song().length - at())}`}</Text>
            </View>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 30 }}>
            <Glyph label="Previous track" size={60} onPress={() => play(track() - 1, -1)}>
              <Skip size={26} back />
            </Glyph>
            <Glyph label={playing() ? "Pause" : "Play"} size={72} onPress={() => playing.set(!playing())}>
              {toggle(42)}
            </Glyph>
            <Glyph label="Next track" size={60} onPress={() => play(track() + 1)}>
              <Skip size={26} />
            </Glyph>
          </View>
          <Text
            style={{ fontSize: 14, color: "rgba(255,255,255,0.7)", textAlign: "center", numberOfLines: 1 }}
          >{`Next: ${TRACKS[(track() + 1) % TRACKS.length].title}`}</Text>
        </View>

        {/* The mini player */}
        <View
          accessibilityElementsHidden={open()}
          style={{
            position: "absolute",
            left: MARGIN,
            top: 0,
            width: W - MARGIN * 2,
            height: BAR,
            flexDirection: "row",
            alignItems: "center",
            paddingRight: 8,
            pointerEvents: open() ? "none" : "auto",
            opacity: between(0, 0.1, 1, 0),
          }}
        >
          <Button
            accessibilityLabel={`Open Now Playing: ${song().title}, ${song().artist}`}
            onPress={() => settle(true)}
            style={{ flex: 1, height: BAR, borderRadius: 20 }}
            focusVisibleStyle={FOCUS}
          />
          <Glyph label={playing() ? "Pause" : "Play"} size={44} onPress={() => playing.set(!playing())}>
            {toggle(24)}
          </Glyph>
          <Glyph label="Next track" size={44} onPress={() => play(track() + 1)}>
            <Skip size={18} />
          </Glyph>
        </View>

        {/* The title and artist both share, laid out large as the cover is. */}
        <View
          accessibilityElementsHidden={!open()}
          style={{ position: "absolute", left: 0, top: 0, width: W, height: H, pointerEvents: "none" }}
        >
          <Text
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              maxWidth: room(TITLE.mini),
              fontSize: TITLE.size,
              lineHeight: TITLE.line,
              fontWeight: "700",
              color: TEXT,
              numberOfLines: 1,
              transformOrigin: "top left",
              transform: [{ translateX: beside }, { translateY: titleTop }, { scale: between(0, 1, TITLE.mini, 1) }],
            }}
          >
            {song().title}
          </Text>
          <Text
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              maxWidth: room(ARTIST.mini),
              fontSize: ARTIST.size,
              lineHeight: ARTIST.line,
              color: "rgba(255,255,255,0.78)",
              numberOfLines: 1,
              transformOrigin: "top left",
              transform: [{ translateX: beside }, { translateY: artistTop }, { scale: between(0, 1, ARTIST.mini, 1) }],
            }}
          >
            {song().artist}
          </Text>
        </View>

        {/* The cover both share, laid out large and scaled down into the bar. */}
        <Shader
          source={COVER}
          uniforms={{ was: before(), now: track(), turn, way: way(), radius: between(0, 1, (9 * BIG) / THUMB, 16) }}
          style={{
            position: "absolute",
            left: (W - BIG) / 2,
            top: TOP,
            width: BIG,
            height: BIG,
            pointerEvents: "none",
            transform: [
              { translateX: between(0, 1, MARGIN + 9 + THUMB / 2 - W / 2, 0) },
              { translateY: between(0, 1, BAR / 2 - (TOP + BIG / 2), 0) },
              { scale: between(0, 1, THUMB / BIG, 1).sub(rest.mul(between(0.3, 1, 0, 0.16))) },
            ],
          }}
        />
      </View>
    </View>
  );
}

/** On a phone the app is the screen; in a larger window it stands in the middle. */
const full = () => windowSize().width < 520;

function App() {
  setColorScheme("dark");
  const playback = createPlayback();
  const width = () => (full() ? windowSize().width : 430);
  const height = () => (full() ? windowSize().height : Math.min(880, windowSize().height - 32));
  return (
    <View style={{ flex: 1, backgroundColor: PAGE, alignItems: "center", justifyContent: "center" }}>
      {/* Laid out in points: made again when the window's size changes. */}
      <Each of={[{ width: width(), height: height() }]} key={(size) => `${size.width}x${size.height}`}>
        {(size) => <Player playback={playback} width={size().width} height={size().height} />}
      </Each>
    </View>
  );
}

mount(App);
