// A page that says whether it may take the screen, in a new web view for each
// press (`WebFullScreen.test.tsx`).
import { mount, signal, Text, View, WebView } from "nsh";
import { Button } from "nsh/base";

const HTML = `<p>Page</p><script>
  window.nsh.postMessage(String(document.fullscreenEnabled));
</script>`;

function App() {
  const page = signal(1);
  const said = signal("");
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <Button onPress={() => page.set(page() + 1)} style={{ minHeight: 44 }}>
        <Text>Next page</Text>
      </Button>
      <Text>{said()}</Text>
      {[page()].map((n) => (
        <WebView
          html={HTML}
          onMessage={({ data }) => said.set(`Page ${n}: ${data}`)}
          style={{ width: 200, height: 120 }}
        />
      ))}
    </View>
  );
}

mount(App);
