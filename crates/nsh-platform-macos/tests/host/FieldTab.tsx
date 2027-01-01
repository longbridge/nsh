import { mount, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";

/** A field and the button after it, green while its focus shows. */
function App() {
  return (
    <View style={{ flex: 1, padding: 40, gap: 10 }}>
      <Input testID="field" style={{ width: 200, height: 30 }} />
      <View testID="button" onPress={() => {}} class="w-[200px] h-[30px] bg-[#ff0000] focus-visible:bg-[#00ff00]">
        <Text>Save</Text>
      </View>
    </View>
  );
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
