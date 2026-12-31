import { mount, Overlay, signal, Text, View, type ViewRef } from "nsh";
import { Dialog, Input } from "nsh/base";
import { Window } from "nsh/desktop";

// A page with a field under a dialog. The dialog's buttons focus that field,
// mount another one with `autoFocus`, or show an overlay with a field.
function App() {
  const anchor = signal<ViewRef | undefined>(undefined);
  const open = signal(false);
  const late = signal(false);
  const overlay = signal(false);
  const page = signal("");
  const over = signal("");
  let field: { focus(): void } | undefined;
  const Press = (props: { id: string; onPress: () => void }) => (
    <View testID={props.id} onPress={props.onPress} style={{ height: 24 }}>
      <Text>{props.id}</Text>
    </View>
  );
  return (
    <View style={{ flex: 1 }}>
      <Press id="open" onPress={() => open.set(true)} />
      <Input
        ref={(r) => (field = r ?? undefined)}
        value={page()}
        onChange={(e) => page.set(e.value)}
        style={{ width: 200, height: 30 }}
      />
      <If when={late()}>
        <Input
          autoFocus
          value={page()}
          onChange={(e) => page.set(e.value)}
          style={{ width: 200, height: 30 }}
        />
      </If>
      <Text>{`page: ${page()}`}</Text>
      <Dialog open={open()} onOpenChange={(e) => open.set(e.open)}>
        <View style={{ padding: 100, backgroundColor: "#ffffff" }}>
          <Press id="focus" onPress={() => field?.focus()} />
          <Press id="mount" onPress={() => late.set(true)} />
          <Press
            id="focus-close"
            onPress={() => {
              field?.focus();
              open.set(false);
            }}
          />
          <Press
            id="close-focus"
            onPress={() => {
              open.set(false);
              field?.focus();
            }}
          />
          <Press id="overlay" onPress={() => overlay.set(true)} />
          <Text ref={(r) => anchor.set(r)}>{`over: ${over()}`}</Text>
          <If when={overlay()}>
            <Overlay anchor={anchor()} placement="bottom">
              <Input
                autoFocus
                value={over()}
                onChange={(e) => over.set(e.value)}
                style={{ width: 200, height: 30 }}
              />
            </Overlay>
          </If>
        </View>
      </Dialog>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
