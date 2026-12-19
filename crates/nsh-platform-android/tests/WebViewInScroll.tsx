// Web views with `scrollable={false}` inside a vertical `Scroll`: a drag the page leaves unused scrolls the `Scroll`,
// a drag the page uses (an inner scrollable element, a handler that cancels the moves) stays with the page.
import { mount, Scroll, signal, Text, View, WebView } from "nsh";

const head = `<!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1"></head>
<body style="margin:0;font:16px sans-serif">`;
const rows = (n: number) => Array.from({ length: n }, (_, i) => `<p style="height:40px;margin:0">Row ${i}</p>`).join("");
const ready = (name: string) => `<script>addEventListener("load", () => window.nsh.postMessage("${name} ready"));`;

const pages = {
  // Sized to the web view, as a page whose height the app takes from the document.
  plain: `${head}${rows(3)}${ready("plain")}</script></body></html>`,
  // Taller than the web view: its viewport would scroll if it could.
  tall: `${head}${rows(40)}${ready("tall")}</script></body></html>`,
  // A scroll area in the page's content (one that fills the whole web view is the viewport to Chromium).
  inner: `${head}<p style="height:20px;margin:0">Above</p>
<div id="box" style="height:110px;overflow:auto;background:#ffe">${rows(40)}</div>${ready("inner")}
const box = document.getElementById("box");
box.addEventListener("scroll", () => { if (box.scrollTop > 50) window.nsh.postMessage("inner scrolled"); });
</script></body></html>`,
  handled: `${head}${rows(3)}${ready("handled")}
let moves = 0;
addEventListener("touchmove", (e) => { e.preventDefault(); moves++; }, { passive: false });
addEventListener("touchend", () => window.nsh.postMessage("handled " + (moves > 5 ? "moved" : "still")));
</script></body></html>`,
};

function App() {
  const offset = signal(0);
  const names = ["plain", "tall", "inner", "handled", "nested"] as const;
  const said = Object.fromEntries(names.map((name) => [name, signal(`${name} loading`)]));
  const hear = (data: string) => said[data.split(" ")[0]]?.set(data);
  const page = (name: keyof typeof pages) => (
    <View testID={name} style={{ height: 150, backgroundColor: "#fafafa" }}>
      <WebView html={pages[name]} scrollable={false} style={{ flex: 1 }} onMessage={(e) => hear(e.data)} />
    </View>
  );
  return (
    <View style={{ flex: 1, paddingTop: 40, backgroundColor: "#ffffff" }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <Text>{`offset ${offset() > 50 ? "moved" : "still"}`}</Text>
        {names.map((name) => <Text>{said[name]()}</Text>)}
      </View>
      <Scroll style={{ flex: 1 }} onScroll={(e) => offset.set(e.offset.y)}>
        {page("plain")}
        {page("tall")}
        {page("inner")}
        {page("handled")}
        <Scroll horizontal scrollable={false} style={{ height: 150 }}>
          <View testID="nested" style={{ width: 360, height: 150 }}>
            <WebView html={pages.plain.replace('"plain ready"', '"nested ready"')} scrollable={false} style={{ flex: 1 }}
              onMessage={(e) => hear(e.data)} />
          </View>
        </Scroll>
        <View style={{ height: 2000, backgroundColor: "#eeeeee" }} />
      </Scroll>
    </View>
  );
}

mount(App);
