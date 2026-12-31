// What a page hears as it comes and goes (`nav-transition.test.tsx`): a list
// that opens a page with each animation, or a `transitionShader`, which the app
// pops again, by its buttons or before the page has come in. One page asks
// before Back pops it, and can open another over it.
import { keymap, mount, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

type Page = "default" | "fade" | "none" | "iris" | "slow" | "asks";
const pages: Page[] = ["default", "fade", "none", "iris", "slow", "asks"];
/** How long the pages with a `transitionShader` take. */
const SHADED: Partial<Record<Page, number>> = { iris: 1000, slow: 4000 };
const IRIS = `
fn shade(uv: vec2f) -> vec4f {
  let t = smoothstep(nsh.progress * 1.2 - 0.04, nsh.progress * 1.2, length(uv - 0.5));
  return mix(sample_to(uv), sample_from(uv), t);
}`;

function App() {
  const nav = createNavStack<Page | "list">(["list"]);
  // Whether the page goes at once, however it came.
  const cut = signal(false);
  const heard = signal<string[]>([]);
  const hear = (event: string) => heard.update((all) => [...all, event]);
  let started = 0;
  keymap.bind("f1", () => nav.pop());
  const button = { height: 56, justifyContent: "center" } as const;
  return (
    <View
      testID="app"
      style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}
      onPress={() => hear("pressed")}
    >
      <View testID="bar" onWheel={() => nav.pop()}>
        <Text>{`depth:${nav.routes().length}`}</Text>
      </View>
      <Text>{`heard:${heard().join(",")}`}</Text>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) =>
          route === "list" ? (
            <NavPage headerVisible={false}>
              <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
                <Each of={pages}>
                  {(page) => (
                    <View role="button" style={button} onPress={() => nav.push(page())}>
                      <Text>{`Open ${page()}`}</Text>
                    </View>
                  )}
                </Each>
                <View
                  role="button"
                  style={button}
                  onPress={() => {
                    nav.push("default");
                    setTimeout(() => nav.pop(), 100);
                  }}
                >
                  <Text>Glance</Text>
                </View>
              </View>
            </NavPage>
          ) : (
            <NavPage
              headerVisible={false}
              animation={cut() ? "none" : SHADED[route] || route === "asks" ? "default" : route}
              transitionShader={SHADED[route] ? { source: IRIS, duration: SHADED[route] } : undefined}
              onTransitionStart={(e) => {
                started = Date.now();
                hear(e.closing ? "goes" : "comes");
              }}
              onTransitionEnd={(e) => {
                // The shader takes longer than the slide that would stand in for it.
                const motion = Date.now() - started >= (SHADED[route] ? 600 : 50);
                hear(`${e.closing ? "gone" : "there"}${motion ? "" : " at once"}`);
              }}
              onDismiss={() => hear("dismissed")}
              popOnBack={route !== "asks"}
              onBackPress={route === "asks" ? () => nav.pop() : undefined}
            >
              <View style={{ flex: 1, backgroundColor: "#ffe082" }}>
                <View role="button" style={button} onPress={() => nav.pop()}>
                  <Text>Pop</Text>
                </View>
                <View
                  role="button"
                  style={button}
                  onPress={() => {
                    cut.set(true);
                    nav.pop();
                  }}
                >
                  <Text>Cut</Text>
                </View>
                <View role="button" style={button} onPress={() => nav.push("slow")}>
                  <Text>Over</Text>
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
