import { host, mount, setColorScheme, signal, Text, View } from "nsh";
import { Dialog } from "nsh/base";
import { SystemBars } from "nsh/mobile";

const open = signal("");
host.on("open", (which) => open.set(String(which)));
host.on("dark", () => setColorScheme("dark"));
host.on("fill", () => SystemBars.hide());
// As a player does at the end of a video: the bars back and a dialog, in one handler.
host.on("end", () => {
  SystemBars.show();
  open.set("plain");
});

const Content = () => (
  <View style={{ width: 240, height: 240, backgroundColor: "#ff0000" }}>
    <Text>Dialog</Text>
  </View>
);

mount(() => (
  <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
    <Dialog open={open() === "plain"} onOpenChange={() => open.set("")}>
      <Content />
    </Dialog>
    {/* Its own status bar wins over the host's. */}
    <Dialog open={open() === "shown"} onOpenChange={() => open.set("")} statusBar={{ hidden: false }}>
      <Content />
    </Dialog>
  </View>
));
