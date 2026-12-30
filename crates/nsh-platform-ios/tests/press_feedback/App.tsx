import { Input } from "nsh/base";
import { keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";

/** A box that is taller while it is pressed, so its layouts tell how long its
 * pressed look showed, and how long it stayed once the press was over. */
function Box(props: { id: string; press?: boolean }) {
  const shown = signal("never");
  let since: number | undefined;
  let up = 0;
  const resized = (height: number) => {
    const now = performance.now();
    if (height > 60) since = now;
    else if (since !== undefined) {
      shown.set(`${Math.round(now - since)}:${Math.round(now - up)}`);
      since = undefined;
    }
  };
  return (
    <View
      testID={props.id}
      class="h-12 bg-[#dde6f0] active:h-20 active:bg-[#6688aa]"
      onLayout={({ bounds }) => resized(bounds.size.height)}
      onPressUp={props.press ? () => (up = performance.now()) : undefined}
      onPress={props.press ? () => {} : undefined}
    >
      <Text>{`${props.id}=${shown()}`}</Text>
    </View>
  );
}

function App() {
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{keyboardFrame().height > 0 ? "keyboard:up" : "keyboard:down"}</Text>
      <Input testID="field" class="h-10 bg-[#eeeeee]" />
      <Box id="outside" press />
      <Scroll testID="scroll" class="flex-1">
        <Box id="row" press />
        <Box id="look" />
        <View style={{ height: 2000 }} />
      </Scroll>
    </View>
  );
}

mount(App);
