// A page that does not scroll and whose own scripts are off: the app's still
// run. `WebView.test.tsx` runs it on the desktop host.
import { mount, signal, Text, View, WebView } from "nsh";

const PAGE = `<!doctype html><body><script>nsh.postMessage("the page")</script></body>`;

mount(() => {
  const heard = signal<string[]>([]);
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <WebView
        html={PAGE}
        javaScriptEnabled={false}
        scrollable={false}
        injectedJavaScriptBeforeContentLoaded={`nsh.postMessage("before")`}
        injectedJavaScript={`nsh.postMessage("after, " + getComputedStyle(document.documentElement).overflow)`}
        onMessage={({ data }) => heard.set([...heard(), data])}
        style={{ width: 200, height: 120 }}
      />
      <Text>{`Heard: ${heard().join(", ")}`}</Text>
    </View>
  );
});
