// Buttons that hand the keyboard to web views' pages and take it back
// (`App.test.tsx`). Each page puts its caret in its textarea as it gets the
// keyboard (a browser lets it no sooner) and reports what the textarea holds.
import { Text, View, WebView, mount, signal } from "nsh";
import type { WebViewRef } from "nsh";
import { Input } from "nsh/base";

const PAGE = `<textarea>xy</textarea><script>
const area = document.querySelector("textarea");
area.setSelectionRange(1, 1);
addEventListener("focus", () => area.focus());
area.addEventListener("input", () => window.nsh.postMessage(area.value));
window.nsh.postMessage(area.value);
</script>`;

function App() {
  let page: WebViewRef | undefined;
  let kept: WebViewRef | undefined;
  let off: WebViewRef | undefined;
  const held = signal("");
  const other = signal("");
  const field = signal("");
  const opened = signal("");
  const showing = signal(false);
  const source = signal(PAGE);
  let late: WebViewRef | undefined;
  const button = (label: string, press: () => void) => (
    <View role="button" onPress={press}>
      <Text>{label}</Text>
    </View>
  );
  return (
    <View style={{ flex: 1, padding: 8, gap: 8 }}>
      {button("Focus page", () => page?.focus())}
      {button("Blur page", () => page?.blur())}
      {button("Focus kept out", () => kept?.focus())}
      {button("Focus disabled", () => off?.focus())}
      {button("Open page", () => showing.set(true))}
      {button("Change page", () => source.set(PAGE.replace("xy", "uv")))}
      {button("Change page twice", () => {
        source.set(PAGE.replace("xy", "mn"));
        setTimeout(() => source.set(PAGE.replace("xy", "op")), 2);
      })}
      {button("Reload page", () => late?.reload())}
      {button("Change and focus page", () => {
        source.set(PAGE.replace("xy", "st"));
        late?.focus();
      })}
      <Input testID="field" value={field()} onChange={(e) => field.set(e.value)} style={{ height: 24, width: 200 }} />
      <Text>{`Field: ${field()}`}</Text>
      <Text>{`Page: ${held()}`}</Text>
      <Text>{`Others: ${other()}`}</Text>
      <Text>{`Opened: ${opened()}`}</Text>
      {showing() ? (
        <WebView
          ref={(node) => {
            late = node;
            node?.focus();
          }}
          html={source()}
          onMessage={(e) => opened.set(e.data)}
          style={{ height: 80 }}
        />
      ) : null}
      <WebView ref={(node) => (page = node)} html={PAGE} onMessage={(e) => held.set(e.data)} style={{ height: 80 }} />
      <WebView ref={(node) => (kept = node)} focusable={false} html={PAGE} onMessage={(e) => other.set(e.data)} style={{ height: 80 }} />
      <View disabled>
        <WebView ref={(node) => (off = node)} html={PAGE} onMessage={(e) => other.set(e.data)} style={{ height: 80 }} />
      </View>
    </View>
  );
}

mount(App);
