// A case of the API's test suite (docs/dev/compatibility.md): `lazy`, a
// component whose code loads the first time it renders. One whose load ends
// when the script taps Resolve or Reject shows its `fallback` meanwhile; a
// failed load reaches the `ErrorBoundary` above, whose `reset` loads again;
// once loaded, the component gets its props and every other place shows it
// at once, with no further load. Another loads a module with `import()` (its
// default export), started by `preload` before anything shows it. Its script
// checks each.
import { ErrorBoundary, Text, View, lazy, signal } from "nsh";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

const loads = signal(0);
let running: { resolve: () => void; reject: () => void } | undefined;

const Screen = lazy<{ name: string }>(
  () => {
    loads.set(loads() + 1);
    return new Promise((resolve, reject) => {
      running = {
        resolve: () => resolve((props) => <Text>Screen {props.name}</Text>),
        reject: () => reject(new Error("offline")),
      };
    });
  },
  { fallback: () => <Text>Loading screen</Text> },
);

const Imported = lazy(() => import("./lazy-screen"));

function App() {
  const shown = signal(false);
  const again = signal(false);
  const preloaded = signal("no");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>Loads: {loads()}</Text>
      <ErrorBoundary
        fallback={(error, reset) => (
          <View testID="retry" onPress={reset}>
            <Text>Failed {message(error)}</Text>
          </View>
        )}
      >
        <Screen name="first" />
      </ErrorBoundary>
      <If when={again()}>
        <Screen name="second" />
      </If>
      <View testID="resolve" onPress={() => running?.resolve()}>
        <Text>Resolve</Text>
      </View>
      <View testID="reject" onPress={() => running?.reject()}>
        <Text>Reject</Text>
      </View>
      <View testID="again" onPress={() => again.set(true)}>
        <Text>Again</Text>
      </View>
      <View testID="preload" onPress={() => Imported.preload().then(() => preloaded.set("yes"))}>
        <Text>Preloaded: {preloaded()}</Text>
      </View>
      <View testID="show" onPress={() => shown.set(true)}>
        <Text>Show</Text>
      </View>
      <If when={shown()}>
        <Imported />
      </If>
    </View>
  );
}

export default App;
