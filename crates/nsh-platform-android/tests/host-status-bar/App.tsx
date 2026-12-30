import { host, mount, setColorScheme, type StatusBar, Text, View } from "nsh";
import { createNavStack, Dialog, NavPage, NavStack } from "nsh/base";
import { SystemBars } from "nsh/mobile";

/** The apps of `HostStatusBarRegression`: each asks for a status bar of its own, or for none. */
const page = (host.params as { page?: string } | undefined)?.page ?? "none";
const bars: Record<string, StatusBar> = {
  hidden: { foreground: "light", hidden: true },
  light: { foreground: "light", hidden: false },
  dark: { foreground: "dark", hidden: false },
  auto: { foreground: "auto" },
  night: { foreground: "auto" },
};
if (page === "night") setColorScheme("dark");
// The app fills the screen, or gives the bars back.
host.on("bars", (bars) => (bars === "hide" ? SystemBars.hide() : SystemBars.show()));

const Content = () => <Text testID={page}>{page}</Text>;

mount(() => {
  if (page in bars) {
    const stack = createNavStack([page]);
    return <NavStack state={stack} style={{ flex: 1 }}>{() => <NavPage headerVisible={false} statusBar={bars[page]}><Content /></NavPage>}</NavStack>;
  }
  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <Dialog open={page === "dialog"}><Content /></Dialog>
    </View>
  );
});
