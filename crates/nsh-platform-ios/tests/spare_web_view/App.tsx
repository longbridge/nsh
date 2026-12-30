// Pages of one site, shown one at a time. When one closes, iOS makes a web
// view of its kind ahead for the next (`SpareWeb`). `App.test.tsx` runs it on
// the iOS host.
import { mount, signal, Text, View, WebView } from "nsh";
import { Button } from "nsh/base";

const run = Date.now();

/** Tells the app what the site's storage holds, then leaves `name` there. */
const page = (name: string) => `<p>${name}</p><script>
  const found = localStorage.getItem("name");
  localStorage.setItem("name", "${name} ${run}");
  window.nsh.postMessage(found === "Kept ${run}" ? "Kept" : found ? "another" : "nothing");
</script>`;

function App() {
  const shown = signal<string | null>(null);
  const found = signal("");
  const open = (name: string) => {
    found.set("");
    shown.set(name);
  };
  return (
    <View style={{ flex: 1, paddingTop: 80, paddingHorizontal: 24, gap: 12 }}>
      {["Kept", "Private"].map((name) => (
        <Button onPress={() => open(name)} style={{ minHeight: 44 }}>
          <Text>{name}</Text>
        </Button>
      ))}
      <Button onPress={() => shown.set(null)} style={{ minHeight: 44 }}>
        <Text>Close</Text>
      </Button>
      {shown() && (
        <WebView
          html={page(shown()!)}
          baseUrl="https://example.com/"
          incognito={shown() === "Private"}
          onMessage={({ data }) => found.set(data)}
          style={{ height: 160 }}
        />
      )}
      {found() !== "" && <Text>{`${shown()} found ${found()}`}</Text>}
    </View>
  );
}

mount(App);
