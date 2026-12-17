// A press on a button ends the editing of the focused input: a key bound
// while nothing is edited then reaches the keymap, not the input.
import { keymap, mount, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";

const text = signal("");
const presses = signal(0);
const shortcuts = signal(0);
keymap.bind("x", () => shortcuts.set(shortcuts() + 1), { when: "notEditing" });

mount(() => (
  <View class="flex-1 p-4 gap-4">
    <Input testID="field" value={text()} onChange={(e) => text.set(e.value)} class="h-8 w-40" />
    <Button testID="button" onPress={() => presses.set(presses() + 1)}>
      Button
    </Button>
    <Text>{`presses=${presses()} shortcuts=${shortcuts()}`}</Text>
  </View>
));
