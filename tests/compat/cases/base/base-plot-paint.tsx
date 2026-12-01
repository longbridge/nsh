// A case of the API's test suite (docs/dev/compatibility.md): what the
// marks of `nsh/base/plot` draw from their own props. On a plot of 100 by
// 100 over 0 to 10 on both axes: a `Line` of its own rows (`data`, `x`,
// `y`, `curve`), colored by its rows' category through the plot's
// `colorScale` (`color`); an `Area` of its own rows (`data`, `x`, `y1`,
// `curve`, `color`); an `Arc` between its own angles and radii
// (`startAngle`, `endAngle`, `innerRadius`, `outerRadius`).
import { View } from "nsh";
import { Arc, Area, Line, Plot } from "nsh/base/plot";

type P = { a: number; b: number; k: string };
const ROWS: P[] = [
  { a: 0, b: 2, k: "hot" },
  { a: 10, b: 8, k: "hot" },
];

function App() {
  return (
    <View style={{ flex: 1, paddingTop: 20, gap: 4 }}>
      <Plot
        data={[{ a: 0, b: 0, k: "cold" }]}
        xScale={{ type: "linear", domain: [0, 10] }}
        yScale={{ type: "linear", domain: [0, 10] }}
        colorScale={{ type: "ordinal", domain: ["hot", "cold"], range: ["#ff0000", "#0000ff"] }}
        interactive={false}
        style={{ width: 100, height: 100 }}
      >
        <Line testID="paint-line" data={ROWS} x="a" y="b" curve="stepAfter" color="k" />
        <Area testID="paint-area" data={ROWS} x="a" y1="b" curve="linear" color="k" />
      </Plot>
      <Plot data={[{ v: 1 }]} interactive={false} style={{ width: 100, height: 100 }}>
        <Arc testID="paint-arc" startAngle={0} endAngle={Math.PI / 2} innerRadius={10} outerRadius={40} />
      </Plot>
    </View>
  );
}

export default App;
