// Heroes on UIKit's own pops (`Hero.test.tsx`): a list page with the
// sources, and `animation="shared"` pages with their heroes. Colors are
// what the test finds in its pictures: the photo is magenta, the badge cyan,
// the card (`sharedBounds`) yellow on the list and magenta on its page, and
// an orange band on the hero page shows where that page is.
import { mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";
import { createNavStack, NavPage, NavStack } from "nsh/base";

type Route = "list" | "photo" | "bounds" | "pair" | "nested" | "drop" | "away" | "wide" | "bare";
const routes: Route[] = ["photo", "bounds", "pair", "nested", "drop", "away", "wide", "bare"];
const magenta = "#ff00ff";
const cyan = "#00ffff";
const yellow = "#ffff00";
// A source moving back from its hero (the core's pop) takes longer than a
// test step waits for the app to settle: a second move would still show.
const slow = { type: "easeInEaseOut", duration: 3000 } as const;

function App() {
  const nav = createNavStack<Route>(["list"]);
  const log = signal<string[]>([]);
  const dismissed = signal(0);
  // Set while the user's pop runs: a style change on the source, which
  // must stay hidden.
  const restyled = signal(false);
  let list: ScrollRef | undefined;
  const hear = (event: string) => log.update((l) => [...l, event]);
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`depth:${nav.routes().length}`}</Text>
      <Text>{`log:${log().join(",")}`}</Text>
      <Text>{`dismissed:${dismissed()}`}</Text>
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) =>
          route === "list" ? (
            <NavPage title="Heroes">
              <Scroll ref={(s) => (list = s)} style={{ flex: 1, backgroundColor: "#ffffff" }}>
                <View style={{ height: 120, flexDirection: "row", alignItems: "center", paddingLeft: 24 }}>
                  <View sharedElement="photo" sharedTransition={slow}
                    style={{ width: 80, height: 80, borderRadius: 16, backgroundColor: magenta, opacity: restyled() ? 0.96 : 1 }} />
                  <View sharedBounds="card" sharedTransition={slow}
                    style={{ position: "absolute", left: 180, top: 20, width: 80, height: 80, borderRadius: 16, backgroundColor: yellow }} />
                  <View sharedElement="badge" sharedTransition={slow}
                    style={{ position: "absolute", left: 300, top: 50, width: 20, height: 20, backgroundColor: cyan }} />
                </View>
                <Each of={routes}>
                  {(r) => (
                    <View role="button" style={{ height: 52, justifyContent: "center", paddingLeft: 24 }}
                      onPress={() => {
                        log.set([]);
                        restyled.set(false);
                        nav.push(r());
                      }}>
                      <Text>{`Open ${r()}`}</Text>
                    </View>
                  )}
                </Each>
                <View style={{ height: 1600 }} />
              </Scroll>
            </NavPage>
          ) : (
            <NavPage title={route} animation="shared" headerVisible={route !== "bare"}
              onDismiss={() => dismissed.update((n) => n + 1)}
              onTransitionStart={(e) => {
                hear(`start:${e.closing}`);
                if (!e.closing) return;
                restyled.set(true);
                // The app takes the page out while the finger still moves.
                if (route === "drop") setTimeout(() => nav.pop(), 50);
              }}
              onTransitionEnd={(e) => hear(`end:${e.closing}`)}
              onGestureCancel={(e) => hear(`cancel:${e.closing}`)}>
              <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
                <Hero route={route} />
                <View style={{ height: 24, backgroundColor: "#ff9500", marginTop: 40 }} />
                <View role="button" style={{ height: 52, justifyContent: "center" }}
                  onPress={() => list?.scrollTo({ y: 1200, animated: false })}>
                  <Text>Scroll list away</Text>
                </View>
                <View role="button" style={{ height: 52, justifyContent: "center" }}
                  onPress={() => nav.pop()}>
                  <Text>Pop</Text>
                </View>
              </View>
              <View testID="edge" style={{ position: "absolute", left: 0, top: 500, width: 4, height: 100 }} />
            </NavPage>
          )
        }
      </NavStack>
    </View>
  );
}

/** The heroes of each page, at the top: square on the 440-point-wide test
 * phone, as their sources are, so a hero's content fills its moving frame
 * up to the corners. */
function Hero(props: { route: Route }) {
  const photo = { width: "100%", height: 440, backgroundColor: magenta } as const;
  switch (props.route) {
    case "bounds":
      // Its content fades into the yellow card's.
      return <View sharedBounds="card" style={photo} />;
    case "pair":
      // Two heroes, the badge drawn above the photo on this page: they
      // stack as their sources' sizes say (the bigger one on top).
      return (
        <View style={{ height: 440 }}>
          <View sharedElement="photo" style={photo} />
          <View sharedElement="badge"
            style={{ position: "absolute", left: 145, top: 100, width: 100, height: 100, backgroundColor: cyan }} />
        </View>
      );
    case "wide":
      // Wider than its square source: its content does not fill the
      // moving frame on the way.
      return <View sharedElement="photo" style={{ ...photo, height: 300 }} />;
    case "nested":
      // The badge in the photo moves with it.
      return (
        <View sharedElement="photo" style={{ ...photo, alignItems: "center", justifyContent: "center" }}>
          <View sharedElement="badge" style={{ width: 100, height: 100, backgroundColor: cyan }} />
        </View>
      );
    default:
      return <View sharedElement="photo" style={photo} />;
  }
}

mount(App);
