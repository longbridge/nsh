import { mount, signal, View } from "nsh";
import { Input } from "nsh/base";

/** One draft, in an input the app makes again after each `1` or `2` typed in it: `ReplacedInputRegression`. */
const draft = signal("");
const pane = signal(1);
/** The next input gives the focus away as it first gets it, and adds an `f` to the draft each time. */
let leaves = false;

function change(text: string) {
  draft.set(text);
  leaves = text.endsWith("2");
  if (/[12]$/.test(text)) setTimeout(() => pane.set(pane() + 1), 50);
}

function Draft() {
  let input: any;
  let got = false;
  return (
    <Input
      ref={(node) => (input = node)}
      autoFocus
      value={draft()}
      onChange={({ value }) => change(value)}
      onFocus={() => {
        if (!leaves) return;
        draft.set(`${draft()}f`);
        if (!got) input.blur();
        got = true;
      }}
      style={{ height: 40 }}
    />
  );
}

mount(() => (
  <View class="flex-1 bg-white p-4">
    {() => {
      pane();
      return <Draft />;
    }}
  </View>
));
