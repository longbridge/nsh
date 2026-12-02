import { AudioPlayer, mount, signal, Text, View } from "nsh";

function App() {
  const heard = signal("");
  const player = new AudioPlayer("https://example.com/radio.mp3");
  player.on("metadata", ({ title, artist }) => heard.update(s => `${s}${title ?? "none"}/${artist ?? "none"};`));
  const stop = player.on("metadata", () => heard.set("unexpected listener"));
  stop();
  player.on("error", ({ message }) => heard.set(message));
  return (
    <View>
      <Text>{heard()}</Text>
      <View onPress={() => void player.play()}><Text>Play</Text></View>
    </View>
  );
}

mount(App);
