// A transition its view's next style cuts short: to a style without one, and to another target.
import { mount, signal, Text, View } from "nsh";

const Button = (props: { id: string; onPress: () => void }) => (
  <View testID={props.id} onPress={props.onPress} style={{ padding: 8, backgroundColor: "#ddd" }}>
    <Text>{props.id}</Text>
  </View>
);

function App() {
  const shift = signal(0);
  const glides = signal(true);
  const presses = signal(0);
  return (
    <View style={{ padding: 40, gap: 8 }}>
      <Text>{`shift=${shift()} glides=${glides()} presses=${presses()}`}</Text>
      <Button id="cut" onPress={() => {
        shift.set(200);
        setTimeout(() => {
          glides.set(false);
          shift.set(0);
        }, 100);
      }} />
      <View
        testID="box"
        onPress={() => presses.set(presses() + 1)}
        class={glides() ? "transition-[translate] duration-300" : ""}
        style={{ width: 60, height: 40, backgroundColor: "#4a8", translate: [0, shift()] }}
      />
    </View>
  );
}

mount(() => <App />);
