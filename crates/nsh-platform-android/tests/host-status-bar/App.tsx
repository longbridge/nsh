import { host, mount, setColorScheme, signal, type StatusBar, Text, View } from "nsh";
import { createNavStack, Dialog, NavPage, NavStack } from "nsh/base";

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
// The `player` page fills the screen, or gives the bars back.
const filling = signal<boolean | undefined>(undefined);
host.on("bars", (bars) => filling.set(bars === "hide"));

const Content = () => <Text testID={page}>{page}</Text>;

mount(() => {
  if (page === "player") {
    const stack = createNavStack([page]);
    return <NavStack state={stack} style={{ flex: 1 }}>{() => <NavPage headerVisible={false} systemBarsHidden={filling()}><Content /></NavPage>}</NavStack>;
  }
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
