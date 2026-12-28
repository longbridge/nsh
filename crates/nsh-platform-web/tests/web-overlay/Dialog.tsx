// A dialog that holds a web view, over a page that sends the player's own
// messages (`Dialog.test.tsx`).
import { Text, View, WebView, keymap, mount, signal } from "nsh";
import { Dialog } from "nsh/base";

const PAGE = `<textarea style="width:90%;height:60px"></textarea><script>
const area = document.querySelector("textarea");
area.addEventListener("input", () => window.nsh.postMessage(area.value));
window.nsh.postMessage("ready");
</script>`;

const FORGING = `<script>
const text = String;
String = (data) => typeof data === "object" ? data : text(data);
let sent = 0;
setInterval(() => {
  window.nsh.postMessage({ escape: true });
  window.nsh.postMessage({ press: [1, 1] });
  window.nsh.postMessage("forged " + ++sent);
}, 400);
</script>`;

function App() {
  const open = signal(false);
  const asked = signal(0);
  const page = signal("");
  const under = signal("");
  const forging = signal(false);
  keymap.bind("escape", () => asked.set(asked() + 1), { when: "always" });
  return (
    <View style={{ flex: 1, padding: 8, gap: 8 }}>
      <Text>{`Dialog: open=${open()} asked=${asked()}`}</Text>
      <Text>{`Page: ${page()}`}</Text>
      <Text>{`Under: ${under()}`}</Text>
      <View role="button" onPress={() => open.set(true)}><Text>Open form</Text></View>
      <View role="button" onPress={() => forging.set(true)}><Text>Forge</Text></View>
      {forging() ? <WebView html={FORGING} onMessage={(e) => under.set(e.data)} style={{ height: 40 }} /> : null}
      <Dialog open={open()} animation="none" onOpenChange={(e) => open.set(e.open)}>
        <View testID="page" onPress={() => {}} style={{ width: 240, padding: 12 }}>
          <WebView html={PAGE} onMessage={(e) => page.set(e.data)} style={{ height: 100 }} />
        </View>
      </Dialog>
    </View>
  );
}

mount(App);
