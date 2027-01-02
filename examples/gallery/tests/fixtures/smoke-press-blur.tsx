// A press on a button leaves an input editing on macOS, as AppKit's does, and
// ends it in a browser; a row whose keys are the app's ends the editing in its
// press.
import { Keyboard, keymap, mount, platform, signal, Text, View } from "nsh";
import { Input } from "nsh/base";

const count = signal(0);
const rows = signal(0);
keymap.bind("k", () => count.set(count() + 1));

function pressRow() {
  Keyboard.dismiss();
  rows.set(rows() + 1);
}

mount(() => (
  <View class="flex-1 p-4 gap-3 bg-black">
    <Input testID="field" autoCapitalize="none" class="h-10 text-white" />
    <View testID="row" class="h-10 bg-gray-800" onPress={pressRow}>
      <Text class="text-white">Row</Text>
    </View>
    <Text class="text-white">{`shortcut: ${count()} rows: ${rows()}`}</Text>
    <View testID="button" class="h-10 bg-gray-800" onPress={() => {}} />
    <View testID={platform.os} class="w-1 h-1" />
  </View>
));
