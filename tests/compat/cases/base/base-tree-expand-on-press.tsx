// `Tree`'s `expandOnPress={false}`: a tap of a folder's row only selects it,
// and a chevron the app draws in the row expands it.
import { Text, View, signal } from "nsh";
import { Tree, type TreeItem } from "nsh/base";

const files: TreeItem[] = [
  { id: "src", label: "src", children: [{ id: "src/lib.rs", label: "lib.rs" }] },
];

export default function App() {
  const expanded = signal<string[]>([]);
  const selected = signal<string | null>(null);
  const toggle = (id: string) =>
    expanded.set(expanded().includes(id) ? expanded().filter((e) => e !== id) : [...expanded(), id]);

  return (
    <View style={{ flex: 1, paddingTop: 60, gap: 4 }}>
      <Tree
        accessibilityLabel="Files"
        items={files}
        expandOnPress={false}
        expanded={expanded()}
        selected={selected()}
        style={{ height: 160 }}
        onExpandedChange={({ expanded: next }) => expanded.set(next)}
        onSelectedChange={({ selected: next }) => selected.set(next)}
        renderItem={(entry) => (
          <View style={{ flexDirection: "row", height: 20 }}>
            <View testID={`chevron-${entry.id}`} onPress={() => toggle(entry.id)} style={{ width: 20 }} />
            <Text>{entry.label}</Text>
          </View>
        )}
      />
      <Text>{`Picked: ${selected() ?? "none"}`}</Text>
      <Text>{`Open: ${expanded().join(",") || "none"}`}</Text>
    </View>
  );
}
