// A component that gives its inner view to its caller's `ref` in an event.
import { ErrorBoundary, mount, Text, View, type ViewRef } from "nsh";

let given: ViewRef | undefined;

function Field(props: { ref: (view: ViewRef) => void }) {
  let inner: ViewRef | undefined;
  return (
    <View>
      <ErrorBoundary fallback={<Text>caught</Text>}>
        <View ref={inner} onPress={() => { throw new Error(given === undefined ? "none" : "given"); }}><Text>throw</Text></View>
      </ErrorBoundary>
      <View onPress={() => { if (inner !== undefined) props.ref(inner); }}><Text>pass</Text></View>
    </View>
  );
}

mount(() => <Field ref={given} />);
