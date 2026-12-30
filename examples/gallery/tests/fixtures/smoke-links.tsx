// Stops before and after two texts with links: spans that take presses, and
// a TextView's Markdown.
import { mount, signal, Text, View } from "nsh";
import { TextView } from "nsh/base";

function App() {
  const pressed = signal<string[]>([]);
  const press = (name: string) => () => {
    pressed.set([...pressed(), name]);
  };
  return (
    <View style={{ flex: 1, padding: 24, gap: 12 }}>
      <View onPress={press("before")}>
        <Text>Before</Text>
      </View>
      <Text>
        Read the <Text onPress={press("guide")}>guide</Text> or the <Text onPress={press("notes")}>notes</Text>.
      </Text>
      <TextView markdown="Or ask for [help](https://example.com/help)." links="report" onLinkPress={press("help")} />
      <View onPress={press("after")}>
        <Text>After</Text>
      </View>
      <Text>{`pressed: ${pressed().join(" ")}`}</Text>
    </View>
  );
}

mount(() => <App />);
