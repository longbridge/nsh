// A page as tall as its web view, with a field at its bottom, in a web view
// that is not scrollable: as tall as the screen, or ended above the keyboard.
import { keyboardFrame, mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const page = `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<style>html, body { margin: 0; height: 100% } input { position: absolute; bottom: 10px; left: 10px; height: 30px; font-size: 16px }</style>
<input id="field"><script>
let last = "";
const say = () => {
  // How far the page is scrolled up, and how tall it is.
  const now = Math.round(visualViewport.pageTop) + " of " + innerHeight;
  if (now !== last) nsh.postMessage((last = now));
  requestAnimationFrame(say);
};
say();
addEventListener("message", () => document.getElementById("field").focus());
</script>`;

const fits = signal(false);
const place = signal("");
let web!: WebViewRef;

mount(() => (
  <View style={{ flex: 1, paddingTop: 80, paddingBottom: fits() ? "env(keyboard-inset-height)" : 0 }}>
    <View testID="fits" onPress={() => fits.set(true)} style={{ height: 32 }}>
      <Text>{fits() ? "fits" : "full"}</Text>
    </View>
    <View
      testID="field"
      style={{ height: 32 }}
      onPress={() => {
        web.focus();
        web.postMessage("field");
      }}
    >
      <Text>field</Text>
    </View>
    <View testID="blur" onPress={() => web.blur()} style={{ height: 32 }}>
      <Text>{place()}</Text>
    </View>
    <Text>{`keyboard ${Math.round(keyboardFrame().height)}`}</Text>
    <WebView
      ref={(view: WebViewRef) => (web = view)}
      html={page}
      scrollable={false}
      style={{ flex: 1 }}
      onMessage={(e) => place.set(e.data)}
    />
  </View>
));
