// A list of buttons under bars floating over its first 64 and last 80
// points: kept clear of them by `contentInset`, or by padding the scroll view
// knows nothing of. `nested` puts the rows in a scroll view of their own.
import { host, mount, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";

const mode = String(host.params?.mode ?? "inset");
const rows = Array.from({ length: 24 }, (_, i) => i + 1);

function Rows() {
  return (
    <Each of={rows}>
      {(n) => (
        <Button testID={`row-${n()}`} style={{ height: 48, marginBottom: 8 }}>
          <Text>{`Row ${n()}`}</Text>
        </Button>
      )}
    </Each>
  );
}

mount(() => (
  <Scroll testID="scroll" style={{ flex: 1 }} contentInset={mode === "padding" ? undefined : { top: 64, bottom: 80 }}>
    <If when={mode === "nested"} else={<View style={mode === "padding" ? { paddingTop: 64, paddingBottom: 80 } : {}}><Rows /></View>}>
      <View style={{ height: 500 }} />
      <Scroll testID="inner" style={{ height: 300 }} contentInset={{ top: 32, bottom: 40 }}>
        <Rows />
      </Scroll>
      <View style={{ height: 500 }} />
    </If>
  </Scroll>
));
