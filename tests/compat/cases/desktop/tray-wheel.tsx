// A case of the API's test suite (docs/dev/compatibility.md): the app's tray
// icon (`Tray.set`) with an `onWheel`, whose notches the platforms report
// where the system does not send wheel messages to the icon itself (the
// notification area forwards clicks only), and the click still works beside
// it.
import { Text, cleanup, signal } from "nsh";
import { Tray } from "nsh/desktop";

function App() {
  const wheels = signal<string[]>([]);
  const clicks = signal(0);
  Tray.set({
    tooltip: "API Desktop",
    onClick: () => clicks.set(clicks() + 1),
    onWheel: ({ delta }) => wheels.set([...wheels(), String(delta)]),
  });
  cleanup(() => Tray.set(null));
  return (
    <Text>{`Tray wheels: ${wheels().join(", ") || "none"}  clicks: ${clicks()}`}</Text>
  );
}

export default App;
