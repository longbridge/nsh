// A case of the API's test suite (docs/dev/compatibility.md):
// `MediaSession` on the headless runtime: `metadata` starts `null` and round-
// trips `{ title, artist?, album? }` and `null`, `playbackState` starts
// `"none"` and round-trips `"playing"`, `"paused"` and `"none"`,
// `setPositionState` accepts valid states and `null`, and `setActionHandler`
// registers and clears all eight transport and seek actions. Invalid states,
// position bounds, actions, handlers and metadata throw a `TypeError`.
import { MediaSession, Text, View, signal } from "nsh";

function describeMeta() {
  const m = MediaSession.metadata;
  if (!m) return "null";
  return [m.title, m.artist ?? "-", m.album ?? "-"].join("/");
}

function App() {
  const initial = `${describeMeta()} ${MediaSession.playbackState}`;
  const state = signal("idle");
  const refused = signal("none");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Initial: ${initial}`}</Text>
      <Text>{`Session: ${state()}`}</Text>
      <Text>{`Refused: ${refused()}`}</Text>
      <View
        testID="session"
        onPress={() => {
          MediaSession.metadata = { title: "Blue Train", artist: "John Coltrane", album: "Blue Train" };
          MediaSession.playbackState = "playing";
          const first = `${describeMeta()} ${MediaSession.playbackState}`;

          MediaSession.metadata = { title: "Naima" };
          MediaSession.playbackState = "paused";
          const second = `${describeMeta()} ${MediaSession.playbackState}`;

          for (const action of [
            "play",
            "pause",
            "stop",
            "nexttrack",
            "previoustrack",
            "seekto",
            "seekbackward",
            "seekforward",
          ] as const) {
            MediaSession.setActionHandler(action, () => {});
            MediaSession.setActionHandler(action, null);
          }

          MediaSession.setPositionState({ duration: 180, playbackRate: 1, position: 42 });
          MediaSession.setPositionState({ duration: 180 });
          MediaSession.setPositionState(null);

          MediaSession.metadata = null;
          MediaSession.playbackState = "none";
          const cleared = `${describeMeta()} ${MediaSession.playbackState}`;
          state.set(`${first} | ${second} | ${cleared}`);

          const errors: string[] = [];
          const bad = (fn: () => void) => {
            try {
              fn();
              errors.push("ok");
            } catch (e) {
              errors.push((e as Error).name);
            }
          };
          bad(() => {
            (MediaSession as unknown as { playbackState: string }).playbackState = "stopped";
          });
          bad(() => {
            (MediaSession as unknown as { setActionHandler(a: string, h: unknown): void }).setActionHandler(
              "skipad",
              () => {},
            );
          });
          bad(() => {
            MediaSession.setPositionState({ duration: 10, position: 20 });
          });
          bad(() => {
            (MediaSession as unknown as { setActionHandler(a: string, h: unknown): void }).setActionHandler(
              "play",
              undefined,
            );
          });
          bad(() => {
            (MediaSession as unknown as { metadata: unknown }).metadata = { artist: "No title" };
          });
          refused.set(errors.join(" "));
        }}
      >
        <Text>Run session</Text>
      </View>
    </View>
  );
}

export default App;
