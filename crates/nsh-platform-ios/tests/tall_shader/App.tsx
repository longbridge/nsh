// Shader effects, backdrops and transitions taller than `MAX_SIDE` (4096 px)
// scale their pictures' CTM along with their bitmap size so the whole box is
// pictured, and a tall effect holding a WebView keeps rendering (#9572).
import { mount, Scroll, Shader, ShaderEffect, signal, Text, View, WebView } from "nsh";

const WIDTH = 300;
const HEIGHT = 5000;
const WEB_HEIGHT = 14000;

const MIRROR_FLIP_CONTENT = `
fn shade(uv: vec2f) -> vec4f {
  return sample_content(vec2f(1.0 - uv.x, 1.0 - uv.y));
}`;

const MIRROR_FLIP_BACKDROP = `
fn shade(uv: vec2f) -> vec4f {
  return sample_backdrop(vec2f(1.0 - uv.x, 1.0 - uv.y));
}`;

const FLIP_CONTENT = `
fn shade(uv: vec2f) -> vec4f {
  return sample_content(vec2f(uv.x, 1.0 - uv.y));
}`;

type Mode = "content" | "backdrop" | "web";
const mode = signal<Mode>("content");
const boxSize = signal("");
const ready = signal(false);
const loaded = signal(false);
const ticks = signal(0);
setInterval(() => {
  if (mode() === "web" && loaded()) ticks.set(ticks() + 1);
}, 16);

const Controls = () => (
  <View
    style={{
      position: "absolute",
      right: 8,
      top: 60,
      gap: 12,
      zIndex: 10,
      backgroundColor: "#ffffff",
      padding: 8,
    }}
  >
    {(["content", "backdrop", "web"] as const).map((m) => (
      <Text
        testID={`mode-${m}`}
        onPress={() => {
          boxSize.set("");
          ready.set(false);
          loaded.set(false);
          ticks.set(0);
          mode.set(m);
        }}
      >
        {m}
      </Text>
    ))}
    <Text>{`active:${mode()}`}</Text>
    <Text>{`size:${boxSize()}`}</Text>
    {ready() && <Text>shader-ready</Text>}
    {ticks() > 30 && <Text>web-drawn</Text>}
  </View>
);

mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff" }}>
    {mode() === "content" && (
      <ShaderEffect
        source={MIRROR_FLIP_CONTENT}
        onReady={() => ready.set(true)}
        onLayout={({ bounds }) =>
          boxSize.set(`${Math.round(bounds.size.width)}x${Math.round(bounds.size.height)}`)
        }
        style={{ position: "absolute", left: 0, top: 0, width: WIDTH, height: HEIGHT }}
      >
        <View style={{ width: WIDTH, height: HEIGHT, backgroundColor: "#ff0000" }}>
          <View
            style={{
              position: "absolute",
              left: WIDTH / 2,
              top: HEIGHT - 600,
              width: WIDTH / 2,
              height: 600,
              backgroundColor: "#0000ff",
            }}
          />
          <Text
            style={{
              position: "absolute",
              left: WIDTH / 2,
              top: HEIGHT - 450,
              width: WIDTH / 2,
              fontSize: 64,
              lineHeight: 72,
              color: "#00ff00",
            }}
          >
            {"████\n████"}
          </Text>
        </View>
      </ShaderEffect>
    )}
    {mode() === "backdrop" && (
      <View style={{ position: "absolute", left: 0, top: 0, width: WIDTH, height: HEIGHT }}>
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: WIDTH,
            height: HEIGHT,
            backgroundColor: "#ff0000",
          }}
        />
        <View
          style={{
            position: "absolute",
            left: WIDTH / 2,
            top: HEIGHT - 600,
            width: WIDTH / 2,
            height: 600,
            backgroundColor: "#0000ff",
          }}
        />
        <Shader
          source={MIRROR_FLIP_BACKDROP}
          onReady={() => ready.set(true)}
          onLayout={({ bounds }) =>
            boxSize.set(`${Math.round(bounds.size.width)}x${Math.round(bounds.size.height)}`)
          }
          style={{ position: "absolute", left: 0, top: 0, width: WIDTH, height: HEIGHT }}
        />
      </View>
    )}
    {mode() === "web" && (
      <Scroll style={{ flex: 1 }}>
        <ShaderEffect source={FLIP_CONTENT} style={{ width: WIDTH, height: WEB_HEIGHT }}>
          <WebView
            html={`<!doctype html><body style="margin:0;background:#fed"><p style="height:200px">page</p></body>`}
            scrollable={false}
            onLoad={() => loaded.set(true)}
            style={{ width: WIDTH, height: WEB_HEIGHT }}
          />
        </ShaderEffect>
      </Scroll>
    )}
    <Controls />
  </View>
));
