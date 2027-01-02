import { mount, signal, Text, View } from "nsh";
import { Tree } from "nsh/base";

mount(() => {
  const selected = signal("");
  return (
    <View style={{ direction: "ltr", flex: 1 }}>
      <Tree
        items={[{ id: "src", label: "src", children: [{ id: "lib", label: "lib.rs" }] }]}
        listStyle={{ direction: "rtl" }}
        style={{ height: 120 }}
        onSelectedChange={({ selected: id }) => selected.set(id)}
      />
      <Text>{`Selected ${selected()}`}</Text>
    </View>
  );
});
