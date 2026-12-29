// Web views no pixel of which shows, in half-transparent boxes: HWUI draws such a box through a layer. A counter keeps
// the box drawing.
import { mount, signal, Text, View, WebView } from "nsh";

const page = "<!doctype html><body style='margin: 0; background: #0000ff'>page</body>";
const at = signal<"" | "empty" | "outside" | "beside">("");
const loaded = signal(false);
const ticks = signal(0);
const load = (where: "empty" | "outside" | "beside") => {
  at.set(where);
  setInterval(() => ticks.set(ticks() + 1), 16);
};

mount(() => (
  <View testID="root" style={{ flex: 1, paddingTop: 80, gap: 20 }}>
    {(["empty", "outside", "beside"] as const).map((where) => (
      <Text testID={where} onPress={() => load(where)}>{where}</Text>
    ))}
    {at() !== "" && (
      <View style={{ width: 200, height: 200, opacity: 0.5, backgroundColor: "#00ff00" }}>
        <Text>{`ticks ${ticks()}`}</Text>
        <WebView
          html={page}
          onLoad={() => loaded.set(true)}
          style={
            at() === "empty"
              ? { width: 200, height: 0 }
              : { position: "absolute", left: 0, top: at() === "outside" ? 2000 : 100, width: 200, height: 100 }
          }
        />
      </View>
    )}
    {loaded() && ticks() > 120 && <Text>drawn</Text>}
  </View>
));
