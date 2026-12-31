import { keymap, mount, Overlay, signal, Text, View } from "nsh";
import { Input } from "nsh/base";

// A drag under an open popup that listens to `onCancel`. The popup holds
// an editor that takes Escape itself (`captureKeys`) and a text input; the
// app binds Shift+Escape over whatever is focused, and F1 and F2 to focus
// the editor and the input. Each line says how
// often its part heard a key.
mount(() => {
  const drops = signal(0);
  const leaves = signal(0);
  const cancels = signal(0);
  const editor = signal(0);
  const app = signal(0);
  let editorView: { focus(): void } | undefined;
  let input: { focus(): void } | undefined;
  keymap.bind("f1", () => editorView?.focus());
  keymap.bind("f2", () => input?.focus());
  keymap.bind("shift+escape", () => app.set(app() + 1), { when: "always", overFocused: true });
  return (
    <View class="flex-1">
      <View testID="source" dragValue="file" dragPreview={<Text>Moving file</Text>} class="w-[80px] h-[80px]" />
      <View
        testID="target"
        class="w-[80px] h-[80px]"
        onDragLeave={() => leaves.set(leaves() + 1)}
        onDrop={() => drops.set(drops() + 1)}
      />
      <Overlay style={{ top: 200, left: 0, width: 200, height: 100 }} onCancel={() => cancels.set(cancels() + 1)}>
        <View
          testID="editor"
          focusable
          ref={(el) => (editorView = el)}
          captureKeys={["escape"]}
          onKeyDown={(e) => e.key === "Escape" && editor.set(editor() + 1)}
          class="h-[40px]"
        />
        <Input testID="input" ref={(el) => (input = el)} class="h-[40px]" />
      </Overlay>
      <Text>{`drops ${drops()}, leaves ${leaves()}`}</Text>
      <Text>{`popup ${cancels()}, editor ${editor()}, app ${app()}`}</Text>
    </View>
  );
});
