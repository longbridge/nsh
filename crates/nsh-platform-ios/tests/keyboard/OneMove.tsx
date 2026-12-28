import { Input } from "nsh/base";
import { type InputRef, keyboardFrame, mount, Text, View } from "nsh";

/** What the app hears of the keyboard: where it goes, and whether it moves
 * there or is there at once. The second field gives the focus up while the
 * keyboard still rises. */
function App() {
  const heard: string[] = [];
  let focused = "";
  let brief!: InputRef;
  const hear = () => {
    const { height, duration } = keyboardFrame();
    heard.push(`${height > 0 ? "up" : "down"}:${duration > 0 ? "moves" : "jumps"}`);
    if (height > 0 && focused === "brief") setTimeout(() => brief.blur(), 150);
    return heard.slice(1).join(" ");
  };
  return (
    <View style={{ flex: 1, paddingTop: 80, backgroundColor: "#ffffff" }}>
      <Text>{`heard:${hear()}`}</Text>
      <Input testID="field" style={{ height: 44 }} />
      <Input
        testID="brief"
        ref={brief}
        onFocus={() => {
          focused = "brief";
        }}
        style={{ height: 44 }}
      />
    </View>
  );
}

mount(App);
