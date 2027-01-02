import { keymap, mount, signal, Text, View } from "nsh";
import { Combobox } from "nsh/base";

mount(() => {
  const open = signal(false);
  const query = signal("");
  const selection = signal<string[]>([]);
  keymap.bind("f12", () => open.set(true), { when: "always" });
  return (
    <View style={{ flex: 1 }}>
      <Combobox
        multiple
        inputTestID="search"
        items={[
          { value: "red", title: "Red" },
          { value: "black", title: "Black", disabled: true },
          { value: "blue", title: "Blue" },
        ]}
        query={query()}
        onQueryChange={({ query: next }) => query.set(next)}
        open={open()}
        onChange={({ value }) => selection.set(value)}
      />
      <Text>{`Query ${query()}`}</Text>
      <Text>{`Selected ${selection().join(",")}`}</Text>
    </View>
  );
});
