import { mount, Text, View } from "nsh";
import { Input } from "nsh/base";

// An input, and a text that ends right above the keyboard.
mount(() => (
  <View style={{ flex: 1, backgroundColor: "#ffffff", paddingTop: 80, paddingBottom: "env(keyboard-inset-height)" }}>
    <Input placeholder="page" style={{ height: 44 }} />
    <View style={{ flex: 1 }} />
    <Text style={{ height: 40 }}>page</Text>
  </View>
));
