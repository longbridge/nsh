// A page asks with `alert()` and `confirm()` as its web view
// stays, reloads, goes, or the app asks something itself.
// `WebDialogs.test.tsx` runs it:
// `nsh test crates/nsh-platform-ios/tests/web_dialogs --target ios`.
import { LayoutAnimation, mount, signal, Text, View, WebView, type WebViewRef } from "nsh";
import { AlertDialog, Dialog } from "nsh/base";

const HTML = `<body>page<script>
  const say = (m) => window.nsh.postMessage(String(m));
  const cases = {
    alert() { alert("stop"); say("closed"); },
    confirm() { say(confirm("sure?")); },
    prompt() { say(prompt("name?", "Ann")); },
    both() { say("both"); say(confirm("sure?")); },
    later() { say("later"); setTimeout(cases.confirm, 700); },
    on() { for (let i = 0; i < 40; i++) confirm("again"); say("done"); },
    frame() {
      const f = document.createElement("iframe");
      f.sandbox = "allow-scripts allow-modals";
      f.src = "data:text/html,<body onload=\\"parent.postMessage(confirm(1), '*')\\">";
      onmessage = (e) => say("frame " + e.data);
      document.body.append(f);
    },
  };
  addEventListener("message", (e) => cases[e.data]?.());
  say("ready");
</script></body>`;

function App() {
  const heard = signal<string[]>([]);
  const shown = signal(true);
  const sheet = signal(false);
  const inSheet = signal(false);
  const added = signal(false);
  let web: WebViewRef | undefined;
  const say = (what: string) => heard.set([...heard(), what]);
  // The alert covers the app: what is to happen under it is set off before.
  // "still" comes before the page's answer, as the page waits.
  const during = (f: () => void) => () => {
    web?.postMessage("confirm");
    setTimeout(() => {
      say("still");
      f();
    }, 1500);
  };
  const button = (label: string, onPress: () => void) => (
    <View role="button" onPress={onPress} style={{ height: 40, justifyContent: "center" }}>
      <Text>{label}</Text>
    </View>
  );
  const ask = async () => {
    const answer = await AlertDialog.show({ title: "App asks", actions: [{ id: "yes", label: "Yes" }] });
    say(`app ${answer?.action}`);
  };
  const page = () => (
    <WebView
      // Kept when the web view goes, which then lives on out of the tree.
      ref={(r) => (web = r ?? web)}
      html={HTML}
      baseUrl="https://page.invalid/"
      onMessage={(e) => {
        say(String(e.data));
        // As the page's alert comes up.
        if (e.data === "both") void ask();
      }}
      style={{ height: 120 }}
    />
  );
  return (
    <View style={{ flex: 1, paddingTop: 80, paddingHorizontal: 24 }}>
      {/* Under the alert's buttons on an iPhone: the system's alert is not in the tree, so the test presses these. */}
      <View testID="under-cancel" onPress={() => say("missed")} style={{ position: "absolute", left: "20%", width: "24%", top: "50%", marginTop: 30, height: 40 }} />
      <View testID="under-ok" onPress={() => say("missed")} style={{ position: "absolute", right: "20%", width: "24%", top: "50%", marginTop: 30, height: 40 }} />
      {/* The same for a prompt, which the keyboard moves up. */}
      <View testID="prompt-cancel" onPress={() => say("missed")} style={{ position: "absolute", left: "20%", width: "24%", top: "42.6%", marginTop: -15, height: 30 }} />
      <View testID="prompt-ok" onPress={() => say("missed")} style={{ position: "absolute", right: "20%", width: "24%", top: "42.6%", marginTop: -15, height: 30 }} />
      <Text>{() => `heard: ${heard().join(" ")}`}</Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 16 }}>
        {["alert", "confirm", "prompt", "both", "frame", "on"].map((name) => button(name, () => web?.postMessage(name)))}
        {button("reload", during(() => web?.reload()))}
        {button("remove", during(() => shown.set(false)))}
        {button("show again", () => shown.set(true))}
        {button("reload, ask", during(() => {
          web?.reload();
          void ask();
        }))}
        {button("remove, ask", during(() => {
          shown.set(false);
          void ask();
        }))}
        {button("remove slowly", () => {
          web?.postMessage("later");
          setTimeout(() => {
            LayoutAnimation.configureNext({ duration: 4000, delete: { type: "linear", property: "opacity" } });
            shown.set(false);
          }, 400);
        })}
        {button("app over", during(() => void ask()))}
        {button("in sheet", () => {
          inSheet.set(true);
          sheet.set(true);
        })}
        {button("under sheet", () => {
          web?.postMessage("confirm");
          sheet.set(true);
        })}
      </View>
      {() => added() && <View><Text>added</Text></View>}
      {() => (shown() ? !inSheet() && page() : <Text>removed</Text>)}
      <Dialog open={sheet()} presentation="pageSheet" onOpenChange={(e) => sheet.set(e.open)}>
        <Text>A sheet</Text>
        {() => inSheet() && page()}
        {button("confirm in sheet", during(() => added.set(true)))}
        {() => added() && <View><Text>added in the sheet</Text></View>}
        <Text>{() => `sheet heard: ${heard().join(" ")}`}</Text>
      </Dialog>
    </View>
  );
}

mount(App);
