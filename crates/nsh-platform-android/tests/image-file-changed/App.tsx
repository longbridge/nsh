import fs from "fs/promises";
import process from "process";
import { Image, mount, signal, Text, View } from "nsh";

// Two pictures of 16 × 16 pixels, of one color each.
const pictures = {
  red: "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAFklEQVR42mP4z8BAEmIY1TCqYfhqAACQ+f8B8u7oVwAAAABJRU5ErkJggg==",
  blue: "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAFUlEQVR42mNgYPhPIhrVMKph2GoAAJLb/wHQPqPSAAAAAElFTkSuQmCC",
};
const file = `${process.dataDir}/image-file-changed.png`;
const written = signal("");
const write = async (color: keyof typeof pictures) => {
  await fs.writeFile(file, Uint8Array.from(atob(pictures[color]), (c) => c.charCodeAt(0)));
  written.set(color);
};
write("red").catch((e) => written.set(String(e)));

/** A picture in a file that the app writes again while the view is gone, as a new avatar is. */
function App() {
  const shown = signal(false);
  const loads = signal(0);
  return (
    <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff", paddingTop: 80, gap: 20 }}>
      <Text>{`loads=${loads()} file=${written()}`}</Text>
      <View testID="show" onPress={() => shown.set(!shown())} style={{ height: 40, backgroundColor: "#dddddd" }} />
      <View testID="red" onPress={() => write("red")} style={{ height: 40, backgroundColor: "#dddddd" }} />
      <View testID="blue" onPress={() => write("blue")} style={{ height: 40, backgroundColor: "#dddddd" }} />
      <View testID="picture" style={{ width: 100, height: 100 }}>
        {shown() ? <Image src={file} fadeDuration={0} onLoad={() => loads.set(loads() + 1)} style={{ width: 100, height: 100 }} /> : null}
      </View>
    </View>
  );
}

mount(() => <App />);
