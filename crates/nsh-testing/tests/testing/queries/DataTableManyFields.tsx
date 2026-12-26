// Rows as a server may send them, each keyed by an id of its own: as many
// fields as rows.
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { DataTable } from "nsh/base";

const count = 20_000;
const json = `[${Array.from({ length: count }, (_, i) => `{"id${i}":"value ${i}"}`).join()}]`;
const rows = signal<Record<string, string>[]>([]);

mount(() => <Window id="main">{() => (
  <View style={{ flex: 1 }}>
    <View onPress={() => rows.set(JSON.parse(json))}><Text>Load</Text></View>
    <DataTable
      columns={[{ key: "id0", title: "First", width: 100 }, { key: "id2", title: "Third", width: 100 }]}
      data={rows()}
      style={{ flexGrow: 1 }}
    />
  </View>
)}</Window>);
