// Green page with the fill component between two 80-point spacers; a rounded, clipped component sits over the top strip.
import { mount, nativeComponent, signal, Text, View } from "nsh";

const Fill = nativeComponent<{}>("nsh/test-fill", { props: [] });
const overflow = signal(false);

mount(() => (
  <View testID="root" style={{ flex: 1, paddingTop: 80, backgroundColor: "#00ff00" }}>
    <View testID="above" style={{ height: 80 }} />
    <Fill testID="fill" style={overflow() ? { height: 80, overflow: "visible" } : { height: 80 }} />
    <View testID="below" style={{ height: 80 }} />
    <Fill
      testID="rounded"
      style={{ position: "absolute", left: 40, top: 0, width: 120, height: 64, borderRadius: 32, overflow: "hidden" }}
    />
    <Text testID="overflow" onPress={() => overflow.set(!overflow())}>{overflow() ? "overflow=1" : "overflow=0"}</Text>
  </View>
));
