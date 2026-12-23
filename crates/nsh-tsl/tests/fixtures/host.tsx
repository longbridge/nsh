// `host`: launch parameters, a post, a call the test answers, and events
// (one sent before its listener is added, kept until then).
import { host, mount, signal, Text, View } from "nsh";

const user = typeof host.params.user === "string" ? host.params.user : "guest";

function App() {
  const got = signal("none");
  const late = signal("none");
  const answer = signal("waiting");
  const failed = signal("waiting");
  host.on<{ text: string }>("message", ({ text }) => got.set(text));
  host.on<string>("listen", () => {
    host.on<string>("late", (v) => late.set(v));
  });
  host.call<{ time: string }>("time", { zone: "utc" }).then(
    ({ time }) => answer.set(`time ${time}`),
    (e: Error) => answer.set(`error ${e.message}`),
  );
  host.call("missing").then(
    () => failed.set("answered"),
    (e: Error) => failed.set(`rejected ${e.message}`),
  );
  host.post("ready", { user });
  return (
    <View>
      <Text>{`user ${user} ${host.available()}`}</Text>
      <Text>{`got ${got()}`}</Text>
      <Text>{`late ${late()}`}</Text>
      <Text>{answer()}</Text>
      <Text>{failed()}</Text>
    </View>
  );
}

mount(() => <App />);
