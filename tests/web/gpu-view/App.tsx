// The web check of GPU views (`crates/nsh-platform-web/web/gpu-view-browser.test.mjs`): a GPU view whose renderer
// clears its box to `color`, in a rounded box; a press on it switches the color; its `drawn` events show below it.
// Below, a renderer that starts to animate while it renders the new color shows the frames it has left.
// Then one that draws with a pipeline, one that needs more than WebGL 2 has, and one a press widens and narrows.
// Mount another renderer after a failure to see whether it draws or reports its own error.
import { gpuView, mount, signal, Text, View } from "nsh";
// Registers the `fixture.*` renderers (`native/src/lib.rs`).
import "fixture/native";

const Fill = gpuView<{ color: string }, { drawn: { color: string } }>("fixture.fill", {
  props: ["color"],
  events: ["drawn"],
});

const Settle = gpuView<{ color: string }, { drawn: { color: string; remaining: number } }>("fixture.settle", {
  props: ["color"],
  events: ["drawn"],
});

const Corner = gpuView<object, { drawn: object }>("fixture.corner", { events: ["drawn"] });
const Storage = gpuView("fixture.storage", {});

function App() {
  const color = signal("#ff0000");
  const drawn = signal("none");
  const settle = signal("none");
  const failures = signal<string[]>([]);
  const fail = (view: string, message: string) => failures.update(messages => [...messages, `${view}: ${message}`]);
  const corner = signal("none");
  const storage = signal("none");
  const wide = signal(false);
  const widened = signal<string[]>([]);
  const more = signal(false);
  const later = signal("none");
  return (
    <View style={{ flex: 1, padding: 20, backgroundColor: "#ffffff" }}>
      <View testID="press" onPress={() => color.set(color() === "#ff0000" ? "#00ff00" : "#ff0000")}>
        <Fill
          testID="fill"
          color={color()}
          onDrawn={(e) => drawn.set(e.color)}
          onError={(e) => fail("fill", e.message)}
          style={{ width: 200, height: 100, borderRadius: 24 }}
        />
      </View>
      <Text testID="drawn">{drawn()}</Text>
      <Settle
        color={color()}
        onError={(e) => fail("settle", e.message)}
        onDrawn={(e) => settle.set(`${e.color} ${e.remaining}`)}
        style={{ width: 200, height: 100 }}
      />
      <Text testID="settle">{settle()}</Text>
      <View style={{ flexDirection: "row" }}>
        <Corner testID="corner" onDrawn={() => corner.set("drawn")} style={{ width: 60, height: 40 }} />
        <Storage onError={(e) => storage.set(e.message)} style={{ width: 60, height: 40 }} />
      </View>
      <Text testID="corner-drawn">{corner()}</Text>
      <Text testID="storage">{storage()}</Text>
      <Fill
        testID="widened"
        color={color()}
        onError={(e) => widened.update(messages => [...messages, e.message])}
        style={{ width: wide() ? 300 : 60, height: 40 }}
      />
      <Text testID="widen" onPress={() => wide.set(!wide())}>
        {widened().join(", ") || "none"}
      </Text>
      <Text testID="failures">{failures().join(", ")}</Text>
      <If when={failures().length > 0}>
        <Text testID="add" onPress={() => more.set(true)}>
          Mount another in {color()}
        </Text>
      </If>
      <If when={more()}>
        <Fill
          color={color()}
          onDrawn={(e) => later.set(e.color)}
          onError={(e) => fail("later", e.message)}
          style={{ width: 200, height: 100 }}
        />
        <Text testID="later">{later()}</Text>
      </If>
    </View>
  );
}

mount(() => <App />);
