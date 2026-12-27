import { Input } from "nsh/base";
import { type InputRef, keyboardFrame, mount, Scroll, signal, Text, View, windowSize } from "nsh";

const HEADER = 140;

/** A page that scrolls as one, its note as tall as its text (the app feeds
 * the content's height back): the note has nothing to scroll, so only the
 * page can keep the caret above the software keyboard. "Edit in a box" gives
 * the note a height of its own, taller than what the keyboard leaves of the
 * page, where its text scrolls too. "All" selects the text, and "End" puts
 * the caret at its end. The header, which stays, says whether the caret is in
 * sight: from where the note is in the page, how far the page is scrolled and
 * where the caret is in the note. */
function App() {
  const draft = signal("");
  const height = signal(0);
  const boxed = signal(false);
  const top = signal(0);
  const caret = signal(0);
  const offset = signal(0);
  let note!: InputRef;
  const fill = () => draft.set(Array.from({ length: 60 }, (_, i) => `line ${i + 1}`).join("\n"));
  const covered = () =>
    HEADER + top() + caret() - offset() > windowSize().height - keyboardFrame().height;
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
            <Text>Edit a long note</Text>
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
            <Text>Edit in a box</Text>
          </View>
          <View testID="all" onPress={() => note.setSelection(0, draft().length)}>
            <Text>All</Text>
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
          onCaretMove={(e) => caret.set(e.bounds.origin.y + e.bounds.size.height)}
          style={{ marginHorizontal: 16, height: boxed() ? 600 : Math.max(height(), 120), fontSize: 17 }}
        />
      </Scroll>
    </View>
  );
}

mount(App);
