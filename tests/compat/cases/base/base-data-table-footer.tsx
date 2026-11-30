// A case of the API's test suite (docs/dev/compatibility.md): `DataTable`'s
// footer row, whose label names the summary in the row header and whose
// cells sum and average the rows the table holds.
import { View } from "nsh";
import { DataTable } from "nsh/base";

const columns = [
  { key: "name", title: "Name" },
  { key: "qty", title: "Qty", align: "end" as const, footer: "sum" as const },
  { key: "price", title: "Price", align: "end" as const, footer: "average" as const },
];
const rows = [
  { name: "Ada", qty: 10, price: 2 },
  { name: "Grace", qty: 20, price: 4 },
];

export default function BaseDataTableFooter() {
  return (
    <View style={{ paddingTop: 20 }}>
      <View style={{ width: 390, height: 160 }}>
        <DataTable
          columns={columns}
          data={rows}
          rowHeader
          footerLabel="Total"
          style={{ flex: 1 }}
        />
      </View>
    </View>
  );
}
