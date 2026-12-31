// A list of buttons under bars floating over its first 64 and last 80
// points: kept clear of them by `contentInset`, or by padding the scroll view
// knows nothing of. `nested` puts the rows in a scroll view of their own;
// `tall` has a button between rows that is longer than what the bars leave.
import { host, mount, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";

const mode = String(host.params?.mode ?? "inset");
const rows = Array.from({ length: 24 }, (_, i) => i + 1);

function Rows({ id = "row" }: { id?: string }) {
  return (
    <Each of={rows}>
      {(n) => (
        <Button testID={`${id}-${n()}`} style={{ height: 48, marginBottom: 8 }}>
          <Text>{`Row ${n()}`}</Text>
        </Button>
      )}
    </Each>
  );
}

mount(() => (
  <Scroll testID="scroll" style={{ flex: 1 }} contentInset={mode === "padding" ? undefined : { top: 64, bottom: 80 }}>
    <If when={mode === "nested"} else={<View style={mode === "padding" ? { paddingTop: 64, paddingBottom: 80 } : {}}>
      <Rows />
      <If when={mode === "tall"}>
        <Button testID="tall" style={{ height: 470, marginBottom: 8 }}><Text>Tall</Text></Button>
        <Rows id="after" />
      </If>
    </View>}>
      <View style={{ height: 500 }} />
      <Scroll testID="inner" style={{ height: 300 }} contentInset={{ top: 32, bottom: 40 }}>
        <Rows />
      </Scroll>
      <View style={{ height: 500 }} />
    </If>
  </Scroll>
));
