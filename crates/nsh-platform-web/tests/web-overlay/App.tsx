// A menu beside a web view (`App.test.tsx`). The page reports what its
// textarea holds and the Escapes and presses it got.
import { Text, View, WebView, mount, signal } from "nsh";
import type { WebViewRef } from "nsh";
import { Dialog, Input, Menu, MenuItem } from "nsh/base";

const PAGE = `<textarea style="width:90%;height:80px"></textarea><script>
const area = document.querySelector("textarea");
let escapes = 0, downs = 0;
const report = () => window.nsh.postMessage("text=" + area.value + " escapes=" + escapes + " downs=" + downs);
area.addEventListener("input", report);
addEventListener("keydown", (e) => { if (e.key === "Escape") { escapes++; report(); } });
addEventListener("mousedown", () => { downs++; report(); });
// Once the page is drawn: Chrome can drop a press on a frame it has not drawn yet.
requestAnimationFrame(() => requestAnimationFrame(report));
</script>`;

function App() {
  const open = signal(false);
  const closes = signal(0);
  const page = signal("");
  const field = signal("");
  const dialog = signal(false);
  let silent: WebViewRef | undefined;
  return (
    <View style={{ flex: 1, padding: 8, gap: 8 }}>
      <Menu
        trigger={<View role="button"><Text>Actions</Text></View>}
        onOpenChange={(e) => {
          open.set(e.open);
          if (!e.open) closes.set(closes() + 1);
        }}
      >
        <MenuItem><Text>Rename</Text></MenuItem>
        <View role="button" onPress={() => silent?.focus()}><Text>Focus silent page</Text></View>
      </Menu>
      <Text>{`Menu: open=${open()} closes=${closes()}`}</Text>
      <Text>{`Page: ${page()}`}</Text>
      <Input testID="field" value={field()} onChange={(e) => field.set(e.value)} style={{ height: 24, width: 200 }} />
      <Text>{`Field: ${field()}`}</Text>
      {/* Pressable only for a test to press at a point of the page. */}
      <View testID="page" onPress={() => {}} style={{ marginTop: 120 }}>
        <WebView html={PAGE} onMessage={(e) => page.set(e.data)} style={{ height: 150 }} />
      </View>
      {/* A page that runs no scripts reports nothing, as another site's. */}
      <View testID="silent" onPress={() => {}}>
        <WebView ref={(node) => (silent = node)} javaScriptEnabled={false} html="<p>Silent</p>" style={{ height: 60 }} />
      </View>
      <View role="button" onPress={() => dialog.set(true)}><Text>Open dialog</Text></View>
      <Text>{`Dialog: ${dialog()}`}</Text>
      <Dialog open={dialog()} animation="none" onOpenChange={(e) => dialog.set(e.open)}>
        <View role="button" onPress={() => silent?.focus()}><Text>Focus under dialog</Text></View>
      </Dialog>
    </View>
  );
}

mount(App);
