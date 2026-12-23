import { createAnimatedValue, mount, Scroll, Shader, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { desktop, Icon, type IconName } from "./palette";

// A tab bar of Liquid Glass: a shader reads what is behind the bar
// (`sample_backdrop`), frosts it, bends it along the edges and lights the rim.
// The view is larger than the bar by PAD, so the shader also draws its shadow.
const PAD = 28;
const HEIGHT = 64;

const GLASS = /* wgsl */ `
struct Uniforms { lead: f32, trail: f32, count: f32, pad: f32 }

fn rounded(p: vec2f, half: vec2f) -> f32 {
  let r = min(half.x, half.y);
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn normal(p: vec2f, half: vec2f) -> vec2f {
  let e = 0.5;
  let n = vec2f(
    rounded(p + vec2f(e, 0.0), half) - rounded(p - vec2f(e, 0.0), half),
    rounded(p + vec2f(0.0, e), half) - rounded(p - vec2f(0.0, e), half));
  return n / max(length(n), 0.0001);
}

fn behind(p: vec2f) -> vec3f {
  let c = sample_backdrop(clamp(p / nsh.size, vec2f(0.002), vec2f(0.998)));
  return c.rgb * c.a;
}

// A disc of samples on a golden spiral, denser in the middle.
fn frosted(p: vec2f, radius: f32) -> vec3f {
  var sum = vec3f(0.0);
  var weight = 0.0;
  for (var i = 0; i < 28; i++) {
    let t = (f32(i) + 0.5) / 28.0;
    let a = f32(i) * 2.39996;
    let w = exp(-2.0 * t);
    sum += behind(p + vec2f(cos(a), sin(a)) * sqrt(t) * radius) * w;
    weight += w;
  }
  return sum / weight;
}

fn saturated(c: vec3f, amount: f32) -> vec3f {
  let l = dot(c, vec3f(0.2126, 0.7152, 0.0722));
  return max(vec3f(l) + (c - vec3f(l)) * amount, vec3f(0.0));
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let center = nsh.size * 0.5;
  let half = center - vec2f(uniforms.pad);
  let q = p - center;
  let d = rounded(q, half);
  let aa = 0.75 / nsh.scale;
  let inside = 1.0 - smoothstep(-aa, aa, d);

  // Outside: a soft shadow, a little lower than the bar.
  let s = rounded(q - vec2f(0.0, 6.0), half);
  let shadow = 0.34 * exp(-max(s, 0.0) / 9.0) * (1.0 - smoothstep(uniforms.pad * 0.6, uniforms.pad, max(d, 0.0)));
  if (inside <= 0.0) { return vec4f(0.0, 0.0, 0.0, shadow); }

  // The body: frosted, and bent inwards along the edge.
  let n = normal(q, half);
  let band = 1.0 - clamp(-d / 14.0, 0.0, 1.0);
  var color = saturated(frosted(p - n * band * band * 22.0, 15.0), 1.6);
  color = mix(color, vec3f(0.10, 0.11, 0.13), 0.42);

  // The selected pill: clear glass between two springs, a stronger lens.
  let step = half.x * 2.0 / uniforms.count;
  let left = min(uniforms.lead, uniforms.trail);
  let right = max(uniforms.lead, uniforms.trail);
  let stretch = right - left;
  let pill = vec2f(((left + right) * 0.5 + 0.5) * step - half.x, 0.0);
  let pill_half = vec2f((step * (1.0 + stretch)) * 0.5 - 5.0, half.y - 5.0 - min(stretch * 5.0, 7.0));
  let e = rounded(q - pill, pill_half);
  let in_pill = 1.0 - smoothstep(-aa, aa, e);
  if (in_pill > 0.0) {
    let m = normal(q - pill, pill_half);
    let lens = 1.0 - clamp(-e / 16.0, 0.0, 1.0);
    let at = p - m * lens * lens * 26.0;
    // Red bends less than blue: a trace of dispersion at the rim.
    let split = m * lens * lens * 2.4;
    let clear = vec3f(behind(at + split).r, behind(at).g, behind(at - split).b);
    var glass = saturated(mix(clear, frosted(at, 5.0), 0.55), 1.25) * 1.12 + vec3f(0.07);
    let edge = smoothstep(-1.6, -0.2, e);
    glass += vec3f(0.55) * edge * (0.25 + 0.75 * abs(dot(m, normalize(vec2f(-0.45, -1.0)))));
    color = mix(color, glass, in_pill);
  } else {
    color *= 1.0 - 0.16 * exp(-e / 6.0);
  }

  // The rim, lit from the top left and answered at the bottom right.
  let light = abs(dot(n, normalize(vec2f(-0.5, -1.0))));
  color += vec3f(0.50) * smoothstep(-1.5, -0.2, d) * (0.18 + 0.82 * light * light);
  return vec4f(min(color, vec3f(1.0)), inside + (1.0 - inside) * shadow);
}`;

const TABS: { label: string; icon: IconName }[] = [
  { label: "Home", icon: "photos" },
  { label: "Search", icon: "search" },
  { label: "Saved", icon: "star" },
  { label: "Sounds", icon: "media" },
];

const COVERS = [
  { title: "Low Tide", by: "Harbor Lights", back: "#ff6a3d", disc: "#ffd166" },
  { title: "Paper Moon", by: "The Night Shift", back: "#1f3c88", disc: "#f4f1de" },
  { title: "Greenhouse", by: "Fern & Co.", back: "#0f8b6d", disc: "#c8f169" },
  { title: "Slow Signal", by: "Relay", back: "#e63973", disc: "#ffd6e0" },
  { title: "Dry Season", by: "Sandglass", back: "#c98b2b", disc: "#5a2a0c" },
  { title: "Cold Open", by: "First Frame", back: "#3aa7d9", disc: "#0b2540" },
];

/** An album's cover: flat color with a disc, drawn by plain views. */
function Cover(props: { index: number; size: number }) {
  const cover = () => COVERS[props.index % COVERS.length];
  return (
    <View style={{ width: props.size, height: props.size, borderRadius: 14, overflow: "hidden", backgroundColor: cover().back }}>
      <View
        style={{
          position: "absolute",
          left: props.size * 0.3,
          top: props.size * (props.index % 2 ? 0.12 : 0.38),
          width: props.size * 0.62,
          height: props.size * 0.62,
          borderRadius: props.size,
          backgroundColor: cover().disc,
        }}
      />
    </View>
  );
}

function TabBar() {
  const tab = signal(0);
  // Two springs, one quicker: the gap between them is the pill's stretch.
  const lead = createAnimatedValue(0);
  const trail = createAnimatedValue(0);
  const select = (index: number) => {
    tab.set(index);
    lead.spring(index, { stiffness: 420, damping: 32 });
    trail.spring(index, { stiffness: 190, damping: 24 });
  };
  return (
    <Shader
      testID="glass"
      source={GLASS}
      uniforms={{ lead, trail, count: TABS.length, pad: PAD }}
      style={{ pointerEvents: "box-none", width: "100%", maxWidth: 380 + PAD * 2, height: HEIGHT + PAD * 2, padding: PAD, flexDirection: "row" }}
    >
      <Each of={TABS}>
        {(item, index) => (
          <Button
            testID={`tab-${index()}`}
            accessibilityLabel={item().label}
            onPress={() => select(index())}
            style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 3, borderRadius: HEIGHT / 2 }}
          >
            <Icon name={item().icon} size={22} tint="#ffffff" />
            <Text style={{ fontSize: 11, fontWeight: "600", color: "#ffffff", opacity: tab() === index() ? 1 : 0.72 }}>{item().label}</Text>
          </Button>
        )}
      </Each>
    </Shader>
  );
}

function App() {
  const rows = Array.from({ length: 24 }, (_, i) => i);
  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Scroll testID="feed" style={{ flex: 1 }} contentStyle={{ padding: 20, paddingBottom: 130, gap: 14, alignItems: "center" }}>
        <Each of={rows}>
          {(row) => (
            <View style={{ width: "100%", maxWidth: 620, flexDirection: "row", alignItems: "center", gap: 16 }}>
              <Cover index={row()} size={desktop ? 128 : 112} />
              <View style={{ flex: 1, gap: 4 }}>
                <Text style={{ fontSize: 20, fontWeight: "700", color: "#eceef1" }}>{COVERS[row() % COVERS.length].title}</Text>
                <Text style={{ fontSize: 15, color: "#9a9ea5" }}>{COVERS[row() % COVERS.length].by}</Text>
              </View>
              <Cover index={row() + 3} size={desktop ? 128 : 112} />
            </View>
          )}
        </Each>
      </Scroll>
      <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, right: 0, bottom: 0, alignItems: "center" }}>
        <TabBar />
      </View>
    </View>
  );
}

mount(App);
