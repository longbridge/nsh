// A page whose frame tries every name of the app's bridge, then says so to the page, which posts last: `onMessage`
// hears the page alone (#8282). The page looks for the token that tells them apart, which it must not find, also when it
// opens its document again, which runs the bridge's script again in the same window.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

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
addEventListener("message", (e) => {
  document.open(); document.write("<html></html>"); document.close();
  nsh.postMessage(e.data + ", token: " + /[0-9a-f]{8}-/.test(JSON.stringify(seen)));
});
</script><iframe sandbox="allow-scripts" srcdoc='${frame}'></iframe>`;

const next = `<!doctype html><script>nsh.postMessage("next page")</script>`;

const said = signal<string[]>([]);
const shown = signal(page);
let web: WebViewRef | null = null;

mount(() => (
  <View style={{ flex: 1, paddingTop: 60, gap: 10 }}>
    <Text>{said().join(", ")}</Text>
    <Text testID="next" onPress={() => shown.set(next)}>Next page</Text>
    <Text testID="reload" onPress={() => web?.reload()}>Reload</Text>
    <WebView
      ref={(view) => { web = view; }}
      src={`data:text/html,${encodeURIComponent(shown())}`}
      style={{ height: 100 }}
      onMessage={(e) => said.set([...said(), e.data])}
    />
  </View>
));
