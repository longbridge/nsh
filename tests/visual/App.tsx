// The app `cargo xtask visual` runs its cases in: they open one by one
// (`cases.json`), so this entry only makes the directory an app.
import { mount, Text, View } from "nsh";

mount(() => (
  <View style={{ flex: 1, padding: 20 }}>
    <Text>Run cargo xtask visual</Text>
  </View>
));
