// `<ErrorBoundary>`: a binding, a component's body, a listener and an
// effect that fail show the fallback in their place; `reset` renders the
// children again; a fallback that fails goes to the boundary above; the
// rest of the app goes on.
import { cleanup, effect, ErrorBoundary, mount, signal, Text, View } from "nsh";

const n = signal(0);
let failBody = false;

function Risky() {
  if (failBody) throw new Error("body");
  effect(() => {
    if (n() === 2) throw new TypeError("effect");
  });
  cleanup(() => console.log("gone"));
  return (
    <View
      onPress={() => {
        throw new Error("press");
      }}
    >
      <Text>{binding()}</Text>
    </View>
  );
}

function binding(): string {
  if (n() === 1) throw new Error("binding");
  return `n${n()}`;
}

function App() {
  return (
    <View>
      <Text>{`count ${n()}`}</Text>
      <ErrorBoundary
        fallback={(error, reset) => (
          <View
            onPress={() => {
              n.set(0);
              reset();
            }}
          >
            <Text>{`caught ${(error as Error).message}`}</Text>
          </View>
        )}
      >
        <Risky />
      </ErrorBoundary>
      <ErrorBoundary fallback={(error) => <Text>{`outer ${(error as Error).message}`}</Text>}>
        <ErrorBoundary
          fallback={(error) => {
            throw new Error(`fallback of ${(error as Error).message}`);
          }}
        >
          <Text>{binding()}</Text>
        </ErrorBoundary>
      </ErrorBoundary>
      <ErrorBoundary fallback={<Text>an element</Text>}>
        <Text>{binding()}</Text>
      </ErrorBoundary>
      <View onPress={() => n.set(n() + 1)}>
        <Text>next</Text>
      </View>
      <View
        onPress={() => {
          failBody = true;
          n.set(2);
        }}
      >
        <Text>fail body</Text>
      </View>
    </View>
  );
}

mount(() => <App />);
