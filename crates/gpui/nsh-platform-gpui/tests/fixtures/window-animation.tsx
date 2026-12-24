// Run with: nsh run window-animation.tsx --target gpui
import { createAnimatedValue, mount, Text, View } from "nsh";
import { Button } from "nsh/base";

function App() {
  const x = createAnimatedValue(0);
  const move = (target: number) => {
    void x.spring(target, { stiffness: 246.74, damping: 26.70 });
  };

  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <Button
        style={{ position: "absolute", left: 200, top: 100, width: 70, height: 100 }}
        onPress={() => move(-84.5)}
      ><Text>Home</Text></Button>
      <Button
        style={{ position: "absolute", left: 370, top: 100, width: 70, height: 100 }}
        onPress={() => move(84.5)}
      ><Text>Files</Text></Button>
      <Button
        style={{ position: "absolute", left: 540, top: 100, width: 70, height: 100 }}
        onPress={() => move(253.5)}
      ><Text>Profile</Text></Button>
      <View style={{
        position: "absolute", left: 269.5, top: 132, width: 100, height: 54,
        borderRadius: 27, backgroundColor: "#e8e8e8", pointerEvents: "none",
        transform: [{ translateX: x }],
      }} />
    </View>
  );
}

mount(App);
