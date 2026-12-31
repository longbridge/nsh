// The web check that an app's Rust crates get random bytes (`tests/web/random/native`).
import { mount, Text, View } from "nsh";
import { Random } from "fixture/random";

mount(() => (
  <View>
    <Text>getrandom 0.3: {Random.fills03() ? "filled" : "empty"}</Text>
    <Text>getrandom 0.4: {Random.fills04() ? "filled" : "empty"}</Text>
  </View>
));
