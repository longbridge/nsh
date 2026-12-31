// A case of the API's test suite (docs/dev/compatibility.md): a `selection`
// given to a `DataTable` before its rows and columns are there applies once
// they are, and again after the app takes them all away and brings them back.
import { Text, View, signal } from "nsh";
import { DataTable, type DataTableColumn, type DataTableRef } from "nsh/base";

const fruit = [{ name: "apple", qty: 1 }, { name: "fig", qty: 2 }];
const titles = [
  { key: "name", title: "Name", width: 120 },
  { key: "qty", title: "Qty", width: 80 },
];

export default function BaseDataTableLateSelection() {
  const rows = signal<typeof fruit>([]);
  const columns = signal<DataTableColumn[]>([]);
  const read = signal("none");
  let reads = 0;
  let table!: DataTableRef;
  return (
    <View>
      <View style={{ width: 300, height: 120 }}>
        <DataTable
          ref={r => (table = r)}
          columns={columns()}
          data={rows()}
          cellSelectable
          selection={{ row: 1, column: 1 }}
          style={{ flex: 1 }}
        />
      </View>
      <Text>{() => `Late selection: ${read()}`}</Text>
      <View testID="rows" style={{ height: 20 }} onPress={() => rows.set(rows().length ? [] : fruit)} />
      <View testID="columns" style={{ height: 20 }} onPress={() => columns.set(columns().length ? [] : titles)} />
      <View
        testID="read"
        style={{ height: 20 }}
        onPress={async () => {
          const s = await table.selection();
          read.set(`${++reads}: ${s ? `${s.row},${s.column}` : "cleared"}`);
        }}
      />
    </View>
  );
}
