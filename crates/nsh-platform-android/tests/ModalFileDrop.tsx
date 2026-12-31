import { mount, signal, Text, View } from "nsh";
import { Dialog } from "nsh/base";

// A drop destination in a dialog, over one that fills the page.
const heard = signal("");
const say = (line: string) => {
  console.log(`drop: ${line}`);
  heard.set(`${heard()} ${line}`);
};

mount(() => (
  <View
    style={{ flex: 1 }}
    onFileDragEnter={() => say("page enter")}
    onFileDragLeave={() => say("page leave")}
    onFileDrop={() => say("page drop")}
  >
    <Dialog open={true} style={{ flex: 1, paddingTop: 200, backgroundColor: "#ffffff" }}>
      <View
        testID="target"
        style={{ width: 200, height: 200, backgroundColor: "#8ab4f8" }}
        onFileDragEnter={() => say("enter")}
        onFileDragOver={(e) => say(`over ${Math.round(e.position.x)},${Math.round(e.position.y)}`)}
        onFileDragLeave={() => say("leave")}
        onFileDrop={(e) => say(`drop ${e.uris.length} ${e.mimeTypes[0]}`)}
      />
      <Text>{`heard:${heard()}`}</Text>
    </Dialog>
  </View>
));
