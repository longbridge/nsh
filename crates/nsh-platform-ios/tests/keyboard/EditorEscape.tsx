import { keymap, mount, signal, Text, View } from "nsh";
import { createNavStack, createRichEditor, Dialog, NavPage, NavStack, RichEditor, StarterKit } from "nsh/base";

/** A rich editor in a dialog (Command+K keeps it open), in a dialog over
 * another, on the top page of a stack in a dialog, and in a sheet that
 * leaves what is behind it usable at its medium detent. Command+E focuses
 * the editor in front. Shows what the dialogs heard and what has the focus. */
function App() {
  const log = signal("");
  const note = (what: string) => log.update((l) => `${l} ${what}`);
  const kept = signal(false);
  const single = signal(false);
  const outer = signal(false);
  const inner = signal(false);
  const stacked = signal(false);
  const sheet = signal(false);
  const nav = createNavStack<number>([1]);
  const editors = {
    single: createRichEditor({ extensions: [StarterKit] }),
    inner: createRichEditor({ extensions: [StarterKit] }),
    page: createRichEditor({ extensions: [StarterKit] }),
    sheet: createRichEditor({ extensions: [StarterKit] }),
  };
  type Name = keyof typeof editors;
  const front = signal<Name>("single");
  for (const name of Object.keys(editors) as Name[]) {
    editors[name].on("focus", () => note(`${name}-focus`));
  }
  const show = (name: Name, open: (o: boolean) => void) => {
    front.set(name);
    open(true);
  };
  keymap.bind("mod+1", () => show("single", (o) => single.set(o)));
  keymap.bind("mod+2", () => outer.set(true));
  keymap.bind("mod+3", () => show("inner", (o) => inner.set(o)));
  keymap.bind("mod+4", () => show("page", (o) => stacked.set(o)));
  keymap.bind("mod+5", () => show("sheet", (o) => sheet.set(o)));
  keymap.bind("mod+k", () => kept.set(true));
  keymap.bind("mod+e", () => editors[front()].focus());
  const box = { padding: 24, backgroundColor: "#f4f5f7" };
  const field = { minHeight: 44, backgroundColor: "#ffffff" };
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`log:${log()}`}</Text>
      <Dialog
        open={single()}
        closeOnEscape={!kept()}
        onCancel={() => note("single-cancel")}
        onOpenChange={({ open }) => single.set(open)}
      >
        <View style={box}>
          <Text>single</Text>
          <RichEditor testID="single-editor" editor={editors.single} style={field} />
        </View>
      </Dialog>
      <Dialog open={outer()} onCancel={() => note("outer-cancel")} onOpenChange={({ open }) => outer.set(open)}>
        <View style={box}>
          <Text>outer</Text>
        </View>
      </Dialog>
      <Dialog open={inner()} onCancel={() => note("inner-cancel")} onOpenChange={({ open }) => inner.set(open)}>
        <View style={box}>
          <Text>inner</Text>
          <RichEditor testID="inner-editor" editor={editors.inner} style={field} />
        </View>
      </Dialog>
      <Dialog open={stacked()} onCancel={() => note("stack-cancel")} onOpenChange={({ open }) => stacked.set(open)}>
        <View style={{ height: 420, backgroundColor: "#f4f5f7" }}>
          <Text>{`depth:${nav.routes().length}`}</Text>
          <NavStack state={nav} style={{ flex: 1 }}>
            {(page) => (
              <NavPage title={`Page ${page}`} headerVisible>
                <View style={box}>
                  <View role="button" onPress={() => nav.push(page + 1)} style={{ height: 44 }}>
                    <Text>{`Push from ${page}`}</Text>
                  </View>
                  <If when={page === nav.routes().length && page > 1}>
                    <RichEditor testID="page-editor" editor={editors.page} style={field} />
                  </If>
                </View>
              </NavPage>
            )}
          </NavStack>
        </View>
      </Dialog>
      <Dialog
        open={sheet()}
        presentation="pageSheet"
        detents={["medium", "large"]}
        largestUndimmedDetent="medium"
        onCancel={() => note("sheet-cancel")}
        onOpenChange={({ open }) => sheet.set(open)}
      >
        <View style={box}>
          <Text>sheet</Text>
          <RichEditor testID="sheet-editor" editor={editors.sheet} style={field} />
        </View>
      </Dialog>
    </View>
  );
}

mount(App);
