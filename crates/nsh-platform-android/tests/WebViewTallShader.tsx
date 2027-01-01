// A web view as tall as its page in a shader effect that reads it, and a short one in an effect as tall: the picture of
// either is larger than any GPU's largest texture.
import { mount, Scroll, ShaderEffect, signal, Text, View, WebView } from "nsh";

const HEIGHT = 14000;
const page = `<!doctype html><body style="margin: 0; background: #fed"><p style="height: 200px">page</p>`;
const FLIP = `
fn shade(uv: vec2f) -> vec4f {
  return sample_content(vec2f(uv.x, 1.0 - uv.y));
}`;
const at = signal<"" | "page" | "effect">("");
const loaded = signal(false);
const ticks = signal(0);
const show = (what: "page" | "effect") => {
  at.set(what);
  setInterval(() => loaded() && ticks.set(ticks() + 1), 16);
};

mount(() => (
  <View style={{ flex: 1, paddingTop: 80, gap: 20 }}>
    {(["page", "effect"] as const).map((what) => (
      <Text testID={what} onPress={() => show(what)}>{what}</Text>
    ))}
    {ticks() > 60 && <Text>drawn</Text>}
    {at() !== "" && (
      <Scroll style={{ flex: 1 }}>
        <ShaderEffect source={FLIP} style={{ height: HEIGHT }}>
          <WebView
            html={page}
            scrollable={false}
            onLoad={() => loaded.set(true)}
            style={{ height: at() === "page" ? HEIGHT : 300 }}
          />
        </ShaderEffect>
      </Scroll>
    )}
  </View>
));
