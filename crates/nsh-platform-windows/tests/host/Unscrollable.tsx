// Pages the user cannot scroll, whose scripts say how large they are.
// `WebView.test.tsx` runs them on the desktop host.
import { mount, signal, Text, View, WebView } from "nsh";

const PAGES = {
  plain: "",
  "body scrolls": "html, body { height: 100% } body { overflow: auto }",
  "both scroll": "html, body { height: 100%; overflow: auto }",
  "html scrolls": "html { overflow-y: scroll }",
};
const tell = `
  const { scrollWidth, scrollHeight } = document.documentElement;
  nsh.postMessage(scrollWidth + " × " + scrollHeight);
`;

mount(() => {
  const told = signal<Record<string, string>>({});
  return (
    <View style={{ flex: 1, padding: 16, gap: 4 }}>
      {Object.entries(PAGES).map(([name, style]) => (
        <>
          <WebView
            html={`<!doctype html><style>body { margin: 0 } ${style}</style><div style="width: 800px; height: 900px"></div>`}
            scrollable={false}
            injectedJavaScript={tell}
            onMessage={({ data }) => told.set({ ...told(), [name]: data })}
            style={{ width: 200, height: 80 }}
          />
          <Text>{`${name}, ${told()[name] ?? "…"}`}</Text>
        </>
      ))}
    </View>
  );
});
