// A case of the API's test suite (docs/dev/compatibility.md): what is typed
// or pasted over the chosen title of a `Combobox` of `nsh/base`, which the
// focus selects, is the whole query, also where it starts as the title does.
// Its script checks it.
import { Text, View, signal } from "nsh";
import { Combobox } from "nsh/base";

function App() {
  const query = signal("none");
  return (
    <View style={{ flex: 1, paddingTop: 20, gap: 4 }}>
      <Text>{`Query: ${query()}`}</Text>
      <Combobox
        items={[{ value: "us", title: "US" }, { value: "usd", title: "USD" }]}
        defaultValue={["us"]}
        inputTestID="currency"
        onQueryChange={({ query: next }) => query.set(next)}
      />
    </View>
  );
}

export default App;
