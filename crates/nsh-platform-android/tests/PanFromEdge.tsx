import { mount, Scroll, signal, Text, View } from "nsh";

// Views that pan from the right edge of the screen (a drawer's edge), around
// strips with room for the same drag and a vertical list. The drags go down on
// marks over that edge, within 20 points of it, and the finger reaches what is
// under them: a view inside the strip there would be scrolled away from the
// edge by the test first.
function Mark(props: { id: string; right: number }) {
  return (
    <View
      testID={props.id}
      style={{ position: "absolute", right: props.right, top: 0, bottom: 0, width: 16, pointerEvents: "none" }}
    />
  );
}

function Strip(props: { onScroll: () => void }) {
  return (
    <Scroll horizontal style={{ height: 80, flexGrow: 0 }} onScroll={props.onScroll}>
      <View style={{ width: 2000, height: 80, backgroundColor: "#dbeafe" }} />
    </Scroll>
  );
}

function App() {
  const last = signal("none");
  const say = (what: string) => last.set(what);
  return (
    <View style={{ flex: 1, paddingTop: 80, gap: 8 }}>
      <Text>{`last: ${last()}`}</Text>
      <View>
        <View panActivation={{ edge: "right" }} onPanStart={() => say("pan")}>
          <Strip onScroll={() => say("strip")} />
        </View>
        <Mark id="edge" right={2} />
        <Mark id="middle" right={150} />
      </View>
      <View>
        <View panActivation={{ edge: "right" }} onTouchStart={() => {}} onPanStart={() => say("heard pan")}>
          <Strip onScroll={() => say("heard strip")} />
        </View>
        <Mark id="heard-edge" right={2} />
      </View>
      <View>
        {/* The shadow and the clip put its children in a box of their own. */}
        <View
          panActivation={{ edge: "right" }}
          onTouchStart={() => {}}
          onPanStart={() => say("shadow pan")}
          style={{ overflow: "hidden", borderRadius: 12, boxShadow: "0px 2px 8px rgb(0 0 0 / 0.3)" }}
        >
          <Strip onScroll={() => say("shadow strip")} />
        </View>
        <Mark id="shadow-edge" right={2} />
      </View>
      <View style={{ flex: 1 }}>
        <View style={{ flex: 1 }} panActivation={{ edge: "right" }} onPanStart={() => say("list pan")}>
          <Scroll style={{ flex: 1 }} onScroll={() => say("list")}>
            <View style={{ height: 3000 }} />
          </Scroll>
        </View>
        <Mark id="list-edge" right={2} />
      </View>
    </View>
  );
}

mount(App);
