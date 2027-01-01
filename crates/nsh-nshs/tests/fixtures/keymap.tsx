import { keymap, mount, signal, Text, View } from "nsh";

const log = signal<string[]>([]);
const note = (line: string): void => log.set([...log(), line]);
const error = (f: () => void): string => {
  try {
    f();
    return "no error";
  } catch (e) {
    return e instanceof TypeError ? `TypeError: ${e.message}` : `other: ${e}`;
  }
};

note(`label ${keymap.label("mod+k")} ${keymap.label("mod+shift+l")} ${keymap.label("f5")}`);
note(error(() => keymap.label("mod+nope")));
note(error(() => keymap.bind("alt+f4", (): void => {})));
const never: any = { when: "never" };
note(error(() => keymap.bind("mod+j", (): void => {}, never)));

const offK = keymap.bind("mod+k", (e: { keystroke: string }): void => note(`key ${e.keystroke}`));
const shown = signal(true);
keymap.bind(
  {
    "ctrl+1": (e: { keystroke: string }): void => note(`key ${e.keystroke}`),
    Escape: (): void => {
      offK();
      shown.set(false);
      note("escape");
    },
  },
  { when: "always", repeat: true },
);

// The action keymap: a binding, a table (as a value and as JSON text), and
// their handlers.
keymap.bind("mod+shift+r", "app::Rename");
keymap.load([{ bindings: { "mod+]": ["app::Indent", { levels: 2 }] } }]);
keymap.load('[{"bindings":{"mod+[":"app::Outdent"}}]');
note(`for ${JSON.stringify(keymap.keystrokesFor("app::Rename"))} ${JSON.stringify(keymap.keystrokesFor("app::Indent"))}`);
keymap.onAction("app::Rename", (e): void => note(`old rename ${e.keystroke}`));
keymap.onAction("app::Rename", (e): void => note(`action ${e.action} ${e.keystroke} ${e.args === undefined}`));
const offIndent = keymap.onAction("app::Indent", (e): void => {
  note(`action ${e.action} ${e.keystroke} ${e.args.levels}`);
  offIndent();
});

function Child() {
  keymap.bind("f5", (): void => note("f5"), { passThrough: true, overFocused: "pointer" });
  return <Text>child</Text>;
}

mount(() => (
  <View>
    {shown() ? <Child /> : null}
    <Text>{log().join("\n")}</Text>
  </View>
));
