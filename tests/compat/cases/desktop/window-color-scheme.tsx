// A case of the API's test suite (docs/dev/compatibility.md): a window's own
// color scheme, `<Window colorScheme>` and `WindowRef.set({ colorScheme })`.
// The window opens in it; inside, `colorScheme()` and `dark:` classes give
// it, while the main window keeps the app's; `null` follows the app again.
import { Text, View, colorScheme, signal } from "nsh";
import { Window, currentWindow } from "nsh/desktop";

function Inside() {
  const win = currentWindow();
  return (
    <View testID="inside" class="bg-white dark:bg-black">
      <Text>{`Inside ${colorScheme()}`}</Text>
      <View testID="light" onPress={() => win.set({ colorScheme: "light" })}>
        <Text>Light</Text>
      </View>
    </View>
  );
}

function App() {
  const scheme = signal<"light" | "dark" | null>("dark");
  return (
    <View testID="main" class="bg-white dark:bg-black" style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Main ${colorScheme()}`}</Text>
      <View testID="follow" onPress={() => scheme.set(null)}>
        <Text>Follow</Text>
      </View>
      <View testID="dark" onPress={() => scheme.set("dark")}>
        <Text>Dark</Text>
      </View>
      <Window id="viewer" parent="main" colorScheme={scheme()} defaultSize={{ width: 280, height: 200 }}>
        <Inside />
      </Window>
    </View>
  );
}

export default App;
