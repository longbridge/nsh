import { mount, Text, View } from "nsh";

const layers = "-60px 0 #ff0000, -60px 0 #00ff00, 60px 0 2px #0000ff";
const block = { width: 200, lineHeight: 56, fontSize: 36, textAlign: "center" as const, color: "#00000080" };

mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff", paddingTop: 60 }}>
    <View>
      <Text testID="ink" style={{ ...block, textShadowLayers: layers }}>█</Text>
      <View testID="left" style={{ position: "absolute", left: 39, top: 27, width: 2, height: 2 }} />
      <View testID="right" style={{ position: "absolute", left: 159, top: 27, width: 2, height: 2 }} />
    </View>
    <View>
      <Text style={{ ...block, textShadow: layers }}>█</Text>
      <View testID="legacy" style={{ position: "absolute", left: 39, top: 27, width: 2, height: 2 }} />
    </View>
  </View>
));
