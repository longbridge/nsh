// A list whose app draws its items or its sections' headers (`drawn`), or leaves that to the list, while it is open.
import { host, mount, signal, Text, View } from "nsh";
import { Combobox, Select } from "nsh/base";
import { Window } from "nsh/desktop";

const items = [
  { value: "a", title: "A", group: "G" },
  { value: "b", title: "B", group: "G" },
];
const drawings = [
  undefined,
  () => <View style={{ width: 200, height: 20 }} />,
  () => <View style={{ width: 300, height: 20 }} />,
];
const at = signal(0);
const drawn = (part: string) => (host.params?.drawn === part ? drawings[at()] : undefined);

mount(() => (
  <Window id="main">
    <View style={{ width: 800, height: 600 }}>
      {host.params?.kind === "Combobox" ? (
        <Combobox
          items={items}
          open
          renderItem={drawn("items")}
          renderGroup={drawn("headers")}
          style={{ width: 160, height: 24 }}
        />
      ) : (
        <Select
          items={items}
          cover={false}
          open
          renderItem={drawn("items")}
          renderGroup={drawn("headers")}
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
