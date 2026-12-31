// A case of the API's test suite (docs/dev/compatibility.md): a page or a
// dialog that fills the screen with `systemBarsHidden`. It hides the status
// bar whatever the page's own `statusBar` says (and on iOS and Android the
// navigation bar and the home indicator with it), a dialog over it that does
// not set it keeps them hidden, one that sets `false` shows them, and they
// come back as the page goes. Its script checks each through the status bar.
import { Text, View, signal } from "nsh";
import { Button, Dialog, NavPage, NavStack, createNavStack } from "nsh/base";

const nav = createNavStack<string>(["plain"]);
const dialog = signal(false);
const dialogBars = signal<boolean | undefined>(undefined);

function Control(props: { label: string; onPress: () => void }) {
  return (
    <Button onPress={props.onPress}>
      <Text>{props.label}</Text>
    </Button>
  );
}

function App() {
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <Text>{`Routes: ${nav.routes().join(" > ")}`}</Text>
      <Control label="Push shown" onPress={() => nav.push("shown")} />
      <Control label="Push player" onPress={() => nav.push("player")} />
      <Control label="Pop" onPress={() => nav.pop()} />
      <Control label="Open dialog" onPress={() => dialog.set(true)} />
      <Control label="Show the bars" onPress={() => dialogBars.set(false)} />
      <Control
        label="Close dialog"
        onPress={() => {
          dialog.set(false);
          dialogBars.set(undefined);
        }}
      />
      <NavStack state={nav} style={{ flex: 1 }}>
        {(route) =>
          route === "plain" ? (
            <NavPage title="Plain">
              <Text>Plain page</Text>
            </NavPage>
          ) : route === "shown" ? (
            <NavPage title="Shown" statusBar={{ hidden: false }}>
              <Text>Shown page</Text>
            </NavPage>
          ) : (
            <NavPage title="Player" statusBar={{ hidden: false }} systemBarsHidden>
              <Text>Player page</Text>
            </NavPage>
          )
        }
      </NavStack>
      <Dialog open={dialog()} systemBarsHidden={dialogBars()}>
        <Text>Dialog content</Text>
      </Dialog>
    </View>
  );
}

export default App;
