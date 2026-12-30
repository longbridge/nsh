import { host, mount, setColorScheme, signal, Text, View } from "nsh";
import { createNavStack, Dialog, NavPage, NavStack } from "nsh/base";

const open = signal("");
// The page fills the screen (`systemBarsHidden`); not set until it does.
const filling = signal<boolean | undefined>(undefined);
host.on("open", (which) => open.set(String(which)));
host.on("dark", () => setColorScheme("dark"));
host.on("fill", () => filling.set(true));
// As a player does at the end of a video: the bars back and a dialog, in one handler.
host.on("end", () => {
  filling.set(false);
  open.set("plain");
});
const stack = createNavStack(["page"]);

const Content = () => (
  <View style={{ width: 240, height: 240, backgroundColor: "#ff0000" }}>
    <Text>Dialog</Text>
  </View>
);

mount(() => (
  <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
    <NavStack state={stack} style={{ flex: 1 }}>
      {() => (
        <NavPage headerVisible={false} systemBarsHidden={filling()}>
          <View style={{ flex: 1, backgroundColor: "#ffffff" }} />
        </NavPage>
      )}
    </NavStack>
    <Dialog open={open() === "plain"} onOpenChange={() => open.set("")}>
      <Content />
    </Dialog>
    {/* Its own status bar wins over the host's. */}
    <Dialog open={open() === "shown"} onOpenChange={() => open.set("")} statusBar={{ hidden: false }}>
      <Content />
    </Dialog>
  </View>
));
