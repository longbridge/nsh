import { createAnimatedValue, mount, Scroll, Text, View } from "nsh";
import { Window } from "nsh/desktop";

/** A bar that shows as the page under it scrolls. */
function App() {
  const top = createAnimatedValue(0);
  return (
    <View>
      <View
        testID="bar"
        style={{ opacity: top.interpolate({ inputRange: [0, 100], outputRange: [0, 1], extrapolate: "clamp" }) }}
      >
        <Text>Bar</Text>
      </View>
      <Scroll testID="page" scrollValue={top} style={{ height: 100 }}>
        <View style={{ height: 1000 }} />
      </Scroll>
    </View>
  );
}

mount(() => <Window id="main"><App /></Window>);
