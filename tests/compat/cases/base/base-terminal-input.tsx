// Input reported before terminal encoding and keyboard ownership on a
// screen that becomes read-only.
import { Text, View, signal } from "nsh";
import { Terminal, type TerminalRef } from "nsh/base";

export default function BaseTerminalInput() {
  let term: TerminalRef | undefined;
  const input = signal("");
  const data = signal("");
  const state = signal("Idle");
  const readOnly = signal(false);
  return (
    <View style={{ flex: 1, paddingTop: 20, gap: 4 }}>
      <Terminal
        ref={(ref) => (term = ref)}
        accessibilityLabel="Remote"
        readOnly={readOnly()}
        structuredInput
        palette={{ foreground: "#dddddd", background: "#111111" }}
        onFocus={() => state.set("Editing")}
        onBlur={() => state.set("Released")}
        onInput={(e) => {
          if (e.kind === "text") input.set(input() + e.text);
          if (e.kind === "key") input.set(input() + ":" + e.key);
        }}
        onData={({ data: bytes }) => data.set(data() + bytes)}
        style={{ height: 120 }}
      />
      <Text>{() => `Keyboard ${state()}`}</Text>
      <Text>{() => `Actions [${input()}] Bytes [${data()}]`}</Text>
      <View testID="term-focus" onPress={() => term?.focus()} style={{ height: 24 }} />
      <View testID="term-blur" onPress={() => term?.blur()} style={{ height: 24 }} />
      <View
        testID="term-lock"
        onPress={() => {
          readOnly.set(true);
          term?.write("Read-only output");
          term?.refresh();
        }}
        style={{ height: 24 }}
      />
    </View>
  );
}
