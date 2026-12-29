// A page that scrolls as one, its note as tall as its text: the note has nothing to scroll, so only the page can keep
// the caret above the software keyboard. "Boxed" gives the note a height of its own, taller than what the keyboard
// leaves of the page, where its text scrolls too. The header, which stays, says whether the caret is in sight, clear
// of the keyboard by the margin a revealed field has (12 dp, less rounding).
import { type InputRef, keyboardFrame, mount, Scroll, signal, Text, View, windowSize } from "nsh";
import { Input } from "nsh/base";

const HEADER = 140;

function App() {
  const draft = signal("");
  const height = signal(0);
  const boxed = signal(false);
  const top = signal(0);
  const caret = signal({ top: 0, bottom: 0 });
  const offset = signal(0);
  let note!: InputRef;
  const fill = () => draft.set(Array.from({ length: 60 }, (_, i) => `line ${i + 1}`).join("\n"));
  const at = (y: number) => HEADER + top() + y - offset();
  const covered = () =>
    at(caret().bottom) + 11 > windowSize().height - keyboardFrame().height || at(caret().top) < HEADER;
  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <View style={{ height: HEADER, paddingTop: 64 }}>
        <Text>{`keyboard:${keyboardFrame().height > 0 ? "up" : "down"} lines:${draft().split("\n").length}`}</Text>
        <Text>{`caret:${covered() ? "covered" : "clear"}`}</Text>
        <View style={{ flexDirection: "row", gap: 16 }}>
          <View
            testID="long"
            onPress={() => {
              fill();
              note.focus();
            }}
          >
            <Text>Long</Text>
          </View>
          <View
            testID="boxed"
            onPress={() => {
              fill();
              boxed.set(true);
              note.setSelection(draft().indexOf("line 25"));
              note.focus();
            }}
          >
            <Text>Boxed</Text>
          </View>
          <View testID="start" onPress={() => note.setSelection(0)}>
            <Text>Start</Text>
          </View>
          <View testID="end" onPress={() => note.setSelection(draft().length)}>
            <Text>End</Text>
          </View>
        </View>
      </View>
      <Scroll testID="page" style={{ flex: 1 }} onScroll={(e) => offset.set(e.offset.y)}>
        <View style={{ height: 80 }} />
        <Input
          ref={(r) => (note = r)}
          testID="note"
          multiline
          value={draft()}
          onChange={({ value }) => draft.set(value)}
          onContentSizeChange={({ size }) => height.set(size.height)}
          onLayout={(e) => top.set(e.bounds.origin.y)}
          onCaretMove={({ bounds }) =>
            caret.set({ top: bounds.origin.y, bottom: bounds.origin.y + bounds.size.height })
          }
          style={{ marginHorizontal: 16, height: boxed() ? 600 : Math.max(height(), 120), fontSize: 17 }}
        />
      </Scroll>
    </View>
  );
}

mount(() => <App />);
