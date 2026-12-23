// A cell the app draws keeps its views, and the state in them, while its row
// or the cell is selected; its look follows the selection by class.
import { signal, Text, View } from "nsh";
import { DataTable, type DataTableCell, type DataTableRef, Input } from "nsh/base";

function Note(props: { row: number }) {
  const open = signal(false);
  const draft = signal("");
  return (
    <View style={{ flexDirection: "row" }}>
      <Input
        testID={`draft-${props.row}`}
        value={draft()}
        onChange={({ value }) => draft.set(value)}
        style={{ width: 100, height: 24 }}
      />
      <Text testID={`more-${props.row}`} onPress={() => open.set(!open())}>
        {`Details ${props.row} ${open() ? "open" : "closed"}`}
      </Text>
      <Text class="hidden group-selected/row:flex">{`Row mark ${props.row}`}</Text>
      <Text class="hidden group-selected/cell:flex">{`Cell mark ${props.row}`}</Text>
    </View>
  );
}

export default function BaseDataTableCellState() {
  let table!: DataTableRef;
  return (
    <View>
      <DataTable
        ref={r => (table = r)}
        columns={[
          { key: "name", title: "Name", width: 80 },
          { key: "note", title: "Note", width: 300, renderCell: (cell: DataTableCell) => <Note row={cell.row} /> },
        ]}
        data={[{ name: "Pear" }, { name: "Plum" }]}
        cellSelectable
        classes={{ row: "group/row", cell: "group/cell" }}
        style={{ width: 390, height: 160 }}
      />
      <View testID="select-row" style={{ height: 20 }} onPress={() => table.select({ row: 0 })} />
      <View testID="select-cell" style={{ height: 20 }} onPress={() => table.select({ row: 0, column: 1 })} />
      <View testID="select-none" style={{ height: 20 }} onPress={() => table.select(null)} />
    </View>
  );
}
