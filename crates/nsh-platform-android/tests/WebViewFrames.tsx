// A page whose frame tries every name of the app's bridge, then says so to the page, which posts last: `onMessage`
// hears the page alone (#8282). The page looks for the token that tells them apart, which it must not find.
import { mount, signal, Text, View, WebView } from "nsh";

const frame = `<script>
const tries = [() => nsh.postMessage("forged"), () => __nshBridge.postMessage("forged"), () => __nshBridge.postMessage("", "forged")];
for (const forge of tries) { try { forge(); } catch (e) {} }
parent.postMessage("frame: " + typeof window.nsh, "*");
</script>`;
const page = `<!doctype html><script>
const seen = [String(nsh.postMessage)];
nsh.postMessage("first");
nsh.postMessage(42);
window.__nshBridge = { postMessage: (...a) => seen.push(a) };
window.String = Reflect.apply = (...a) => seen.push(a);
addEventListener("message", (e) => nsh.postMessage(e.data + ", token: " + /[0-9a-f]{8}-/.test(JSON.stringify(seen))));
</script><iframe sandbox="allow-scripts" srcdoc='${frame}'></iframe>`;

const said = signal<string[]>([]);

mount(() => (
  <View style={{ flex: 1, paddingTop: 60, gap: 10 }}>
    <Text>{said().join(", ")}</Text>
    <WebView
      src={`data:text/html,${encodeURIComponent(page)}`}
      style={{ height: 100 }}
      onMessage={(e) => said.set([...said(), e.data])}
    />
  </View>
));
