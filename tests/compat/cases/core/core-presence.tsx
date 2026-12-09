// A case of the API's test suite (docs/dev/compatibility.md): `Presence`
// keeps a child it no longer shows mounted, in its `data-ending-style`
// look, until the transitions that look starts have run, then removes it;
// `when` shows its children while truthy. Its script checks each.
import { Presence, Text, View, signal } from "nsh";

function App() {
  const shown = signal(true);
  const rows = signal(["Alpha", "Beta"]);
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <View testID="toggle" onPress={() => shown.set(!shown())}>
        <Text>Toggle</Text>
      </View>
      <View testID="drop" onPress={() => rows.set(rows().filter((r) => r !== "Beta"))}>
        <Text>Drop Beta</Text>
      </View>
      <Presence when={shown()}>
        <View testID="banner" class="h-10 transition-opacity duration-200 data-ending-style:opacity-0">
          <Text>Banner shown</Text>
        </View>
      </Presence>
      <Presence outOfFlow>
        <Each of={rows()}>
          {(row) => (
            <View class="h-8 transition-opacity duration-200 data-ending-style:opacity-0">
              <Text>Row {row()}</Text>
            </View>
          )}
        </Each>
      </Presence>
    </View>
  );
}

export default App;
