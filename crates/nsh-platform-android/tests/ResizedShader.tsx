// A shader effect that reads its content and changes size, with a child that stays as it is.
import { mount, ShaderEffect, signal, Text, View } from "nsh";

const INVERT = `
fn shade(uv: vec2f) -> vec4f {
  let c = sample_content(uv);
  return vec4f(vec3f(c.a) - c.rgb, c.a);
}`;
const height = signal(200);

mount(() => (
  <View testID="root" style={{ flex: 1, paddingTop: 40, gap: 10 }}>
    <ShaderEffect source={INVERT} style={{ height: height() }}>
      <View testID="child" style={{ height: 100, backgroundColor: "#ff0000" }} />
      <Text>{`height ${height()}`}</Text>
    </ShaderEffect>
    {[201, 150].map((to) => (
      <Text testID={`to${to}`} onPress={() => height.set(to)}>{`${to}`}</Text>
    ))}
  </View>
));
