import { keymap, mount, signal, Text, View } from "nsh";
import { EmojiPicker } from "nsh/base";

mount(() => {
  const highlighted = signal("");
  const rtl = signal(true);
  keymap.bind("f2", () => rtl.set(!rtl()));
  return (
    <View style={{ direction: "ltr", flex: 1 }}>
      <EmojiPicker
        searchable={false}
        groups={["recent"]}
        recent={["😀", "😃"]}
        listStyle={{ direction: rtl() ? "rtl" : "ltr" }}
        itemClass="size-9"
        style={{ height: 120 }}
        onHighlightChange={({ highlighted: entry }) => highlighted.set(entry?.emoji ?? "")}
      />
      <Text>{`Highlighted ${highlighted()}`}</Text>
    </View>
  );
});
