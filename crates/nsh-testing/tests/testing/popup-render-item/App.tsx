// A list whose app draws its items, or leaves that to the list, while it is open.
import { host, mount, signal, Text, View } from "nsh";
import { Combobox, Select, type SelectEntry } from "nsh/base";
import { Window } from "nsh/desktop";

const items = [
  { value: "a", title: "A" },
  { value: "b", title: "B" },
];
const drawings = [
  undefined,
  (item: SelectEntry) => <View testID={`narrow ${item.value}`} style={{ width: 200, height: 20 }} />,
  (item: SelectEntry) => <View testID={`wide ${item.value}`} style={{ width: 300, height: 20 }} />,
];
const at = signal(0);

mount(() => (
  <Window id="main">
    <View style={{ width: 800, height: 600 }}>
      {host.params?.kind === "Combobox" ? (
        <Combobox items={items} open renderItem={drawings[at()]} style={{ width: 160, height: 24 }} />
      ) : (
        <Select
          items={items}
          cover={false}
          open
          renderItem={drawings[at()]}
          accessibilityLabel="Field"
          trigger={<View style={{ width: 160, height: 24 }} />}
        />
      )}
      <Text>{`Drawing ${at()}`}</Text>
      <View style={{ position: "absolute", top: 500, left: 0 }}>
        {drawings.map((_, i) => (
          <View testID={`draw ${i}`} style={{ width: 40, height: 20 }} onPress={() => at.set(i)} />
        ))}
      </View>
    </View>
  </Window>
));
