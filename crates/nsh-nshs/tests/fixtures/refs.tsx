// What the methods of elements' refs send.
import { List, mount, nativeComponent, Scroll, signal, Text, Video, View, WebView } from "nsh";
import { Input } from "nsh/base";
import type { InputRef, ListRef, NativeComponentRef, ScrollRef, VideoRef, ViewRef, WebViewRef } from "nsh";

const Native = nativeComponent<{}>("probe", { props: [] });
const log = signal("");
const say = (line: string): void => log.update((l) => l + line + "\n");
let input: InputRef | undefined;
let scroll: ScrollRef | undefined;
let list: ListRef | undefined;
let web: WebViewRef | undefined;
let video: VideoRef | undefined;
let native: NativeComponentRef | undefined;
let view: ViewRef | undefined;

function run(): void {
  view!.focus();
  view!.blur();
  view!.selectAll();
  view!.clearSelection();
  view!.reveal({ vertical: "center", animated: false });
  view!.animateLayout({ duration: 200 });
  input!.setSelection(2);
  input!.setSelection(1, 3);
  input!.insertText("hi");
  input!.commitComposition();
  scroll!.scrollTo({ y: 40, animated: false });
  scroll!.zoomTo({ scale: 2, x: 10, y: 20 });
  scroll!.scrollToEnd();
  list!.scrollToOffset({ offset: 12 });
  list!.scrollToIndex({ index: 7, viewPosition: 0.5, viewOffset: 3, animated: false });
  web!.reload();
  web!.goBack();
  web!.goForward();
  web!.stopLoading();
  web!.injectJavaScript("1");
  web!.postMessage("m");
  web!.sendInput({ type: "click", x: 1, y: 2 });
  web!.load({ src: "https://example.com", headers: { A: "b" } });
  video!.seek(1.5);
  native!.command("go", { a: [1, null] });
  try {
    web!.load({ src: "https://example.com", headers: { A: "b\nC: d" } });
  } catch (e) {
    say(String(e));
  }
  list!.measureScrollPosition().then((p) => say("position " + JSON.stringify(p)));
  web!.evaluate("2", { timeout: 1000 }).then((r) => say("value " + JSON.stringify(r)));
  web!.evaluate("3", { timeout: -1 }).catch((e: Error) => say(`${e.name}: ${e.message}`));
}

mount(() => (
  <View ref={view} onPress={run}>
    <Text>{log()}</Text>
    <Input ref={input} />
    <Scroll ref={scroll}><Text>a</Text></Scroll>
    <List ref={list} each={[1, 2, 3]}>{(n) => <Text>{n()}</Text>}</List>
    <WebView ref={web} src="https://example.com" />
    <Video ref={video} src="https://example.com/v.mp4" />
    <Native ref={native} />
  </View>
));
