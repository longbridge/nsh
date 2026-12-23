import { Input } from "nsh/base";
import { mount, signal, Text, View } from "nsh";

const O = { outlineWidth: 5, outlineColor: "#9333ea", outlineOffset: 3 } as const;
const blueChild = { position: "absolute", left: -30, top: -30, width: 160, height: 120, backgroundColor: "#0044ff" } as const;

function App() {
  const presses = signal(0), blurs = signal(0);
  return (
    <View testID="root" style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, backgroundColor: "#ffffff" }}>
      <View testID="sq" style={{ position: "absolute", left: 40, top: 40, width: 100, height: 60, overflow: "hidden", backgroundColor: "#ffffff", ...O }}>
        <View style={blueChild} />
      </View>
      <View testID="rnd" style={{ position: "absolute", left: 40, top: 150, width: 100, height: 60, borderRadius: 20, overflow: "hidden", backgroundColor: "#ffffff", ...O }}>
        <View style={blueChild} />
      </View>
      <View testID="sh" style={{ position: "absolute", left: 40, top: 260, width: 100, height: 60, borderRadius: 20, overflow: "hidden", backgroundColor: "#ffffff", boxShadow: "0 4px 12px rgba(0,0,0,0.4)", ...O }} />
      <View testID="foc" focusWithinStyle={O} style={{ position: "absolute", left: 40, top: 380, width: 240, height: 84, borderRadius: 16, overflow: "hidden", backgroundColor: "#ffffff" }}>
        <Input testID="field" style={{ width: 200, height: 40, margin: 12, backgroundColor: "#eeeeee", fontSize: 16 }} onBlur={() => blurs.set(blurs() + 1)} />
      </View>
      <View testID="act" activeStyle={O} onPress={() => presses.set(presses() + 1)} style={{ position: "absolute", left: 40, top: 530, width: 160, height: 60, borderRadius: 16, overflow: "hidden", backgroundColor: "#ffffff" }} />
      <Text style={{ position: "absolute", left: 40, top: 660 }}>{`presses:${presses()}`}</Text>
      <Text style={{ position: "absolute", left: 40, top: 700 }}>{`blurs:${blurs()}`}</Text>
    </View>
  );
}

mount(App);
