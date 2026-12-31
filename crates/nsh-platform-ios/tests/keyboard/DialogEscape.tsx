import { Dialog } from "nsh/base";
import { keymap, mount, signal, Text, View } from "nsh";

/** A button, and a dialog over another with nothing in them to focus. Shows
 * what closed them; Command+K keeps the upper one open. */
function App() {
  const outer = signal(false);
  const inner = signal(false);
  const kept = signal(false);
  const log = signal("");
  const note = (what: string) => log.update((l) => `${l} ${what}`);
  keymap.bind("mod+1", () => outer.set(true));
  keymap.bind("mod+2", () => inner.set(true));
  keymap.bind("mod+k", () => kept.set(true));
  const content = (name: string) => (
    <View style={{ padding: 40, backgroundColor: "#f4f5f7" }}>
      <Text>{name}</Text>
    </View>
  );
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`log:${log()}`}</Text>
      <View role="button" testID="behind" onFocus={() => note("focus")} onPress={() => {}} style={{ height: 40 }}>
        <Text>behind</Text>
      </View>
      <Dialog
        open={outer()}
        onOpenChange={({ open, reason }) => {
          note(`outer-${reason}`);
          outer.set(open);
        }}
      >
        {content("outer")}
      </Dialog>
      <Dialog
        open={inner()}
        closeOnEscape={!kept()}
        onCancel={() => note("inner-cancel")}
        onOpenChange={({ open }) => inner.set(open)}
      >
        {content("inner")}
      </Dialog>
    </View>
  );
}

mount(App);
