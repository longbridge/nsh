import { effect, mount, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";
import { BackHandler } from "nsh/mobile";

/** A stack whose back presses a listener hears and declines while
 * "Listen" is on; its pages count the back requests they hear. "Hide a stack" puts a stack of two pages on the top page,
 * inside a view that is not shown (laid out at no size, as a tab not
 * selected): going back leaves it alone. */
function App() {
  const nav = createNavStack<number>([1]);
  const hiddenNav = createNavStack<number>([1, 2]);
  const listening = signal(false);
  const hiding = signal(false);
  const heard = signal(0);
  const requests = signal(0);
  effect(() => {
    if (listening()) {
      BackHandler.on("press", () => {
        heard.update((n) => n + 1);
        return false;
      });
    }
  });
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`depth:${nav.routes().length} heard:${heard()} hidden:${hiddenNav.routes().length}`}</Text>
      <Text>{`requests:${requests()}`}</Text>
      <View style={{ flexDirection: "row", gap: 16 }}>
        <View role="button" onPress={() => listening.set(!listening())} style={{ height: 44 }}>
          <Text>{listening() ? "Listening" : "Listen"}</Text>
        </View>
        <View role="button" onPress={() => hiding.set(!hiding())} style={{ height: 44 }}>
          <Text>{hiding() ? "Hiding a stack" : "Hide a stack"}</Text>
        </View>
      </View>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(page) => (
          <NavPage title={`Page ${page}`} headerVisible onBackPress={() => requests.update((n) => n + 1)}>
            <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
              <View role="button" onPress={() => nav.push(page + 1)} style={{ height: 50 }}>
                <Text>{`Push from ${page}`}</Text>
              </View>
              <View testID="edge" style={{ position: "absolute", left: 0, top: 200, width: 4, height: 100 }} />
              <If when={hiding() && page > 1 && page === nav.routes().length}>
                <View style={{ display: "none", height: 200 }}>
                  <NavStack state={hiddenNav} style={{ flex: 1 }}>
                    {(inner) => (
                      <NavPage title={`Hidden ${inner}`} headerVisible>
                        <Text>{`hidden page ${inner}`}</Text>
                      </NavPage>
                    )}
                  </NavStack>
                </View>
              </If>
            </View>
          </NavPage>
        )}
      </NavStack>
    </View>
  );
}

mount(App);
