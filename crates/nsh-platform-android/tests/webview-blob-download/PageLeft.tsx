// A web view that shows another page as soon as the first one's download starts: the first page's file, too large to
// be read by then, fails; the next page's own file, of the same name, is written.
import { mount, signal, Text, View, WebView } from "nsh";
import { readFile } from "fs/promises";

const said = signal<string[]>([]);

const page = (parts: string) => `<!doctype html><html><body><script>
addEventListener("load", () => {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob(${parts}));
  link.download = "export.txt";
  link.click();
});
</script></body></html>`;

const html = signal(page("Array(100).fill('x'.repeat(1 << 20))"));

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, gap: 8 }}>
    <View style={{ height: 120 }}>
      <WebView
        html={html()}
        style={{ flex: 1 }}
        onDownload={async (e) => {
          if (e.state === "started") return html.set(page("['after']"));
          const end = e.state === "finished" ? (await readFile(e.path)).length : e.message;
          said.set([...said(), `${e.state} ${e.bytes ?? "-"} ${end}`]);
        }}
      />
    </View>
    <Text>{said().join(", ")}</Text>
  </View>
));
