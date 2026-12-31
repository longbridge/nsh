import { mount, Text } from "nsh";
import { Application, Tray } from "nsh/desktop";

function App() {
  Tray.set({ tooltip: "before handlers" });
  const listen = () => Tray.set({
    tooltip: "observed",
    onAvailable: () => console.log("tray:up"),
    onUnavailable: () => console.log("tray:down"),
  });
  setTimeout(listen, 300);
  setTimeout(listen, 400);
  setTimeout(listen, 500);
  setTimeout(() => console.log("tray:ready"), 700);
  setTimeout(() => Application.quit(), 12000);
  return <Text>Tray test</Text>;
}
mount(App);
