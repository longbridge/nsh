// Rows of text, a button that recolors the header and one that counts:
// work a test holds to numbers (`app.workCounts()`).
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

function App() {
  const count = signal(0);
  const dark = signal(false);
  const price = signal("1.00");
  return (
    <View style={{ flex: 1 }}>
      <View testID="header" style={{ backgroundColor: dark() ? "#222222" : "#eeeeee" }}>
        <Text>{`Count: ${count()}`}</Text>
      </View>
      <View testID="recolor" onPress={() => dark.set(!dark())} style={{ width: 40, height: 40 }} />
      <View testID="more" onPress={() => count.set(count() + 1)} style={{ width: 40, height: 40 }} />
      <View testID="price" onPress={() => price.set("1,234,567.89")} style={{ width: 40, height: 40 }} />
      <Text adjustsFontSizeToFit style={{ numberOfLines: 1, width: 60, fontSize: 20 }}>
        {price()}
      </Text>
      <Each of={["Milk", "Eggs", "Bread", "Butter"]}>{(item) => <Text>{item()}</Text>}</Each>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
