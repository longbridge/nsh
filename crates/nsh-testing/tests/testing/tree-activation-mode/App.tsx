import { mount, signal, Text, View } from "nsh";
import { Tree, type TreeActivationMode, type TreeItem } from "nsh/base";

const ITEMS: TreeItem[] = [
  {
    id: "src",
    label: "src",
    children: [{ id: "src/lib.rs", label: "lib.rs" }],
  },
  { id: "lazy", label: "lazy", expandable: true },
  { id: "README.md", label: "README.md" },
  { id: "locked.md", label: "locked.md", disabled: true },
];

function App() {
  const mode = signal<TreeActivationMode>("singlePress");
  const expanded = signal<string[]>(["src"]);
  const selected = signal<string | null>(null);
  const log = signal<string[]>([]);

  const push = (entry: string) => log.set([...log(), entry]);

  return (
    <View style={{ flex: 1, gap: 6, padding: 8 }}>
      <View
        testID="toggle-mode"
        onPress={() => mode.set(mode() === "singlePress" ? "doublePress" : "singlePress")}
      >
        <Text>{`mode:${mode()}`}</Text>
      </View>
      <Tree
        testID="files"
        accessibilityLabel="Files"
        items={ITEMS}
        activationMode={mode()}
        expanded={expanded()}
        selected={selected()}
        style={{ height: 180 }}
        onExpandedChange={({ expanded: next }) => expanded.set(next)}
        onSelectedChange={({ selected: next }) => {
          selected.set(next);
          push(`select=${next}`);
        }}
        onExpand={({ id }) => push(`expand=${id}`)}
        onCollapse={({ id }) => push(`collapse=${id}`)}
        onAction={({ id }) => push(`action=${id}`)}
      />
      <Text>{`selected:${selected() ?? "none"}`}</Text>
      <Text>{`expanded:${expanded().join(",")}`}</Text>
      <Text>{`log:${log().join(" ")}`}</Text>
    </View>
  );
}

mount(App);
