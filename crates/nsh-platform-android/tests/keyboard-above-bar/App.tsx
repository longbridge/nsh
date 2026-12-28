import { effect, host, keyboardFrame, mount, View } from "nsh";
import { Input } from "nsh/base";

// The keyboard's height as it changes, handed to the regression.
effect(() => host.post("keyboard", keyboardFrame().height));

mount(() => (
  <View style={{ flex: 1 }}>
    <Input placeholder="field" style={{ height: 44, borderWidth: 1 }} />
  </View>
));
