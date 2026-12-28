import { host, mount, signal, Text, View } from "nsh";
import { Input, Sheet } from "nsh/base";

const open = signal(false);
host.on("open", (value) => open.set(value === true));

// In each window: an input, and a text that ends right above the keyboard.
mount(() => (
  <View style={{ flex: 1, backgroundColor: "#ffffff", paddingTop: 80, paddingBottom: "env(keyboard-inset-height)" }}>
    <Input placeholder="page" style={{ height: 44 }} />
    <View style={{ flex: 1 }} />
    <Text style={{ height: 40 }}>page</Text>
    <Sheet open={open()} onOpenChange={() => open.set(false)} popupStyle={{ backgroundColor: "#dddddd" }}>
      <View style={{ paddingBottom: "env(safe-area-inset-bottom)" }}>
        <Input placeholder="sheet" style={{ height: 44 }} />
        <Text style={{ height: 40 }}>sheet</Text>
      </View>
    </Sheet>
  </View>
));
