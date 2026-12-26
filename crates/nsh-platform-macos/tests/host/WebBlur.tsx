// A page that has the keyboard asks the app to take it back
// (`WebBlur.test.tsx`).
import { keymap, mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const HTML = `<p>Page</p><script>
  addEventListener("keydown", (e) => window.nsh.postMessage(e.key));
</script>`;

function App() {
  let page!: WebViewRef;
  const loaded = signal(false);
  const inPage = signal("");
  const inApp = signal("");
  keymap.bind("j", () => inApp.set(`${inApp()}j`));
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      {/* A press on it lands on the page. */}
      <View testID="page" onPress={() => {}} style={{ width: 200, height: 120 }}>
        <WebView
          ref={page}
          html={HTML}
          onLoad={() => loaded.set(true)}
          onMessage={(e) => {
            inPage.set(inPage() + e.data);
            if (e.data === "b") page.blur();
          }}
          style={{ flex: 1 }}
        />
      </View>
      <Text>{`Loaded: ${loaded()}`}</Text>
      <Text>{`Page: [${inPage()}]`}</Text>
      <Text>{`App: [${inApp()}]`}</Text>
    </View>
  );
}

mount(App);
