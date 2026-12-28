// The app's windows: two `<Window>`s, one the user can close and reopen, one
// opened with `Window.open`; their refs, state and events; `displays()`, a
// global shortcut, the Dock's menu, a context menu and header items.
import { keymap, mount, signal, Text, View } from "nsh";
import {
  currentWindow,
  displays,
  focusedWindow,
  GlobalShortcut,
  Menu,
  Window,
  windows,
  windowState,
  type WindowRef,
} from "nsh/desktop";

const settings = signal(false);
const log = signal("");
const say = (text: string): void => log.set(text);

GlobalShortcut.register("mod+shift+space", () => say("shortcut")).then((taken) => say(`registered ${taken}`));

function Main() {
  const win = currentWindow();
  win.on("focusChange", (e) => say(`focus ${JSON.stringify(e)}`));
  keymap.bind("mod+k", () => say("main key"), { scope: "window" });
  return (
    <View contextMenu={[{ label: "Copy", onSelect: () => say("copied") }]}>
      <Text>{`log ${log()}`}</Text>
      <Text>{`${win.id} ${windowState()?.focused ?? "none"}`}</Text>
      <Text>{`windows ${windows()
        .map((w) => w.id)
        .join(",")}`}</Text>
      <Text>{`focused ${focusedWindow()?.id ?? "none"}`}</Text>
      <Text>{`displays ${displays().length}`}</Text>
      <View onPress={() => settings.set(true)}>
        <Text>settings</Text>
      </View>
      <View
        onPress={() => {
          const ref: WindowRef = Window.open(About, { id: "about", title: "About", parent: "main" });
          say(`opened ${ref.id} ${Window.get("about")?.id}`);
        }}
      >
        <Text>about</Text>
      </View>
      <View onPress={() => Window.get("about")?.close()}>
        <Text>close about</Text>
      </View>
      <View onPress={() => Menu.setDockMenu([{ label: "New", onSelect: () => say("dock") }])}>
        <Text>dock</Text>
      </View>
    </View>
  );
}

function About() {
  return <Text>{`about in ${currentWindow().id}`}</Text>;
}

keymap.bind("mod+j", () => say("app key"));

mount(() => (
  <>
    <Window id="main" title="Main">
      {Main}
    </Window>
    <Window
      id="settings"
      open={settings()}
      onOpenChange={(e) => {
        settings.set(e.open);
        say(`settings ${e.open} ${e.reason}`);
      }}
    >
      <Text>the settings</Text>
    </Window>
  </>
));
