// Rows as a server may send them, each keyed by an id of its own.
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { DataTable, type DataTableRef } from "nsh/base";

const count = 20_000;
const json = `[${Array.from({ length: count }, (_, i) => `{"id${i}":"value ${i}"}`).join()}]`;

function App() {
  const rows = signal<Record<string, string>[]>([]);
  let table!: DataTableRef;
  return (
    <View style={{ flex: 1 }}>
      <View onPress={() => rows.set(JSON.parse(json))}><Text>Load</Text></View>
      <View onPress={() => table.scrollToRow(count - 1)}><Text>Last row</Text></View>
      <DataTable
        ref={table}
        columns={[
          { key: "id0", title: "First", width: 100 },
          { key: "id2", title: "Third", width: 100 },
          { key: "id19999", title: "Last", width: 120 },
        ]}
        data={rows()}
        style={{ flex: 1 }}
      />
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
