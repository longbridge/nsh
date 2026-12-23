import { type AnimatedNode, cleanup, createAnimatedValue, Easing, effect, type JSX, mount, reduceMotion, Scroll, setColorScheme, Shader, signal, Text, View, windowSize } from "nsh";
import { Button, Slider } from "nsh/base";
import { desktop, focusRing, Icon, sliderFill, sliderLook } from "./palette";

// A mini player that opens into Now Playing. One animated value, how far down
// the player is, drives everything: the panel a shader draws, the cover, title
// and artist that both states share, the two sets of controls and the list behind. The finger
// moves that value directly and springs move it the rest of the way, so the
// player can be caught and turned back wherever it is.
// Playback is simulated: there is no sound.
// Inspired by Mini player that expands like Apple Music: https://kitesmotion.com/a/mini-player-that-expands-like-apple-music-281378
const PAGE = "#0e1016";
const SURFACE = "#14171d";
const TEXT = "#eceef1";
const MUTED = "#9a9ea5";

const BAR = 62; // the mini player's height
const MARGIN = 10; // and the space around it
const THUMB = 44; // its cover
const TOP = 58; // the large cover's distance from the panel's top

const TITLE = { size: 22, line: 28, mini: 15 / 22 }; // the title, and its scale in the bar
const ARTIST = { size: 16, line: 21, mini: 13 / 16 };

const TRACKS = [
  { title: "Harbor at Six", artist: "Copper Lanterns", length: 214, tint: "#c4482f" },
  { title: "Slow Orbit", artist: "Vela North", length: 187, tint: "#3b3f9e" },
  { title: "Paper Kites", artist: "Odd Weather", length: 243, tint: "#0f7f78" },
  { title: "Second Staircase", artist: "The Quiet Annex", length: 176, tint: "#a2407c" },
  { title: "Low Hills", artist: "Marrow & Pine", length: 268, tint: "#3f7a45" },
  { title: "Night Bus Home", artist: "Copper Lanterns", length: 201, tint: "#b9791f" },
  { title: "Tin Roof Rain", artist: "Sable June", length: 232, tint: "#2d6fa8" },
  { title: "All the Small Doors", artist: "Vela North", length: 195, tint: "#7a4fc0" },
];

// The covers: flat shapes, one design per track. Changing the track slides
// the next cover in over the one before.
const COVER = /* wgsl */ `
struct Uniforms { was: i32, now: i32, turn: f32, way: f32, radius: f32 }

fn cut(d: f32) -> f32 { let w = 1.5 / (nsh.size.x * nsh.scale) * 2.0; return smoothstep(w, -w, d); }

fn art(i: i32, p: vec2f) -> vec3f {
  switch i {
    case 0: {
      // A sun over a banded sea.
      var c = vec3f(0.95, 0.42, 0.27);
      c = mix(c, vec3f(1.0, 0.83, 0.48), cut(length(p - vec2f(0.0, -0.02)) - 0.52));
      let band = select(vec3f(0.42, 0.12, 0.20), vec3f(0.62, 0.18, 0.22), fract(p.y * 5.0) < 0.5);
      return mix(c, band, cut(0.12 - p.y));
    }
    case 1: {
      // Rings around a small moon.
      let d = length(p - vec2f(-0.35, 0.35));
      var c = mix(vec3f(0.17, 0.18, 0.46), vec3f(0.25, 0.27, 0.64), step(0.5, fract(d * 2.6)));
      c = mix(c, vec3f(0.96, 0.93, 0.84), cut(d - 0.24));
      return mix(c, vec3f(1.0, 0.55, 0.42), cut(length(p - vec2f(0.36, -0.36)) - 0.13));
    }
    case 2: {
      // Two kites.
      var c = vec3f(0.06, 0.45, 0.43);
      let a = p - vec2f(-0.22, 0.12);
      let b = p - vec2f(0.30, -0.24);
      c = mix(c, select(vec3f(0.98, 0.87, 0.60), vec3f(0.93, 0.70, 0.34), a.x > 0.0), cut(abs(a.x) * 1.35 + abs(a.y) - 0.62));
      return mix(c, select(vec3f(0.99, 0.55, 0.42), vec3f(0.85, 0.35, 0.30), b.x > 0.0), cut(abs(b.x) * 1.35 + abs(b.y) - 0.40));
    }
    case 3: {
      // Steps going up.
      let k = floor((p.x + 1.0) * 2.5);
      let rise = 0.62 - k * 0.30;
      let c = mix(vec3f(0.98, 0.78, 0.82), vec3f(0.95, 0.60, 0.70), cut(length(p - vec2f(-0.42, -0.42)) - 0.30));
      return mix(c, mix(vec3f(0.36, 0.12, 0.34), vec3f(0.72, 0.26, 0.52), k / 4.0), cut(rise - p.y));
    }
    case 4: {
      // Hills, one behind the other.
      var c = vec3f(0.86, 0.90, 0.70);
      c = mix(c, vec3f(0.99, 0.75, 0.36), cut(length(p - vec2f(0.38, -0.40)) - 0.25));
      c = mix(c, vec3f(0.52, 0.68, 0.42), cut(length(p - vec2f(-0.55, 0.95)) - 1.05));
      c = mix(c, vec3f(0.26, 0.49, 0.31), cut(length(p - vec2f(0.75, 1.25)) - 1.20));
      return mix(c, vec3f(0.12, 0.29, 0.22), cut(length(p - vec2f(-0.25, 1.85)) - 1.30));
    }
    case 5: {
      // Windows, some of them lit.
      let g = (p + 1.0) * 2.5;
      let cell = floor(g);
      let q = abs(fract(g) - 0.5);
      let lit = fract(cell.x * 0.37 + cell.y * 0.71 + cell.x * cell.y * 0.29) < 0.42;
      let window = cut((max(q.x, q.y) - 0.32) * 0.4);
      return mix(vec3f(0.14, 0.13, 0.20), select(vec3f(0.24, 0.23, 0.34), vec3f(0.99, 0.76, 0.33), lit), window);
    }
    case 6: {
      // Slanting rain.
      let s = p.x * 0.86 + p.y * 0.5;
      let lane = floor(s * 5.0);
      let along = fract((p.y * 0.86 - p.x * 0.5) * 0.9 + lane * 0.37);
      let drop = cut((abs(fract(s * 5.0) - 0.5) - 0.17) * 0.2) * step(along, 0.62);
      return mix(vec3f(0.11, 0.30, 0.50), vec3f(0.62, 0.84, 0.94), drop);
    }
    default: {
      // Arches inside arches.
      let q = vec2f(p.x, p.y - 0.18);
      let d = select(length(q), abs(q.x), q.y > 0.0);
      let k = floor(d * 5.0);
      let shade = select(vec3f(0.95, 0.87, 0.98), vec3f(0.49, 0.31, 0.78), k % 2.0 < 0.5);
      return mix(shade, vec3f(0.26, 0.15, 0.46), cut(0.8 - d));
    }
  }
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
  let r = mix(20.0, 26.0, settle);
  let q = abs(p - (start + end) * 0.5) - half + vec2f(r);
  let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
  let aa = 0.75 / nsh.scale;
  let inside = 1.0 - smoothstep(-aa, aa, d);

  let tint = mix(uniforms.was, uniforms.now, clamp(uniforms.turn, 0.0, 1.0));
  let down = clamp(p.y / uniforms.stage, 0.0, 1.0);
  let bar = mix(vec3f(0.135, 0.150, 0.185), tint, 0.16);
  let page = mix(tint * 0.72 + 0.03, mix(vec3f(0.055, 0.062, 0.085), tint, 0.12), smoothstep(0.0, 0.85, down));
  var c = mix(bar, page, settle);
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
      style={{ width: props.size, height: props.size, borderRadius: props.size / 2, alignItems: "center", justifyContent: "center", transitionProperty: "transform, colors", transitionDuration: 140 }}
      hoverStyle={{ backgroundColor: "rgba(255,255,255,0.07)" }}
      activeStyle={{ scale: 0.88, backgroundColor: "rgba(255,255,255,0.12)" }}
      focusVisibleStyle={focusRing()}
    >
      {props.children}
    </Button>
  );
}

/** Three bars that dance while the track plays. */
function Playing(props: { playing: boolean }) {
  const bars = [0.5, 0.9, 0.65].map((v) => createAnimatedValue(v));
  effect(() => {
    if (props.playing && !reduceMotion()) {
      bars.forEach((bar, i) => bar.keyframes([0.35, 1, 0.5, 0.85, 0.35], { duration: 900 + i * 170, iterations: "infinite", easing: "easeInOut", frameRate: 30 }));
    } else {
      bars.forEach((bar) => bar.timing(0.25, { duration: 180 }));
    }
  });
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 2.5, height: 16 }}>
      <Each of={bars}>
        {(bar) => <View style={{ width: 3, height: 16, borderRadius: 1.5, backgroundColor: TEXT, transformOrigin: "bottom", transform: [{ scaleY: bar() }] }} />}
      </Each>
    </View>
  );
}

// What plays, kept here: the player is laid out again when the window changes.
const track = signal(0);
const before = signal(0);
const way = signal(1);
const playing = signal(true);
const at = signal(38);
const open = signal(false);

const bounce = signal(25);
const depth = signal(60);

function Player(props: { width: number; height: number }) {
  const W = props.width;
  const H = props.height;
  const DOWN = H - BAR - MARGIN;
  const BIG = Math.min(W - 72, Math.round(H * 0.44));

  // How far down the player is, in points: 0 open, DOWN the mini player.
  const y = createAnimatedValue(open() ? 0 : DOWN);
  const top = y.interpolate({ inputRange: [-240, 0, DOWN, DOWN + 160], outputRange: [-14, 0, DOWN, DOWN + 5] });
  const o = y.interpolate({ inputRange: [0, DOWN], outputRange: [1, 0] });
  const between = (from: number, to: number, a: number, b: number): AnimatedNode => o.interpolate({ inputRange: [from, to], outputRange: [a, b] });
  // The title and artist go round the cover's corner as it grows: down its
  // right side first, then in under it. `v` is how far open the player is.
  const curve = (at: (v: number) => number) => {
    const stops = Array.from({ length: 41 }, (_, i) => i / 40);
    return o.interpolate({ inputRange: stops, outputRange: stops.map(at) });
  };
  const words = (v: number) => lerp((BAR - TITLE.line * TITLE.mini - ARTIST.line * ARTIST.mini) / 2, lerp((BAR + THUMB) / 2, TOP + BIG, v) + 10 + 12 * v, smoothstep(0, 0.16, v));
  const beside = curve((v) => lerp(lerp(MARGIN + 9 + THUMB, (W + BIG) / 2, v) + 12, 36, smoothstep(0.15, 0.5, v)));
  const titleTop = curve(words);
  const artistTop = curve((v) => words(v) + TITLE.line * lerp(TITLE.mini, 1, v) + 3 * v);
  // In the bar they end before its buttons.
  const room = (scale: number) => Math.min(W - 72, (W - 2 * MARGIN - 9 - THUMB - 12 - 8 - 88) / scale);
  // The track's change (0 to 1) and how small the cover is while paused.
  const turn = createAnimatedValue(1);
  const rest = createAnimatedValue(0);

  const settle = (up: boolean, velocity?: number) => {
    open.set(up);
    const to = up ? 0 : DOWN;
    if (reduceMotion()) y.timing(to, { duration: 1 });
    else y.spring(to, { stiffness: 300, damping: 34 - bounce() * 0.16, velocity });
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
    else turn.timing(1, { duration: 420, easing: Easing.out(Easing.cubic) });
  };
  effect(() => {
    const to = playing() ? 0 : 1;
    if (reduceMotion()) rest.set(to);
    else rest.spring(to, { stiffness: 260, damping: 20 });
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
    <View style={{ width: W, height: H, borderRadius: 28, overflow: "hidden", backgroundColor: SURFACE }}>
      <View
        accessibilityElementsHidden={open()}
        style={{ flex: 1, pointerEvents: open() ? "none" : "auto", scale: o.interpolate({ inputRange: [0, 1], outputRange: [1, 1 - depth() * 0.0016] }) }}
      >
        <Scroll style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 12, paddingTop: 20, paddingBottom: BAR + MARGIN + 16 }}>
          <Text style={{ fontSize: 26, fontWeight: "700", color: TEXT, paddingHorizontal: 8, marginBottom: 10 }}>Late Shift</Text>
          <Each of={TRACKS}>
            {(item, index) => (
              <Button
                testID={`track-${index()}`}
                accessibilityLabel={`${item().title}, ${item().artist}`}
                onPress={() => play(index(), index() < track() ? -1 : 1)}
                style={{ flexDirection: "row", alignItems: "center", gap: 14, height: 66, paddingHorizontal: 8, borderRadius: 14 }}
                hoverStyle={{ backgroundColor: "rgba(255,255,255,0.04)" }}
                activeStyle={{ backgroundColor: "rgba(255,255,255,0.08)" }}
                focusVisibleStyle={focusRing()}
              >
                <Shader source={COVER} uniforms={{ was: index(), now: index(), turn: 1, way: 1, radius: 9 }} style={{ width: 50, height: 50 }} />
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
      <View style={{ position: "absolute", left: 0, top: 0, width: W, height: H, pointerEvents: "none", backgroundColor: "#090a0e", opacity: between(0, 1, 0, 0.6) }} />

      <View
        testID="player"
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
            paddingHorizontal: 36,
            paddingTop: TOP + BIG + 22,
            paddingBottom: 26,
            justifyContent: "space-between",
            pointerEvents: open() ? "auto" : "none",
            opacity: between(0.55, 0.95, 0, 1),
          }}
        >
          <View style={{ position: "absolute", left: 0, right: 0, top: 6, alignItems: "center" }}>
            <Glyph label="Close Now Playing" size={44} onPress={() => settle(false)}>
              <Icon name="chevron-down" size={24} tint="rgba(255,255,255,0.75)" />
            </Glyph>
          </View>
          {/* The title and artist come to rest here. */}
          <View style={{ height: TITLE.line + 3 + ARTIST.line }} />
          <View style={{ gap: 2 }}>
            <Slider
              value={at()}
              max={song().length}
              onChange={({ value }) => at.set(value as number)}
              accessibilityLabel="Playback position"
              rangeStyle={sliderFill(0, at() / song().length)}
              {...sliderLook()}
            />
            <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
              <Text style={{ fontSize: 12, color: "rgba(255,255,255,0.6)", fontVariant: ["tabular-nums"] }}>{clock(at())}</Text>
              <Text style={{ fontSize: 12, color: "rgba(255,255,255,0.6)", fontVariant: ["tabular-nums"] }}>{`-${clock(song().length - at())}`}</Text>
            </View>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 26 }}>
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
            testID="mini"
            accessibilityLabel={`Open Now Playing: ${song().title}, ${song().artist}`}
            onPress={() => settle(true)}
            style={{ flex: 1, height: BAR, borderRadius: 20 }}
            focusVisibleStyle={focusRing()}
          />
          <Glyph label={playing() ? "Pause" : "Play"} size={44} onPress={() => playing.set(!playing())}>
            {toggle(24)}
          </Glyph>
          <Glyph label="Next track" size={44} onPress={() => play(track() + 1)}>
            <Skip size={18} />
          </Glyph>
        </View>

        {/* The title and artist both share, laid out large as the cover is. */}
        <View accessibilityElementsHidden={!open()} style={{ position: "absolute", left: 0, top: 0, width: W, height: H, pointerEvents: "none" }}>
          <Text
            testID="title"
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
            testID="artist"
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              maxWidth: room(ARTIST.mini),
              fontSize: ARTIST.size,
              lineHeight: ARTIST.line,
              color: "rgba(255,255,255,0.66)",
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
          testID="cover"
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

/** A parameter: its name and value over a slider. */
function Param(props: { label: string; value: number; onChange: (value: number) => void }) {
  return (
    <View style={{ flex: 1, gap: 4 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, color: MUTED }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: TEXT, fontVariant: ["tabular-nums"] }}>{`${props.value}%`}</Text>
      </View>
      <Slider
        value={props.value}
        onChange={({ value }) => props.onChange(value as number)}
        accessibilityLabel={props.label}
        rangeStyle={sliderFill(0, props.value / 100)}
        {...sliderLook()}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const width = () => Math.min(400, windowSize().width - 24);
  const height = () => Math.max(560, Math.min(740, windowSize().height - (desktop ? 112 : 120)));
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ padding: 12, alignItems: "center", minHeight: windowSize().height, justifyContent: "center" }}>
      <View style={{ width: width(), gap: 12 }}>
        {/* Laid out in points: made again when the window's size changes. */}
        <Each of={[{ width: width(), height: height() }]} key={(size) => `${size.width}x${size.height}`}>
          {(size) => <Player width={size().width} height={size().height} />}
        </Each>
        <View style={{ flexDirection: "row", gap: 24, borderRadius: 24, backgroundColor: SURFACE, paddingHorizontal: 20, paddingVertical: 14 }}>
          <Param label="Bounce" value={bounce()} onChange={(v) => bounce.set(v)} />
          <Param label="Depth" value={depth()} onChange={(v) => depth.set(v)} />
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
