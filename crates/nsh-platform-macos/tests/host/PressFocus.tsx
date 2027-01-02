import { mount, signal, Text, View } from "nsh";
import { Input, ShortcutInput, Slider } from "nsh/base";
import { Window } from "nsh/desktop";

/** Controls the keyboard focuses, one that is no control, a text, an empty part of the page, a shortcut to record, a link, a field, a plain text and a disabled control. */
function App() {
  const value = signal(25);
  const focused = signal("none");
  const typed = signal("");
  const heard = (name: string) => ({
    onFocusIn: () => focused.set(name),
    onFocusOut: () => focused.set("none"),
  });
  return (
    <View style={{ flex: 1, padding: 40, gap: 10 }}>
      <Text>{`Focus: ${focused()}`}</Text>
      <Text>{`Value: ${value()}`}</Text>
      <Text>{`Typed: ${typed()}`}</Text>
      <View testID="button" focusable onPress={() => {}} {...heard("button")} style={{ width: 200, height: 30, backgroundColor: "#8ac" }} />
      <View testID="chart" focusable {...heard("chart")} style={{ width: 200, height: 30, backgroundColor: "#ac8" }} />
      <View testID="page" style={{ width: 200, height: 30 }} />
      <View selectable>
        <Text testID="text" style={{ width: 200, height: 30 }}>Selectable</Text>
      </View>
      <View {...heard("slider")}>
        <Slider
          testID="slider"
          value={value()}
          onChange={({ value: v }) => value.set(v as number)}
          class="w-[200px] h-6 justify-center"
          trackClass="h-2 bg-muted"
          indicatorClass="h-full"
          thumbClass="h-4 w-4 rounded-full bg-primary"
        />
      </View>
      <View {...heard("shortcut")}>
        <ShortcutInput testID="shortcut" style={{ width: 200, height: 30 }} />
      </View>
      <View {...heard("link")}>
        <Text>
          <Text testID="link" onPress={() => {}}>Link</Text>
        </Text>
      </View>
      <View {...heard("field")}>
        <Input testID="field" value={typed()} onChange={({ value: v }) => typed.set(v)} style={{ width: 200, height: 24, borderWidth: 1 }} />
      </View>
      <Text testID="label" style={{ width: 200, height: 20 }}>Plain</Text>
      <View testID="disabled" disabled focusable onPress={() => {}} style={{ width: 200, height: 20, backgroundColor: "#ccc" }} />
    </View>
  );
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
