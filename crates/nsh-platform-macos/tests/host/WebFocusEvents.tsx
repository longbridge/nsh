// Web views whose pages take the keyboard by themselves, as a click into one
// gives it (`WebFocusEvents.test.tsx`): the views around them hear it.
import { mount, signal, Text, View, WebView } from "nsh";
import { Input } from "nsh/base";

const HTML = `<body contenteditable><script>
  addEventListener("keydown", (e) => window.nsh.postMessage(e.key));
</script></body>`;

function App() {
  const log = signal<string[]>([]);
  const note = (what: string) => log.set([...log(), what]);
  const loaded = signal(0);
  const typed = signal("");
  const closed = signal("");
  const page = (name: string) => (
    <View
      class="p-1 opacity-50 focus-within:opacity-100"
      onFocusIn={() => note(`${name}+`)}
      onFocusOut={() => note(`${name}-`)}
    >
      {/* A press on it lands on the page. */}
      <View testID={name} onPress={() => {}} style={{ width: 200, height: 80 }}>
        {closed() === name ? null : (
          <WebView
            html={HTML}
            onLoad={() => loaded.set(loaded() + 1)}
            onMessage={(e) => {
              typed.set(`${typed()}${name}:${e.data} `);
              if (e.data === "x") closed.set(name);
            }}
            style={{ flex: 1 }}
          />
        )}
      </View>
    </View>
  );
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <Input testID="field" style={{ width: 200, height: 32 }} />
      <Text>{`Loaded: ${loaded()}`}</Text>
      <Text>{`Typed: [${typed()}]`}</Text>
      <Text>{`Focus: [${log().join(" ")}]`}</Text>
      {page("one")}
      {page("two")}
    </View>
  );
}

mount(App);
