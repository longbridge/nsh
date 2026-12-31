// A page of run.py's per button, with what the app hears of it.
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";

const site = "http://127.0.0.1:8788";
const pages = [
  "page", "blank", "own-frame", "other-frame", "in-frame", "granted", "sent-on", "sent-on-early",
];
// Its base URL is outside `allowNavigation`, which does not hold for the app's own HTML.
const inline = `<!doctype html><script>addEventListener("message", () => nsh.postMessage("here"))</script>
<form method=post action="${site}/empty"></form><script>setTimeout(() => document.forms[0].submit(), 300)</script>`;

const shown = signal("");
const said = signal<string[]>([]);
const say = (line: string) => said.set([...said(), line]);
let web: WebViewRef | undefined;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40 }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
      {[...pages, "inline"].map((name) => (
        <Text testID={name} onPress={() => shown.set(name)}>{`Open ${name}`}</Text>
      ))}
      <Text testID="press" onPress={() => web?.sendInput({ type: "click", x: 50, y: 50 })}>Press</Text>
      <Text testID="ask" onPress={() => web?.postMessage("?")}>Ask</Text>
    </View>
    {() => shown() && (
      <WebView
        ref={(w) => (web = w)}
        {...(shown() === "inline" ? { html: inline, baseUrl: "http://base.invalid/" } : { src: `${site}/${shown()}` })}
        allowNavigation={["127.0.0.1"]}
        style={{ height: 200 }}
        onMessage={(e) => say(e.data)}
        onLoad={(e) => say(`loaded ${e.url}`)}
        onError={(e) => say(`${e.code ?? e.message} ${e.url}`)}
      />
    )}
    <Text>{said().join(" | ")}</Text>
  </View>
));
