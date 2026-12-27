import { mount, signal, Text, View } from "nsh";
import { Maps } from "app/native";

const counts = Maps.countItems({
  b: ["x", "y"],
  a: ["z"],
  "10": ["p"],
  "2": ["q"],
});
const countsText = `${Object.keys(counts).join(",")}|a=${counts.a},b=${counts.b}`;

const encoded = Maps.encodeGroups({
  hello: ["a", "b"],
  empty: [],
});
const bytesText = `${encoded.hello instanceof Uint8Array}:${Array.from(encoded.hello).join(",")}:${encoded.empty.length}`;

const selected = signal("");
function checkView() {
  let entries = 0;
  const entered = () => { entries++; };
  const bytes = new Uint8Array([9, 97, 44, 98, 8]);
  const exact = Maps.shortGroup(bytes.subarray(1, 4), entered);
  try {
    Maps.shortGroup(bytes.subarray(1), entered);
    selected.set("unexpected-ok");
  } catch (e) {
    const beforeRecovery = entries;
    const recovered = Maps.shortGroup(encoded.hello.subarray(1), entered);
    selected.set(`${Array.from(exact).join(",")}:${String(e).includes("limit")}:${beforeRecovery}:${Array.from(recovered).join(",")}:${entries}`);
  }
}

const errorText = signal("");

function triggerError() {
  try {
    // @ts-expect-error runtime check for invalid map value element
    Maps.countItems({ bad: [123] });
    errorText.set("unexpected-ok");
  } catch (e) {
    errorText.set(String(e));
  }
}

mount(() => (
  <View class="flex-1 items-center justify-center gap-4">
    <Text>Counts {countsText}</Text>
    <Text>Bytes {bytesText}</Text>
    <View testID="check-view" class="px-4 py-2" onPress={checkView}>
      <Text>Check view</Text>
    </View>
    <Text>Selected {selected()}</Text>
    <View testID="check-error" class="px-4 py-2" onPress={triggerError}>
      <Text>Check error</Text>
    </View>
    <Text>{errorText()}</Text>
  </View>
));
