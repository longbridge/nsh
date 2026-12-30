// The app asks while a page's `confirm()` shows (`WebDialogOver.test.tsx`).
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";
import { AlertDialog } from "nsh/base";

const HTML = `<body>page<script>
  addEventListener("message", () => window.nsh.postMessage(String(confirm("sure?"))));
  window.nsh.postMessage("ready");
</script></body>`;

function App() {
  const heard = signal("");
  let web: WebViewRef | undefined;
  const say = (what: string) => heard.set(`${heard()} ${what}`);
  const ask = async () => {
    const answer = await AlertDialog.show({ title: "App asks", actions: [{ id: "ok", label: "OK" }] });
    say(`app ${answer?.action}`);
  };
  return (
    <View style={{ flex: 1, padding: 16, gap: 12, backgroundColor: "white" }}>
      <Text>{() => `heard:${heard()}`}</Text>
      <View
        testID="over"
        onPress={() => {
          web?.postMessage("ask");
          setTimeout(ask, 1000);
        }}
      >
        <Text>Over</Text>
      </View>
      <WebView ref={(r) => (web = r)} html={HTML} onMessage={(e) => say(String(e.data))} style={{ height: 120 }} />
    </View>
  );
}

mount(App);
