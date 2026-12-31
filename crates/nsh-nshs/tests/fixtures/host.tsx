// `host`: launch parameters and events (one sent before its listener is
// added, kept until then; one whose first listener throws).
import { host, mount, signal, Text, View } from "nsh";

const user = typeof host.params.user === "string" ? host.params.user : "guest";

function App() {
  const got = signal("none");
  const again = signal("none");
  const late = signal("none");
  host.on<{ text: string }>("message", ({ text }) => got.set(text));
  host.on("message", () => {
    throw new Error("a listener's own");
  });
  host.on<{ text: string }>("message", ({ text }) => again.set(text));
  host.on<string>("listen", () => {
    host.on<string>("late", (v) => late.set(v));
  });
  return (
    <View>
      <Text>{`user ${user} ${host.available()}`}</Text>
      <Text>{`got ${got()}`}</Text>
      <Text>{`again ${again()}`}</Text>
      <Text>{`late ${late()}`}</Text>
    </View>
  );
}

mount(() => <App />);
