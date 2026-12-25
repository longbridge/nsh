import { Image, mount, Scroll, signal, Text, View } from "nsh";
import small from "./fit-asset.png";

const inner = signal("#ff0000");
const moved = signal(false);
const faded = signal(false);
const image = signal(false);
const more = signal(false);
const shadow = signal("#ff00ff");
const list = signal(true);

const cards = ["#00ffff", "#ffff00", "#0000ff"];

/** Cards scrolling under a blurred bar, and buttons that change what is in the first one. */
mount(() => (
  <View testID="root" style={{ flex: 1, backgroundColor: "#ffffff" }}>
    {() => list() ? (
      <Scroll testID="page" style={{ position: "absolute", left: 0, right: 0, top: 0, height: 400 }}>
        <View style={{ paddingTop: 100 }}>
          <View style={{ height: 200, backgroundColor: "#00ff00", overflow: "hidden" }}>
            <View style={{ flex: 1 }}>
              <View style={{ flex: 1, backgroundColor: inner(), opacity: faded() ? 0 : 1, transform: [{ translateX: moved() ? 1000 : 0 }] }}>
                <Text>card</Text>
              </View>
            </View>
            {() => more() ? <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, backgroundColor: "#808080" }} /> : null}
            {() => image() ? <Image src={small} resizeMode="stretch" style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }} /> : null}
          </View>
          {cards.map((color) => (
            <View style={{ height: 200, backgroundColor: color }}><View style={{ height: 20 }} /></View>
          ))}
          <View style={{ height: 600 }} />
        </View>
      </Scroll>
    ) : null}
    <View testID="bar" style={{ position: "absolute", left: 0, right: 0, top: 150, height: 100, backdropFilter: "blur(4px)", pointerEvents: "none" }} />
    <View style={{ position: "absolute", left: 150, top: 480, width: 60, height: 40, backgroundColor: "#ffffff", boxShadow: `0 0 0 60px ${shadow()}` }}>
      <View style={{ width: 10, height: 10 }} />
    </View>
    <View testID="edge" style={{ position: "absolute", left: 100, top: 480, width: 40, height: 40, backdropFilter: "blur(2px)" }} />
    <View style={{ position: "absolute", left: 0, right: 0, bottom: 40, flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
      {([
        ["blue", () => inner.set("#0000ff")], ["red", () => inner.set("#ff0000")], ["move", () => moved.set(!moved())],
        ["fade", () => faded.set(!faded())], ["add", () => more.set(!more())], ["image", () => image.set(!image())],
        ["shadow", () => shadow.set("#008000")], ["list", () => list.set(!list())],
      ] as [string, () => void][]).map(([id, press]) => (
        <View testID={id} onPress={press} style={{ width: 64, height: 40, backgroundColor: "#eeeeee" }}><Text>{id}</Text></View>
      ))}
    </View>
  </View>
));
