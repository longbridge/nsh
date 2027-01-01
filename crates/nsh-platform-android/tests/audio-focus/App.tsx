import { AudioPlayer, mount, signal, Text, View } from "nsh";
import tone from "./tone.mp4";

const shown = signal("idle 0 idle 0");
const player = new AudioPlayer(tone, { loop: true });
const next = new AudioPlayer(tone, { loop: true });
player.on("end", () => void next.play());
setInterval(() => shown.set(`${player.state} ${player.currentTime} ${next.state} ${next.currentTime}`), 50);

/** The track ends soon after the app went to the background. */
function finish() {
  setTimeout(() => {
    player.loop = false;
    player.seek(player.duration - 0.5);
  }, 3000);
}

mount(() => (
  <View style={{ flex: 1, paddingTop: 64, gap: 24 }}>
    <Text onPress={() => void player.play()}>Play</Text>
    <Text onPress={() => player.pause()}>Pause</Text>
    <Text onPress={finish}>Finish</Text>
    <Text>{shown()}</Text>
  </View>
));
