import { mount, signal, Text, View } from "nsh";
import { Input } from "nsh/base";

// A focusable view beside a field, and what each is told of the focus.
const events = signal<string[]>([]);
const note = (event: string) => () => events.set([...events(), event]);

mount(() => (
  <View>
    <View
      focusable
      accessibilityLabel="List"
      style={{ height: 80 }}
      onFocus={note("list focus")}
      onBlur={note("list blur")}
      onFocusIn={note("list focus in")}
      onFocusOut={note("list focus out")}
    />
    <Input testID="field" onFocus={note("field focus")} onBlur={note("field blur")} />
    <Text testID="events">{events().join(", ")}</Text>
  </View>
));
