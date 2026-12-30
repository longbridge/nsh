// Counts the host's messages (`App.test.tsx`).
import { host, mount, signal, Text } from "nsh";

function App() {
  const ticks = signal(0);
  host.on("tick", () => ticks.set(ticks() + 1));
  return <Text>{`Ticks: ${ticks()}`}</Text>;
}

mount(App);
