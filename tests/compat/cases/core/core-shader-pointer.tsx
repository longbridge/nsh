// A case of the API's test suite (docs/dev/compatibility.md): a shader
// reading `nsh.pointer`, where the pointer is over its box in `uv`'s
// terms (`vec2f(-1.0)` while it is elsewhere), which the platform writes
// as the pointer moves, without JS. A headless run renders no pixels, so
// the script checks that such a shader compiles (no `onError`), lays out
// and keeps its children's presses.
import { Shader, Text, View, signal } from "nsh";

const SOURCE = `
struct Uniforms { tint: vec4f }
fn shade(uv: vec2f) -> vec4f {
  if (nsh.pointer.x < 0.0) { return uniforms.tint * 0.5; }
  let light = 1.0 - clamp(distance(uv, nsh.pointer) * 2.0, 0.0, 1.0);
  return vec4f(uniforms.tint.rgb * (0.5 + light), 1.0);
}`;

function CoreShaderPointer() {
  const error = signal("none");
  const presses = signal(0);
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Shader
        testID="spotlight"
        source={SOURCE}
        uniforms={{ tint: "#3366ff" }}
        onError={({ message }) => error.set(message)}
        style={{ width: 200, height: 80, padding: 10 }}
      >
        <View testID="inside" onPress={() => presses.set(presses() + 1)}>
          <Text>Follow the pointer</Text>
        </View>
      </Shader>
      <Text>{`Error ${error()}`}</Text>
      <Text>{`Pressed ${presses()}`}</Text>
    </View>
  );
}

export default CoreShaderPointer;
