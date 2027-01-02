// A case of the API's test suite (docs/dev/compatibility.md):
// `MediaSession` on the headless runtime: `metadata` starts `null` and round-
// trips `{ title, artist?, album?, artwork? }` and `null`, `playbackState`
// starts `"none"` and round-trips `"playing"`, `"paused"` and `"none"`, and
// `setActionHandler` registers and clears all five transport actions.
// Invalid states, actions, handlers, metadata and artwork entries throw a `TypeError`.
import { MediaSession, Text, View, signal } from "nsh";

function describeMeta() {
  const m = MediaSession.metadata;
  if (!m) return "null";
  const art = m.artwork?.length ? m.artwork.map((a) => a.src).join(",") : "-";
  return [m.title, m.artist ?? "-", m.album ?? "-", art].join("/");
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
          MediaSession.metadata = {
            title: "Blue Train",
            artist: "John Coltrane",
            album: "Blue Train",
            artwork: [{ src: "https://example.com/cover.png", sizes: "512x512", type: "image/png" }],
          };
          MediaSession.playbackState = "playing";
          const first = `${describeMeta()} ${MediaSession.playbackState}`;

          MediaSession.metadata = { title: "Naima", artwork: [] };
          MediaSession.playbackState = "paused";
          const second = `${describeMeta()} ${MediaSession.playbackState}`;

          for (const action of ["play", "pause", "stop", "nexttrack", "previoustrack"] as const) {
            MediaSession.setActionHandler(action, () => {});
            MediaSession.setActionHandler(action, null);
          }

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
              "seekto",
              () => {},
            );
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
          bad(() => {
            (MediaSession as unknown as { metadata: unknown }).metadata = {
              title: "Bad art",
              artwork: [{ src: "" }],
            };
          });
          bad(() => {
            (MediaSession as unknown as { metadata: unknown }).metadata = {
              title: "Missing src",
              artwork: [{}],
            };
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
