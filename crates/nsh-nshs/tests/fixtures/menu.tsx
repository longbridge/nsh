// `Menu.popup`: a context menu shown at once; its choice and its closing
// show in the texts.
import { mount, signal, Text, View } from "nsh";
import { Menu } from "nsh/desktop";

const said = signal("nothing");
const closed = signal(false);

function App() {
  Menu.popup(
    [
      { label: "Say hello", onSelect: () => said.set("hello") },
      { type: "separator" },
      false,
      { label: "Off", disabled: true },
    ],
    { x: 10, y: 20 },
  ).then(() => closed.set(true));
  return (
    <View>
      <Text>{`said ${said()}`}</Text>
      <Text>{closed() ? "closed" : "open"}</Text>
    </View>
  );
}

mount(() => <App />);
