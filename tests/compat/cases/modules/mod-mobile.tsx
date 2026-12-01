// A case of the API's test suite (docs/dev/compatibility.md): `nsh/mobile`
// on the headless runtime, which is iOS: `isAvailable` is true, and
// `TabBar`, the system's tab bar on iOS and Android: its tabs (`items`, each `{ title, icon, svg, badge }`), the selected one
// (`selectedIndex`), which the app sets, and `onChange`, which the
// platform reports with the index of the tab the user chose. The bar takes
// the frame the app's style gives it, as a native view does; its script
// checks the frame and the app's side of the selection, and the
// `accentColor` style, which a native component gets as its `accentColor`
// prop.
import { Text, View, signal } from "nsh";
import { TabBar, isAvailable, type TabBarItem } from "nsh/mobile";

const records = { title: "Records", icon: "list.bullet" };
const chart = {
  icon: "chart.bar",
  svg: "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><path d='M4 12h4v8H4zM10 8h4v12h-4zM16 4h4v16h-4z'/></svg>",
};

function App() {
  const selected = signal(0);
  const items = signal<TabBarItem[]>([
    records,
    { title: "Stats", ...chart, badge: "3" },
  ]);
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <Text>{`Mobile: ${isAvailable}`}</Text>
      <Text>{`Tab: ${selected()}`}</Text>
      <Text testID="tab-next" onPress={() => selected.set(1)}>Next tab</Text>
      <Text testID="tab-rename" onPress={() => items.set([records, { title: "Statistics", ...chart, badge: "" }])}>
        Rename
      </Text>
      <TabBar
        testID="tab-bar"
        items={items()}
        selectedIndex={selected()}
        onChange={({ index }) => selected.set(index)}
        style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 60, accentColor: "#34c759" }}
      />
    </View>
  );
}

export default App;
