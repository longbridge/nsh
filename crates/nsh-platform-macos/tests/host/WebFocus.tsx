// A button hands the keyboard to a web view's page (`WebFocus.test.tsx`),
// as an app does once a layer over the page closes.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";
import { Input } from "nsh/base";

const HTML = `<body contenteditable><script>
  addEventListener("keydown", (e) => window.nsh.postMessage(e.key));
</script></body>`;

function App() {
  let web!: WebViewRef;
  const loaded = signal(false);
  const inPage = signal("");
  const field = signal("");
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <View testID="give" onPress={() => web.focus()}>
        <Text>web.focus()</Text>
      </View>
      <Input
        testID="field"
        value={field()}
        onChange={(e) => field.set(e.value)}
        style={{ width: 200, height: 32 }}
      />
      <Text>{`Loaded: ${loaded()}`}</Text>
      <Text>{`Page: [${inPage()}]`}</Text>
      <Text>{`Field: [${field()}]`}</Text>
      <WebView
        ref={web}
        html={HTML}
        onLoad={() => loaded.set(true)}
        onMessage={(e) => inPage.set(inPage() + e.data)}
        style={{ width: 200, height: 120 }}
      />
    </View>
  );
}

mount(App);
