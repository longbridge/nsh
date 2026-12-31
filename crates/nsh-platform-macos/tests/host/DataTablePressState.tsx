import { keymap, mount, Text, View } from "nsh";
import { DataTable, type DataTableRef } from "nsh/base";

const Button = (props: { id: string }) => (
  <View
    testID={props.id}
    onPress={() => {}}
    style={{ width: 80, height: 24 }}
    class="group bg-[#dddddd] hover:bg-[#0000ff] active:bg-[#ff0000]"
  >
    <View testID={`${props.id}-mark`} style={{ width: 8, height: 8 }} class="bg-[#dddddd] group-active:bg-[#00ff00]" />
    <Text>Delete</Text>
  </View>
);

let table: DataTableRef | undefined;

mount(() => {
  keymap.bind("f8", () => table?.scrollToRow(11));
  return (
    <View style={{ flex: 1, padding: 20 }}>
      <DataTable
        ref={(r) => (table = r)}
        style={{ flex: 1 }}
        cellSelectable
        cellRangeSelectable
        columns={[
          { key: "name", title: "Name", width: 120 },
          { key: "action", title: "Action", width: 120, renderCell: (cell) => <Button id={`button-${cell.row}`} /> },
        ]}
        data={Array.from({ length: 60 }, (_, i) => ({ name: `Row ${i}`, action: "" }))}
      />
    </View>
  );
});
