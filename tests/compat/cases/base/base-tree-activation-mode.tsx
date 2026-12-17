// `Tree`'s `activationMode="singlePress"`: a single tap on a leaf fires
// `onAction` (including re-tapping an already-selected leaf), while folders
// (including empty `expandable` folders) only expand or collapse on tap.
import { Text, View, signal } from "nsh";
import { Tree, type TreeItem } from "nsh/base";

const files: TreeItem[] = [
  {
    id: "src",
    label: "src",
    children: [{ id: "src/lib.rs", label: "lib.rs" }],
  },
  { id: "lazy", label: "lazy", expandable: true },
  { id: "README.md", label: "README.md" },
];

export default function App() {
  const expanded = signal<string[]>(["src"]);
  const selected = signal<string | null>(null);
  const actions = signal<string[]>([]);

  return (
    <View style={{ flex: 1, paddingTop: 60, gap: 4 }}>
      <Tree
        testID="tree-activation"
        accessibilityLabel="Files"
        items={files}
        activationMode="singlePress"
        expanded={expanded()}
        selected={selected()}
        style={{ height: 160 }}
        itemClass="h-[20px]"
        onExpandedChange={({ expanded: next }) => expanded.set(next)}
        onSelectedChange={({ selected: next }) => selected.set(next)}
        onAction={({ id }) => actions.set([...actions(), id])}
      />
      <Text>{`Selected: ${selected() ?? "none"}`}</Text>
      <Text>{`Expanded: ${expanded().join(",")}`}</Text>
      <Text>{`Actions: ${actions().join(",") || "none"}`}</Text>
    </View>
  );
}
