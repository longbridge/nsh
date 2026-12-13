import { mount, signal, Text, View } from "nsh";
import { DiffView, type DiffViewRef } from "nsh/base";
import { Window } from "nsh/desktop";

const lines = Array.from({ length: 400 }, (_, index) => index === 20 ? "target" : `line ${index}`);
const oldValue = lines.join("\n");
const newValue = ["first", ...lines.slice(1, -1), "last"].join("\n");

function App() {
  let diff!: DiffViewRef;
  const reports = signal("");
  const split = signal(false);
  const short = signal(false);
  return (
    <View>
      <View testID="viewport" style={{ height: 400 }}>
        <DiffView
          ref={ref => (diff = ref)}
          oldValue={oldValue}
          newValue={newValue}
          layout={split() ? "split" : "unified"}
          search={{ query: "target" }}
          onSearchChange={({ result }) => reports.update(log => `${log} ${result.current ?? "-"}/${result.count}`)}
          annotations={[{ id: "above", side: "new", line: 8 }]}
          renderAnnotation={() => <View testID="note" style={{ height: short() ? 20 : split() ? 1200 : 700 }} />}
          style={{ flex: 1 }}
        />
      </View>
      <Text>{`Results${reports()}`}</Text>
      <View onPress={() => diff.findNext()}><Text>Next</Text></View>
      <View onPress={() => split.set(true)}><Text>Split</Text></View>
      <View onPress={() => short.set(true)}><Text>Shrink</Text></View>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
