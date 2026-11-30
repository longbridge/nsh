// A case of the API's test suite (docs/dev/compatibility.md): `TextView`
// of `nsh/base` in a terminal: a code block is named by its language above
// it, and with `codeBlockLanguageLabel` off it is not, the app naming it
// around the view. Its script checks each.
import { View } from "nsh";
import { TextView } from "nsh/base";

export default function App() {
  return (
    <View style={{ flex: 1, gap: 1 }}>
      <TextView markdown={"```rust\nlet shown = 1;\n```"} />
      <TextView markdown={"```python\nhidden = 1\n```"} codeBlockLanguageLabel={false} />
    </View>
  );
}
