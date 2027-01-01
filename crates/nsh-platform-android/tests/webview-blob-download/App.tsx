// A web view whose page downloads files it made itself, as an editor's export does: a `blob:` URL its
// `Content-Security-Policy` does not let it fetch, revoked right after the click. Each file's name, size, source and
// a checksum of its bytes show: two larger than NSH reads at once, together; an empty one; one of a link outside the document, with a path for a name;
// one of a link that gets its URL in its own click handler. The page's own `Blob.prototype.size` is not asked.
import { mount, signal, Text, View, WebView } from "nsh";
import { readFile } from "fs/promises";

const said = signal<string[]>([]);
const sum = (bytes: Uint8Array) => bytes.reduce((total, byte) => (total * 31 + byte) % 65521, 7);

const page = `<!doctype html><html><head>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'">
</head><body><script>
Object.defineProperty(Blob.prototype, "size", { get: () => "x".repeat(1 << 20) });
const bytes = new Uint8Array(1300000);
for (let i = 0; i < bytes.length; i++) bytes[i] = (i * 7) % 251;
function save(parts, name, type, attached) {
  const url = URL.createObjectURL(new Blob(parts, { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  if (attached) document.body.append(link);
  link.click();
  URL.revokeObjectURL(url);
}
addEventListener("load", () => {
  save([bytes], "report.bin", "application/octet-stream", true);
  setTimeout(() => save([bytes], "again.bin", "application/octet-stream", true), 20);
  setTimeout(() => save([], "empty.txt", "text/plain", true), 1000);
  setTimeout(() => save(["hello"], "../../dir/note\u202e.txt", "text/plain", false), 2000);
  setTimeout(() => {
    const link = document.createElement("a");
    link.href = "#";
    link.onclick = () => {
      link.href = URL.createObjectURL(new Blob(["later"], { type: "text/plain" }));
      link.download = "onclick.txt";
      setTimeout(() => URL.revokeObjectURL(link.href));
    };
    document.body.append(link);
    link.click();
  }, 3000);
});
</script></body></html>`;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, gap: 8 }}>
    <View style={{ height: 120 }}>
      <WebView
        html={page}
        style={{ flex: 1 }}
        onDownload={async (e) => {
          if (e.state === "started") return;
          const end = e.state === "finished" ? sum(await readFile(e.path)) : `${e.code} ${e.message}`;
          said.set([...said(), `${e.state} ${e.filename} ${e.bytes ?? "-"} ${e.source} ${end}`]);
        }}
      />
    </View>
    <Text>{said().join(", ")}</Text>
  </View>
));
