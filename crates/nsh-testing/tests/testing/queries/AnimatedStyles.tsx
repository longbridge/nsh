import { createAnimatedValue, createMotion, Easing, mount, Text, View } from "nsh";
import { Window } from "nsh/desktop";

/** Views whose styles animated values drive. */
function App() {
  const glow = createMotion({ initial: { opacity: 0 } });
  const fade = createAnimatedValue(1);
  const shade = createAnimatedValue(0);
  const button = (label: string, onPress: () => void) => <View onPress={onPress}><Text>{label}</Text></View>;
  return (
    <View>
      <View testID="glow" style={{ width: 20, height: 20, ...glow.style }} />
      <View testID="panel" style={{ opacity: fade }}>
        <View
          testID="card"
          style={{
            opacity: 0.5,
            borderWidth: 1,
            borderColor: shade.interpolate({ inputRange: [0, 1], outputRange: ["#000000", "#ffffff"] }),
            backgroundColor: shade.interpolate({ inputRange: [0, 1], outputRange: ["#ff0000", "#0000ff"] }),
          }}
        >
          <Text>Card</Text>
        </View>
      </View>
      {button("Glow", () => glow.opacity.set(1))}
      {button("Set", () => fade.set(0.25))}
      {button("Fade", () => { fade.timing(0, { duration: 1000, easing: Easing.linear }); })}
      {button("Spring", () => { fade.spring(0.75); })}
      {button("Stop", () => fade.stop())}
      {button("Shade", () => { shade.timing(1, { duration: 1000 }); })}
    </View>
  );
}

mount(() => <Window id="main"><App /></Window>);
