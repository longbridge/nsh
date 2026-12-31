// HTML without a base URL that is longer than WebView2's `NavigateToString`
// takes. `WebView.test.tsx` runs it on the desktop host.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";
import { Button } from "nsh/base";

const PAGE = `<!doctype html><title>Long</title>
<a href="next.html" style="position:absolute;left:0;top:0;width:180px;height:40px">Next</a>
<script src="app.js"></script>
<iframe src="frame.html"></iframe>
<script>
  onload = async () => {
    const script = await fetch("app.js").then(({ status }) => status, () => "no answer");
    const { contentDocument } = document.querySelector("iframe");
    nsh.postMessage("script " + script + ", frame " + (contentDocument ? "blank" : "an error"));
  };
</script>
<!--${"x".repeat(2 << 20)}-->`;

mount(() => {
  let page!: WebViewRef;
  const shown = signal("nothing");
  const beside = signal("nothing");
  const error = signal("none");
  const show = async (where: string) => {
    const { value } = await page.evaluate("document.title");
    shown.set(`${value}, ${where}`);
  };
  return (
    <View style={{ flex: 1, padding: 16, gap: 12 }}>
      <WebView
        ref={page}
        html={PAGE}
        onLoad={({ url }) => show(url)}
        onMessage={({ data }) => beside.set(data)}
        onError={({ message }) => error.set(message)}
        style={{ width: 200, height: 120 }}
      />
      <Text>{`Shown: ${shown()}`}</Text>
      <Text>{`Beside it: ${beside()}`}</Text>
      <Text>{`Error: ${error()}`}</Text>
      <Button
        onPress={() => {
          page.sendInput({ type: "click", x: 20, y: 20 });
          setTimeout(() => show("still"), 500);
        }}
        style={{ minHeight: 44 }}
      >
        <Text>Follow</Text>
      </Button>
    </View>
  );
});
