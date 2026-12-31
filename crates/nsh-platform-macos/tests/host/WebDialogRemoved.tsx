// A web view goes while its page asks `confirm()`, and JS holds on to it
// (`WebDialogRemoved.test.tsx`). `fade` removes it first, with an animation
// that still runs as the page asks.
import { LayoutAnimation, mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const HTML = `<body>page<script>
  const ask = () => window.nsh.postMessage(String(confirm("stay?")));
  addEventListener("message", (e) => (e.data === "ask" ? ask() : setTimeout(ask, 700)));
  window.nsh.postMessage("ready");
</script></body>`;

function App() {
  const heard = signal("");
  const shown = signal(true);
  let web: WebViewRef | undefined;
  const remove = () => {
    web?.postMessage("ask");
    // The page's answer comes after it: the page waits for its sheet.
    setTimeout(() => {
      heard.set(`${heard()} removed`);
      shown.set(false);
    }, 1500);
  };
  const fade = () => {
    web?.postMessage("later");
    setTimeout(() => {
      heard.set(`${heard()} removed`);
      LayoutAnimation.configureNext({ duration: 4000, delete: { type: "linear", property: "opacity" } });
      shown.set(false);
    }, 400);
  };
  return (
    <View style={{ flex: 1, padding: 16, gap: 12, backgroundColor: "white" }}>
      <Text>{() => `heard:${heard()}`}</Text>
      <View testID="remove" onPress={remove}>
        <Text>Remove</Text>
      </View>
      <View testID="fade" onPress={fade}>
        <Text>Fade</Text>
      </View>
      {() =>
        shown() && (
          <WebView
            ref={(r) => (web = r ?? web)}
            html={HTML}
            onMessage={(e) => heard.set(`${heard()} ${e.data}`)}
            style={{ height: 120 }}
          />
        )
      }
    </View>
  );
}

mount(App);
