// A web view whose page says which keys it hears.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const page = `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<body style="margin: 0"><div id="keys" tabindex="0">page</div><script>
let heard = "";
const say = () => nsh.postMessage((document.hasFocus() ? "focused:" : "page:") + heard);
addEventListener("focus", say);
addEventListener("blur", say);
addEventListener("keydown", (e) => { heard += e.key; say(); }, true);
addEventListener("message", () => { document.getElementById("keys").focus(); say(); });
say();
</script>`;

const mode = signal("on");
const message = signal("");
let web!: WebViewRef;

const button = (id: string, press: () => void) => (
  <View testID={id} onPress={press} style={{ height: 32 }}>
    <Text>{id}</Text>
  </View>
);

mount(() => (
  <View style={{ flex: 1, paddingTop: 80 }}>
    {button("focus", () => {
      web.postMessage("focus");
      web.focus();
    })}
    {button("blur", () => web.blur())}
    {["on", "unfocusable", "disabled", "region"].map((name) => button(name, () => mode.set(name)))}
    <Text>{`${mode()} ${message()}`}</Text>
    <View disabled={mode() === "region"}>
      <WebView
        ref={(view: WebViewRef) => (web = view)}
        html={page}
        focusable={mode() === "unfocusable" ? false : undefined}
        disabled={mode() === "disabled"}
        style={{ height: 120 }}
        onMessage={(e) => message.set(e.data)}
      />
    </View>
  </View>
));
