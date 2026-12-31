// A web view that hears nothing until "Listen" is pressed, over a page whose frame keeps trying to post: `onMessage`
// then hears the page shown, without a new load, and not its frame.
import { mount, signal, Text, View, WebView } from "nsh";

const frame = `<script>
const tries = [() => nsh.postMessage("forged"), () => nsh.postMessage("", "forged"), () => __nshBridge.postMessage("forged")];
setInterval(() => {
  for (const forge of tries) { try { forge(); } catch (e) {} }
  parent.postMessage("tried", "*");
}, 50);
</script>`;
const page = `<!doctype html><script>
nsh.postMessage("unheard");
addEventListener("message", () => nsh.postMessage("the page"));
</script><iframe sandbox="allow-scripts" srcdoc='${frame}'></iframe>`;

const shown = signal(false);
const listening = signal(false);
const said = signal<string[]>([]);
const heard = (e: { data: string }) => said.set([...said(), e.data]);

mount(() => (
  <View style={{ flex: 1, paddingTop: 60, gap: 10 }}>
    <Text>{said().length < 10 ? "waiting" : `heard: ${[...new Set(said())].join(", ")}`}</Text>
    <Text>{shown() ? "shown" : "loading"}</Text>
    <Text testID="listen" onPress={() => listening.set(true)}>Listen</Text>
    <WebView
      src={`data:text/html,${encodeURIComponent(page)}`}
      style={{ height: 100 }}
      onLoad={() => shown.set(true)}
      onMessage={listening() ? heard : undefined}
    />
  </View>
));
