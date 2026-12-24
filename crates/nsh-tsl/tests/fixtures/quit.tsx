// `Application.on`: the quit request shows in the texts and stops
// listening; the quit listener's promise keeps the engine waiting.
import { mount, signal, Text, View } from "nsh";
import { Application } from "nsh/desktop";

const asked = signal(0);
const reopened = signal(0);

let stop: () => void = () => {};
stop = Application.on("quitRequest", () => {
  asked.set(asked() + 1);
  if (asked() === 2) stop();
});
Application.on("reopen", () => reopened.set(reopened() + 1));

Application.on("quit", () => new Promise<void>((resolve) => setTimeout(resolve, 50)));

function App() {
  return (
    <View>
      <Text>{`asked ${asked()}`}</Text>
      <Text>{`reopened ${reopened()}`}</Text>
    </View>
  );
}

mount(() => <App />);
