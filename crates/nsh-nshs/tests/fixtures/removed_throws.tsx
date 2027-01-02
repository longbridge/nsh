// Handlers that remove their own view, then throw.
import { ErrorBoundary, mount, signal, Text, View, type ViewRef } from "nsh";

const shown = signal(true);
const open = signal(true);
let held: ViewRef | undefined;

function close(): void {
  shown.set(false);
  throw new Error("closed");
}

/** With the boundary it is in. */
function leave(): void {
  open.set(false);
  throw new Error(held === undefined ? "none" : "left");
}

function App() {
  return (
    <View>
      <ErrorBoundary fallback={<Text>caught</Text>}>
        <View>{shown() ? <View onPress={() => close()}><Text>close</Text></View> : null}</View>
      </ErrorBoundary>
      <If when={open()}>
        <ErrorBoundary fallback={<Text>wrong</Text>}>
          <View ref={(v) => { held = v; }} onPress={() => leave()}><Text>leave</Text></View>
        </ErrorBoundary>
      </If>
      <Text>{open() ? "open" : "left"}</Text>
    </View>
  );
}

mount(App);
