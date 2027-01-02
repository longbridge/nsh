import { Input } from "nsh/base";
import { keyboardFrame, mount, signal, Text, View } from "nsh";

/** A focused input the app replaces with a new `autoFocus` one: where the
 * keyboard was meanwhile, and what was typed. */
function App() {
  const pane = signal(1);
  const text = signal("");
  const focused = signal(0);
  const lowest = signal(-1);
  setInterval(() => {
    const height = Math.round(keyboardFrame().height);
    if (lowest() >= 0 && height < lowest()) lowest.set(height);
  }, 8);
  const field = () => {
    pane(); // another pane: a new input
    return (
      <Input
        testID="field"
        autoFocus
        value={text()}
        onFocus={() => focused.set(focused() + 1)}
        onChange={({ value }) => text.set(value)}
        style={{ height: 44 }}
      />
    );
  };
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <View testID="watch" onPress={() => lowest.set(Math.round(keyboardFrame().height))}>
        <Text>Watch</Text>
      </View>
      <View testID="replace" onPress={() => pane.set(pane() + 1)}>
        <Text>Replace</Text>
      </View>
      <Text>{`focused:${focused()} text:${text()}`}</Text>
      <Text>{`keyboard:${Math.round(keyboardFrame().height)} lowest:${lowest()}`}</Text>
      <View>{field()}</View>
    </View>
  );
}

mount(App);
