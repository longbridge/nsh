// A page of run.py's per button, with what the app hears of it, in order.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const site = "http://127.0.0.1:8790", untrusted = "https://127.0.0.1:8791";
const pages: Record<string, string> = {
  page: `${site}/page`,
  missing: `${site}/missing`,
  // Its image and frame have the untrusted certificate, the page does not.
  resources: `${site}/resources`,
  untrusted: `${untrusted}/page`,
  redirected: `${site}/redirect-untrusted`,
  // Nothing listens there.
  unreachable: "http://127.0.0.1:8792/page",
  "redirected-unreachable": `${site}/redirect-unreachable`,
  "page-part": `${site}/page#part`,
  "untrusted-part": `${untrusted}/page#part`,
  "redirected-part": `${site}/redirect-untrusted#part`,
  "unreachable-part": "http://127.0.0.1:8792/page#part",
};

const src = signal("");
const said = signal<string[]>([]);
const say = (line: string) => said.set([...said(), line]);
let web: WebViewRef | undefined;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {Object.keys(pages).map((name) => (
        <Text testID={name} onPress={() => (said.set([]), src.set(pages[name]))}>{`Open ${name}`}</Text>
      ))}
      <Text testID="reload" onPress={() => (said.set([]), web?.reload())}>Reload</Text>
    </View>
    {() => src() !== "" && (
      <WebView
        ref={(w) => (web = w)}
        src={src()}
        injectedJavaScript={`nsh.postMessage("injected")`}
        style={{ height: 200 }}
        onLoadStart={() => say("start")}
        onLoad={(e) => say(`load ${e.url}`)}
        onError={(e) => say(`error ${e.message}`)}
        onNavigationStateChange={(e) => !e.loading && say(`idle ${e.url}`)}
        onMessage={(e) => say(e.data)}
      />
    )}
    <Text>{said().join(" | ")}</Text>
  </View>
));
