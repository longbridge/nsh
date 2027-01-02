// A view given to refs before it gets its first handler: what the handler
// throws goes to the boundary around it.
import { ErrorBoundary, mount, signal, Text, View, type ViewRef } from "nsh";

function Failing(props: { ref?: (v: ViewRef) => void }) {
  let own: ViewRef | undefined;
  const given = (v: ViewRef): void => {
    own = v;
    props.ref?.(v);
  };
  return (
    <View
      ref={given}
      onPress={() => {
        throw new Error(own === undefined ? "no ref" : "handler");
      }}
    >
      <Text>throw</Text>
    </View>
  );
}

mount(() => {
  const outer = signal<ViewRef | undefined>(undefined);
  return (
    <View>
      <ErrorBoundary fallback={(error) => <Text>{`caught ${(error as Error).message}`}</Text>}>
        <Failing ref={(v: ViewRef) => outer.set(v)} />
      </ErrorBoundary>
    </View>
  );
});
