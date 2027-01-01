import { mount, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";

const chosen = signal<string | undefined>(undefined);
const props = {
  get value() {
    return chosen();
  },
};

/** Inputs whose `value` is undefined until the app gives one. */
mount(() => (
  <Window id="main">
    <View>
      <Input testID="bound" value={chosen()} defaultValue="first" />
      <Input testID="spread" {...props} defaultValue="first" />
      <View onPress={() => chosen.set("given")}><Text>Give</Text></View>
      <View onPress={() => chosen.set(undefined)}><Text>Take back</Text></View>
    </View>
  </Window>
));
