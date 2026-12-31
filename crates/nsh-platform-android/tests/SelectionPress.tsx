import { mount, Overlay, signal, Text, View } from "nsh";
import { Button, Input, MenuButton, Slider } from "nsh/base";

function App() {
  const selected = signal("");
  const acted = signal("");
  let field: { focus(): void } | undefined;
  // What the action sees is what counts: the text is still selected as it runs.
  const act = (name: string) => acted.set(`${name}=${selected()}`);
  const box = { height: 36, justifyContent: "center", backgroundColor: "#dddddd" } as const;
  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff", padding: 16, paddingTop: 60, gap: 8 }}>
      {/* The test's long press goes to a view that listens to touches. */}
      <View testID="area" selectable onTouchStart={() => {}} onSelectionChange={({ text }) => selected.set(text)}>
        <Text>Marigold</Text>
      </View>
      <Text>{`Selected: ${selected()}`}</Text>
      <Text>{`Acted: ${acted()}`}</Text>
      <View testID="reply" onPress={() => act("reply")} style={box}><Text>Reply</Text></View>
      <Button testID="button" onPress={() => act("button")} style={box}><Text>Button</Text></Button>
      <Text testID="link" style={{ alignSelf: "flex-start" }}>
        <Text onPress={() => act("link")}>The terms</Text>
      </Text>
      {/* Its middle is 10 points beside the button, which takes a tap there. */}
      <View testID="beside" style={{ width: 140, height: 36, alignItems: "flex-start" }}>
        <View onPress={() => act("beside")} hitSlop={{ right: 20 }} style={{ ...box, width: 60 }}><Text>Slop</Text></View>
      </View>
      <Text testID="hint" style={{ alignSelf: "flex-start" }}>
        <Text onLongPress={() => act("hint")}>Held link</Text>
      </Text>
      <MenuButton testID="system" items={[{ id: "share", label: "Share" }]} onSelect={() => {}}>
        <View style={box}><Text>System menu</Text></View>
      </MenuButton>
      <View testID="compose" onPress={() => { act("compose"); field?.focus(); }} style={box}><Text>Compose</Text></View>
      <View testID="hold" onLongPress={() => act("hold")} style={box}><Text>Hold</Text></View>
      <View testID="blank" style={{ height: 36 }} />
      <View testID="touches" onTouchStart={() => {}} style={box}><Text>Touches</Text></View>
      <Slider testID="slider" value={0.5} onChange={() => {}} style={{ height: 36 }} />
      <Input testID="input" ref={(r) => (field = r)} style={{ height: 40 }} />
      {/* The app's own menu, open while something is selected. */}
      {selected() ? (
        <Overlay style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 120 }}>
          <View testID="menu" onPress={() => act("menu")} style={{ ...box, position: "absolute", left: 40, bottom: 40, width: 200 }}>
            <Text>Select text</Text>
          </View>
        </Overlay>
      ) : null}
    </View>
  );
}

mount(App);
