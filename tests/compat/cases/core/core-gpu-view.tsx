// A case of the API's test suite (docs/dev/compatibility.md): `gpuView`, a
// view whose box a renderer of the app's own Rust crate draws with the GPU.
// This app has no crate, so nothing is registered under the name: the view
// draws nothing of its own, and the script checks its layout, that its
// children show over it and that its own props (a number, a string, an
// animated value) and event handlers are accepted.
import { Text, View, createAnimatedValue, gpuView, signal } from "nsh";

const Scene = gpuView<{ exposure: number; model: string }, { pick: { part: number } }>(
  "compat/scene",
  { props: ["exposure", "model"], events: ["pick"] },
);

// A renderer can already own the name onError.
const WithEvent = gpuView<{}, { error: { code: number } }>("compat/event", { props: [], events: ["error"] });
const WithProp = gpuView<{ onError: string }>("compat/prop", { props: ["onError"] });

function App() {
  const exposure = createAnimatedValue(1);
  const error = signal("");
  const custom = signal("No renderer event");
  return (
    <View testID="root" style={{ flex: 1, paddingTop: 64 }}>
      <Scene
        testID="scene"
        exposure={exposure}
        model="gear"
        onPick={() => {}}
        onError={({ message }) => error.set(message)}
        style={{ width: 200, height: 100, borderRadius: 12, padding: 10 }}
      >
        <Text testID="label">Over the scene</Text>
      </Scene>
      <Text>{error() ? "Scene unavailable" : "Waiting for the GPU"}</Text>
      <WithEvent onError={({ code }) => custom.set(String(code))} />
      <WithProp onError="retry" />
      <Text>{custom()}</Text>
    </View>
  );
}

export default App;
