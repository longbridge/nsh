// A web view whose page paints nothing for its first seconds, in a page of another color.
import { mount, signal, Text, View, WebView } from "nsh";

const page = `<!doctype html><body style="background: #0000ff"><script>
const start = Date.now();
while (Date.now() - start < 6000);
</script>`;
const loading = signal(false);

mount(() => (
  <View testID="root" style={{ flex: 1, paddingTop: 80, gap: 20, backgroundColor: "#00ff00" }}>
    <View testID="above" style={{ height: 40 }} />
    {loading() && <WebView testID="web" src={`data:text/html,${encodeURIComponent(page)}`} style={{ height: 120 }} />}
    <View testID="below" style={{ height: 40 }} />
    <Text testID="load" onPress={() => loading.set(true)}>{loading() ? "loading" : "Load"}</Text>
  </View>
));
