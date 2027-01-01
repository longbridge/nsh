// Popovers on a page and in a dialog, in a window of the app's own (`BackOverlay.test.tsx`).
import { mount, signal, Text, View } from "nsh";
import { createNavStack, Dialog, NavPage, NavStack, Popover } from "nsh/base";

function Over(props: { name: string }) {
  return (
    <Popover trigger={<Text style={{ height: 32 }}>{`Open ${props.name} popover`}</Text>}>
      <Text style={{ height: 32 }}>{`In ${props.name} popover`}</Text>
    </Popover>
  );
}

function App() {
  const nav = createNavStack<{ name: "home" | "page" }>([{ name: "home" }]);
  const dialog = signal(false);
  return (
    <NavStack state={nav} style={{ flex: 1 }}>
      {(route) =>
        route.name === "home" ? (
          <NavPage>
            <Text onPress={() => nav.push({ name: "page" })}>Open page</Text>
          </NavPage>
        ) : (
          <NavPage animation="none">
            <Over name="page" />
            <Text style={{ height: 32 }} onPress={() => dialog.set(true)}>
              Open dialog
            </Text>
            <Dialog open={dialog()} animation="none" onOpenChange={({ open }) => dialog.set(open)}>
              <View style={{ width: 240, height: 160, padding: 12, backgroundColor: "white" }}>
                <Over name="dialog" />
              </View>
            </Dialog>
          </NavPage>
        )
      }
    </NavStack>
  );
}

mount(App);
