// A key in a web view's page opens a dialog with a field
// (`WebDialog.test.tsx`), as a page asks the app for a prompt.
import {
  mount,
  signal,
  Text,
  View,
  WebView,
  type ViewRef,
  type WebViewProps,
  type WebViewRef,
} from "nsh";
import { Dialog, Input } from "nsh/base";

const HTML = `<body contenteditable><script>
  addEventListener("keydown", (e) => window.nsh.postMessage(e.key));
</script></body>`;

function App() {
  let plain!: WebViewRef;
  let around!: ViewRef;
  const loaded = signal(0);
  const typed = signal("");
  const keys = signal("");
  const focus = signal("");
  const field = signal("");
  const open = signal(false);
  const page = (name: string, props: WebViewProps = {}) => (
    <WebView
      {...props}
      html={HTML}
      onLoad={() => loaded.set(loaded() + 1)}
      onMessage={(e) => {
        typed.set(`${typed()}${name}:${e.data} `);
        if (e.data === "d") open.set(true);
      }}
      style={{ width: 200, height: 80 }}
    />
  );
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <Text>{`Loaded: ${loaded()}`}</Text>
      <Text>{`Typed: [${typed()}]`}</Text>
      <Text>{`Keys: [${keys()}]`}</Text>
      <Text>{`Focus: [${focus()}]`}</Text>
      <Text>{`Field: [${field()}]`}</Text>
      {/* A stop around the page: a press on it lands on the page. */}
      <View testID="pressable" onPress={() => {}} style={{ width: 200, height: 80 }}>
        {page("pressable")}
      </View>
      <View
        ref={(view) => (around = view)}
        testID="focusable"
        onPress={() => {}}
        // A key the web view itself has bubbles to here; its page's do not.
        onKeyDown={(e) => {
          keys.set(`${keys()}${e.key} `);
          if (e.key === "d") open.set(true);
        }}
        onFocusIn={() => focus.set(`${focus()}+`)}
        onFocusOut={() => focus.set(`${focus()}-`)}
        style={{ width: 200, height: 80 }}
      >
        {page("focusable", { focusable: true })}
      </View>
      {page("plain", { ref: (web) => (plain = web) })}
      <View testID="plain" onPress={() => plain.focus()}>
        <Text>plain.focus()</Text>
      </View>
      <View testID="around" onPress={() => around.focus()}>
        <Text>around.focus()</Text>
      </View>
      <Dialog open={open()} animation="none" onOpenChange={(e) => open.set(e.open)}>
        <View style={{ width: 240, padding: 12, gap: 12 }}>
          <Input
            testID="field"
            value={field()}
            onChange={(e) => field.set(e.value)}
            style={{ height: 32 }}
          />
          <View testID="done" onPress={() => open.set(false)}>
            <Text>Done</Text>
          </View>
        </View>
      </Dialog>
    </View>
  );
}

mount(App);
