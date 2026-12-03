// A case of the API's test suite (docs/dev/compatibility.md): the look
// props of `DiffView` of `nsh/base`: one column (`layout`), the classic
// `+` / `−` signs (`indicators`), no line numbers (`lineNumbers`), no tint
// on changed lines (`background`), the app's font (`fontFamily`,
// `fontSize`) and row height (`lineHeight`), parts styled by `classes` and
// `styles`, and the counts reported (`onStatsChange`).
import { Text, View, signal } from "nsh";
import { DiffView } from "nsh/base";

export default function BaseDiffProps() {
  const stats = signal("none");
  const codePressed = signal("none");
  const codeSelection = signal("none");
  return (
    <View style={{ paddingTop: 20, gap: 4 }}>
      <DiffView
        testID="diff-props"
        oldValue={"a\nb\n"}
        newValue={"a\nB\n"}
        layout="unified"
        indicators="classic"
        lineNumbers={false}
        background={false}
        fontFamily="Courier"
        fontSize={17}
        lineHeight={30}
        selectLineOnPress
        classes={{ indicatorAdded: "text-[#00ff00]" }}
        styles={{ indicatorDeleted: { opacity: 0.5 } }}
        onStatsChange={({ stats: s }) => stats.set(`+${s.added} -${s.deleted} ${s.hunks}`)}
        onLineNumberPress={({ line: l }) => codePressed.set(`${l.side} ${l.line} #${l.number}`)}
        onLineSelectionChange={({ range: r }) =>
          codeSelection.set(r ? `${r.side} ${r.start}-${r.end}` : "none")
        }
        style={{ width: 390, height: 120 }}
      />
      <Text>{() => `Stats ${stats()}`}</Text>
      <Text>{() => `CodePressed ${codePressed()}`}</Text>
      <Text>{() => `CodeSelection ${codeSelection()}`}</Text>
    </View>
  );
}
