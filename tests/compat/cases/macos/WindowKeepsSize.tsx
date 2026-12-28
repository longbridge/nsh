import { mount, Text, View } from "nsh";
import { Window, windowState } from "nsh/desktop";

// A window the app opens itself, which says how much room its display has.
const room = () => windowState()?.display?.visibleBounds.size;

mount(() => (
  <Window id="main" title="Keeps its size" titleBar={{ style: "hidden", height: 40 }}>
    <View testID="page" style={{ flex: 1 }}>
      <Text>{`room: ${room()?.width ?? 0} x ${room()?.height ?? 0}`}</Text>
    </View>
  </Window>
));
