// A case of the API's test suite (docs/dev/compatibility.md): shaders that
// blur what is behind them with `sample_backdrop_blur` (a radius in points)
// and `sample_backdrop_lod` (a level of the backdrop's mip chain). Two
// glass buttons side by side over a striped scene, the platform pictures
// their backdrop once for both where it can. A headless run renders no
// pixels, so the script checks the views' layout and that the buttons keep
// their presses over the shaders.
import { Shader, Text, View } from "nsh";
import { signal } from "nsh";

const FROSTED = `
struct Uniforms { radius: f32 }
fn shade(uv: vec2f) -> vec4f {
  let behind = sample_backdrop_blur(uv, uniforms.radius);
  return vec4f(mix(behind.rgb, vec3f(1.0), 0.2), 1.0);
}`;

const LEVEL = `
fn shade(uv: vec2f) -> vec4f {
  return vec4f(sample_backdrop_lod(uv, 3.0).rgb, 1.0);
}`;

function App() {
  const presses = signal(0);
  return (
    <View testID="root" style={{ flex: 1, paddingTop: 64 }}>
      <View testID="scene" style={{ height: 120, backgroundColor: "#2b6cb0" }}>
        <View style={{ height: 40, backgroundColor: "#f6ad55" }} />
        <View testID="bar" style={{ position: "absolute", top: 70, left: 10, flexDirection: "row", gap: 10 }}>
          <Shader
            testID="frosted"
            source={FROSTED}
            uniforms={{ radius: 12 }}
            style={{ width: 80, height: 40, borderRadius: 12, padding: 10 }}
          >
            <View testID="press" onPress={() => presses.set(presses() + 1)}>
              <Text>Glass {presses()}</Text>
            </View>
          </Shader>
          <Shader testID="level" source={LEVEL} style={{ width: 80, height: 40, borderRadius: 12 }} />
        </View>
      </View>
    </View>
  );
}

export default App;
