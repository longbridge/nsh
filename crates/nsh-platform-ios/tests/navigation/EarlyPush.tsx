// A stack that gets its second page before its first was drawn
// (`EarlyPush.test.tsx`), as an app does that opens a link while it starts:
// the main thread, busy as at a start, finds the commits of both waiting.
import { Canvas, mount, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

const wait = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

function App() {
  const nav = createNavStack<"root" | "second">(["root"]);
  const busy = signal(false);
  const shown = signal(false);
  const dismissed = signal(0);
  const start = async () => {
    busy.set(true);
    await wait(100);
    shown.set(true);
    await wait(100);
    nav.push("second");
  };
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`depth:${nav.routes().length}`}</Text>
      <Text>{`dismissed:${dismissed()}`}</Text>
      <View role="button" style={{ height: 56 }} onPress={start}>
        <Text>Start</Text>
      </View>
      {busy() ? (
        // Keeps the main thread drawing for longer than `start` takes.
        <Canvas
          style={{ height: 100 }}
          draw={(cx) => {
            cx.fillStyle = "rgba(0, 0, 0, 0.01)";
            for (let i = 0; i < 20000; i++) cx.fillText("Starting", i % 300, 50);
          }}
        />
      ) : null}
      {shown() ? (
        <NavStack state={nav} style={{ flex: 1 }}>
          {(route) => (
            <NavPage title={route} onDismiss={() => dismissed.update((n) => n + 1)}>
              <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
                <Text>{`page:${route}`}</Text>
                <View role="button" style={{ height: 56 }} onPress={() => nav.pop()}>
                  <Text>{`Pop ${route}`}</Text>
                </View>
              </View>
            </NavPage>
          )}
        </NavStack>
      ) : null}
    </View>
  );
}

mount(App);
