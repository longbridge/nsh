// A case of the API's test suite (docs/dev/compatibility.md): a component's
// host takes `focusable` as a view does: false leaves a pressable component
// out of the Tab order, and one given none keeps its own. Its script checks
// each.
import { Text, View } from "nsh";
import { Button, Switch } from "nsh/base";

function App() {
  return (
    <View style={{ flex: 1, paddingTop: 20, gap: 4 }}>
      <Button testID="focus-skipped" focusable={false}>
        <Text>Pointer only</Text>
      </Button>
      <Switch testID="focus-switch" focusable={false} />
      <Button testID="focus-stop">
        <Text>Stop</Text>
      </Button>
    </View>
  );
}

export default App;
