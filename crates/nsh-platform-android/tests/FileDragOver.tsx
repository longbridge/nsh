import { mount, signal, Text, View } from "nsh";

// A drop destination inside a moved view: what it hears of a drag of files.
const lines = signal<string[]>([]);
const say = (line: string) => lines.set([...lines(), line]);
const at = (p: { x: number; y: number }) => `${Math.round(p.x)},${Math.round(p.y)}`;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, paddingLeft: 20 }}>
    <View style={{ width: 200, height: 100, transform: [{ translateX: 30 }] }}>
      <View
        testID="target"
        style={{ width: 200, height: 100, backgroundColor: "#8ab4f8" }}
        onFileDragEnter={() => say("enter")}
        onFileDragOver={(e) => say(`over ${at(e.position)} page ${at(e.pagePosition)} keys ${e.modifiers.control}`)}
        onFileDrop={(e) => say(`drop page ${e.pagePosition ? at(e.pagePosition) : "none"}`)}
        onFileDragLeave={() => say("leave")}
      />
    </View>
    <Text testID="heard">{lines().join("; ")}</Text>
  </View>
));
