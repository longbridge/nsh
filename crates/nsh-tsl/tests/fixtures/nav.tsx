// `nsh/base`'s navigation on ts-lite: a stack of two routes pushed and
// popped (by the app and natively), and a dialog the user closes.
import { mount, signal, Text, View } from "nsh";
import { Button, createNavStack, Dialog, NavPage, NavStack } from "nsh/base";

type Route = "home" | "detail";

const nav = createNavStack<Route>(["home"]);

function App() {
  const changes = signal("none");
  const dismissed = signal(0);
  const open = signal(true);
  return (
    <View style={{ flex: 1 }}>
      <Text>routes {changes()}</Text>
      <Text>dismissed {dismissed()}</Text>
      <NavStack state={nav} style={{ flex: 1 }} onChange={(e) => changes.set(e.routes.join(","))}>
        {(route) =>
          route === "home" ? (
            <NavPage title="Home" header={<Text>Home header</Text>}>
              <Button onPress={() => nav.push("detail")}>
                <Text>Home page</Text>
              </Button>
            </NavPage>
          ) : (
            <NavPage title="Detail" onDismiss={() => dismissed.update((n) => n + 1)}>
              <Button onPress={() => nav.pop()}>
                <Text>Detail page</Text>
              </Button>
            </NavPage>
          )
        }
      </NavStack>
      <Dialog
        open={open()}
        backdropClass="bg-black/50"
        onOpenChange={(e) => open.set(e.open)}
      >
        <Text>Dialog body</Text>
      </Dialog>
    </View>
  );
}

mount(App);
