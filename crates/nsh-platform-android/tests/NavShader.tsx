// A page that shows a shader view of its own, and comes and goes through a
// `transitionShader` (`nav-shader.test.tsx`).
import { mount, Shader, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

const IRIS = `
fn shade(uv: vec2f) -> vec4f {
  let t = smoothstep(nsh.progress * 1.2 - 0.04, nsh.progress * 1.2, length(uv - 0.5));
  return mix(sample_to(uv), sample_from(uv), t);
}`;
const WAVES = `
fn shade(uv: vec2f) -> vec4f {
  return vec4f(0.5 + 0.5 * sin(uv.x * 20.0 + nsh.time), uv.y, 0.6, 1.0);
}`;

function App() {
  const nav = createNavStack<"list" | "page">(["list"]);
  const heard = signal<string[]>([]);
  const hear = (event: string) => heard.update((all) => [...all, event]);
  const button = { height: 56, justifyContent: "center" } as const;
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`heard:${heard().join(",")}`}</Text>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) =>
          route === "list" ? (
            <NavPage headerVisible={false}>
              <View role="button" style={button} onPress={() => nav.push("page")}>
                <Text>Open</Text>
              </View>
            </NavPage>
          ) : (
            <NavPage
              headerVisible={false}
              transitionShader={{ source: IRIS, duration: 200 }}
              onTransitionStart={(e) => hear(e.closing ? "goes" : "comes")}
              onTransitionEnd={(e) => hear(e.closing ? "gone" : "there")}
            >
              <View style={{ flex: 1, backgroundColor: "#ffe082" }}>
                <Shader source={WAVES} style={{ height: 160 }} />
                <View role="button" style={button} onPress={() => nav.pop()}>
                  <Text>Pop</Text>
                </View>
              </View>
            </NavPage>
          )
        }
      </NavStack>
    </View>
  );
}

mount(App);
