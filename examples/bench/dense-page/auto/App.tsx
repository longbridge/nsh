import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { Button, Checkbox, DataTable, type DataTableColumn } from "nsh/base";

// A dense list page (#2066): a sidebar and a DataTable of ~30 visible rows x 12
// columns in an 1800 x 1050 window, every cell drawn by `renderCell` (a
// checkbox, a status pill, a menu button, text), opened by a press.

const NAMES = ["Name", "Namespace", "Node", "Ready", "Restarts", "Age", "IP", "CPU", "Memory"];
const columns: DataTableColumn[] = [
  { key: "check", title: "", width: 40 },
  { key: "status", title: "Status", width: 110, sortable: true },
  ...NAMES.map((n, i) => ({ key: `c${i}`, title: n, width: i === 0 ? 260 : 140, sortable: true })),
  { key: "menu", title: "", width: 56 },
];
const ROWS = Array.from({ length: 200 }, (_, r) => {
  const row: Record<string, string> = { check: "", status: r % 3 ? "Running" : "Pending", menu: "" };
  NAMES.forEach((_, i) => (row[`c${i}`] = `${NAMES[i]} ${r}-${(r * 31 + i * 17) % 997}`));
  return row;
});

function Page(props: { close: () => void }) {
  return (
    <View style={{ flex: 1, flexDirection: "row" }}>
      <View style={{ width: 220, padding: 12, gap: 6 }}>
        <View testID="close" onPress={props.close}><Text>Close</Text></View>
        {["Cluster", "Nodes", "Pods", "Deployments", "Services", "Ingresses", "Config", "Storage", "Events"].map((s) => (
          <Text>{s}</Text>
        ))}
      </View>
      <DataTable
        testID="table"
        columns={columns}
        data={ROWS}
        style={{ flex: 1 }}
        renderCell={(cell) =>
          cell.key === "check" ? (
            <Checkbox checked={false} />
          ) : cell.key === "status" ? (
            <View style={{ paddingHorizontal: 8, borderRadius: 8, backgroundColor: cell.text === "Running" ? "#d1fadf" : "#fef0c7" }}>
              <Text>{cell.text}</Text>
            </View>
          ) : cell.key === "menu" ? (
            <Button label="⋯" variant="ghost" size="small" />
          ) : (
            <Text>{cell.text}</Text>
          )
        }
      />
    </View>
  );
}

function App() {
  const open = signal(false);
  // Run-mode bench (content culling and pacing on): opens itself 4 s in.
  setTimeout(() => {
    console.log(`@@dense press ${Date.now()}`);
    open.set(true);
  }, 4000);
  return (
    <View style={{ flex: 1 }}>
      {() =>
        open() ? (
          <Page close={() => open.set(false)} />
        ) : (
          <View style={{ flex: 1, alignItems: "center", justifyContent: "center" }}>
            <View testID="open" onPress={() => open.set(true)}>
              <Text>Open</Text>
            </View>
          </View>
        )
      }
    </View>
  );
}

mount(() => <Window id="main" size={{ width: 1800, height: 1050 }}>{() => <App />}</Window>);
