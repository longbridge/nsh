import { Dialog, Input } from "nsh/base";
import { keyboardFrame, mount, signal, Text, View } from "nsh";

/** Inputs that mount together with the container they arrive in: a
 * page-sheet dialog and a plain view, each holding an `autoFocus` input
 * after a plain one, and a plain view holding only a plain input. */
function App() {
  const sheet = signal(false);
  const inline = signal(false);
  const plain = signal(false);
  const log = signal<string[]>([]);
  const focused = (name: string) => () => log.set([...log(), name]);
  return (
    <View style={{ flex: 1, paddingTop: 64, gap: 8, backgroundColor: "#ffffff" }}>
      <Text>{keyboardFrame().height > 0 ? "keyboard:up" : "keyboard:down"}</Text>
      <Text>{`focus:${log().join(",") || "none"}`}</Text>
      <View testID="showSheet" onPress={() => sheet.set(true)} style={{ height: 40 }}>
        <Text>show sheet</Text>
      </View>
      <View testID="showInline" onPress={() => inline.set(true)} style={{ height: 40 }}>
        <Text>show inline</Text>
      </View>
      <View testID="showPlain" onPress={() => plain.set(true)} style={{ height: 40 }}>
        <Text>show plain</Text>
      </View>
      {sheet() ? (
        <Dialog open presentation="pageSheet" onOpenChange={({ open }) => sheet.set(open)}>
          <View style={{ padding: 20, gap: 12 }}>
            <Input testID="sheetOther" onFocus={focused("sheetOther")} style={{ height: 44 }} />
            <Input testID="sheetField" autoFocus onFocus={focused("sheetField")} style={{ height: 44 }} />
          </View>
        </Dialog>
      ) : null}
      {inline() ? (
        <View style={{ padding: 20, gap: 12 }}>
          <Input testID="inlineOther" onFocus={focused("inlineOther")} style={{ height: 44 }} />
          <Input
            testID="inlineArea"
            multiline
            autoFocus
            onFocus={focused("inlineArea")}
            style={{ height: 88 }}
          />
        </View>
      ) : null}
      {plain() ? (
        <View style={{ padding: 20 }}>
          <Input testID="plainField" onFocus={focused("plainField")} style={{ height: 44 }} />
        </View>
      ) : null}
    </View>
  );
}

mount(App);
