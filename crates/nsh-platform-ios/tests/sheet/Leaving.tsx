import { mount, signal, Text, View } from "nsh";
import { AlertDialog, createNavStack, Dialog, NavPage, NavStack } from "nsh/base";

// A green page and red system sheets: a sheet without its content shows the
// system's gray or white.
function App() {
  const shown = signal<"none" | "plain" | "pages">("none");
  const closed = signal(0);
  const taps = signal(0);
  const answer = signal("none");
  const pages = createNavStack<"form">(["form"]);
  const close = () => shown.set("none");
  // The alert is up over the sheet by the time it closes.
  const ask = async () => {
    const asked = AlertDialog.show({ title: "Closed", actions: [{ label: "OK", id: "ok" }] });
    setTimeout(close, 600);
    const { action } = await asked;
    answer.set(action ?? "dismissed");
  };
  const body = () => (
    <View testID="body" style={{ flex: 1, backgroundColor: "#ff0000", paddingTop: 80 }}>
      <Text>Sheet body</Text>
      <View testID="close" onPress={close} style={{ height: 44 }}><Text>Close</Text></View>
      <View testID="ask" onPress={() => void ask()} style={{ height: 44 }}><Text>Ask and close</Text></View>
    </View>
  );
  return (
    <View testID="page" style={{ flex: 1, paddingTop: 80, backgroundColor: "#00ff00" }}>
      <Text>{`closed:${closed()} taps:${taps()} answer:${answer()}`}</Text>
      <View testID="plain" onPress={() => shown.set("plain")} style={{ height: 44 }}><Text>Plain</Text></View>
      <View testID="pages" onPress={() => shown.set("pages")} style={{ height: 44 }}><Text>Pages</Text></View>
      <View testID="under" onPress={() => taps.update((n) => n + 1)} style={{ height: 44 }}><Text>Under</Text></View>
      <Dialog
        open={shown() === "plain"}
        presentation="pageSheet"
        onOpenChange={({ open }) => !open && close()}
        onClose={() => closed.update((n) => n + 1)}
        style={{ flex: 1 }}
      >
        {body()}
      </Dialog>
      <Dialog
        open={shown() === "pages"}
        presentation="pageSheet"
        onOpenChange={({ open }) => !open && close()}
        onClose={() => closed.update((n) => n + 1)}
        style={{ flex: 1 }}
      >
        <NavStack state={pages} style={{ flex: 1 }}>
          {() => <NavPage title="Form" headerShown={false}>{body()}</NavPage>}
        </NavStack>
      </Dialog>
    </View>
  );
}

mount(App);
