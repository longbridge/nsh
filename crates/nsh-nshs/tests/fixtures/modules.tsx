// Module functions of a UI set: one run in the call (`TextView.parse`), one
// the core runs and answers (`AlertDialog.show`), one that throws.
import { mount, signal, Text, View } from "nsh";
import { AlertDialog, TextView } from "nsh/base";

const doc = TextView.parse("# Title\n\nSome *text*.");

function App() {
  const shown = signal("waiting");
  const refused = signal("waiting");
  AlertDialog.show({ title: "Delete?", actions: [{ id: "ok", label: "OK" }] }).then(
    (r) => shown.set(`action ${r.action}`),
    (e: Error) => shown.set(`error ${e.message}`),
  );
  AlertDialog.show({ title: "None", actions: [] }).then(
    () => refused.set("shown"),
    (e: Error) => refused.set(`${e.name}`),
  );
  return (
    <View>
      <Text>{`blocks ${doc.blocks.length} ${TextView.plainText(doc)}`}</Text>
      <Text>{shown()}</Text>
      <Text>{refused()}</Text>
    </View>
  );
}

mount(() => <App />);
