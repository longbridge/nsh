// A page taller than its web view, which its own script scrolls to its end,
// in a web view that reaches the bottom of the screen and is not scrollable,
// or is.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const page = `<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<body style="margin: 0; height: 2000px"><script>
let last = "";
const say = () => {
  // How far the page is scrolled up.
  const now = String(Math.round(visualViewport.pageTop));
  if (now !== last) nsh.postMessage((last = now));
  requestAnimationFrame(say);
};
say();
addEventListener("message", () => scrollTo(0, 1e6));
</script>`;

const scrollable = signal(false);
const place = signal("");
let web!: WebViewRef;

mount(() => (
  <View style={{ flex: 1, paddingTop: 80 }}>
    <View testID="scrollable" onPress={() => scrollable.set(true)} style={{ height: 32 }}>
      <Text>{scrollable() ? "scrollable" : "held"}</Text>
    </View>
    <View testID="end" onPress={() => web.postMessage("end")} style={{ height: 32 }}>
      <Text>{`up ${place()}`}</Text>
    </View>
    <WebView
      ref={(view: WebViewRef) => (web = view)}
      html={page}
      scrollable={scrollable()}
      style={{ flex: 1 }}
      onMessage={(e) => place.set(e.data)}
    />
  </View>
));
