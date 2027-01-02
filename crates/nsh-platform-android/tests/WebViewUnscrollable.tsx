// Pages the user cannot scroll: each says how large it is, and after a drag over it whether the drag scrolled it.
import { mount, signal, Text, View, WebView } from "nsh";

const PAGES = {
  plain: "",
  "body scrolls": "html, body { height: 100% } body { overflow-x: hidden }",
  "both scroll": "html, body { height: 100%; overflow: auto }",
  "html scrolls": "html { overflow-y: scroll }",
  "own sheets": "",
};

const page = (name: string, style: string) => `<!doctype html>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>body { margin: 0 } ${style}</style>
<div style="width: 800px; height: 900px"></div>
<script>
const { documentElement: root, body } = document;
// This one replaces the style sheets that scripts have given the document.
if (${name === "own sheets"}) addEventListener("load", () => { document.adoptedStyleSheets = []; });
addEventListener("load", () => nsh.postMessage(root.scrollWidth + " × " + root.scrollHeight));
addEventListener("touchend", () => setTimeout(() =>
  nsh.postMessage(root.scrollTop || body.scrollTop ? "scrolled" : "stayed"), 500));
</script>`;

mount(() => {
  const told = signal<Record<string, string>>({});
  return (
    <View style={{ flex: 1, paddingTop: 40, gap: 4 }}>
      {Object.entries(PAGES).map(([name, style]) => (
        <>
          <View testID={name} style={{ width: 200, height: 80 }}>
            <WebView
              html={page(name, style)}
              scrollable={false}
              onMessage={({ data }) => told.set({ ...told(), [name]: data })}
              style={{ flex: 1 }}
            />
          </View>
          <Text>{`${name}: ${told()[name] ?? "…"}`}</Text>
        </>
      ))}
    </View>
  );
});
