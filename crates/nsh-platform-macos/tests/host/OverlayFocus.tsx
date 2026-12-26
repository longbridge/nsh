// An input in the page and two in an anchored overlay, which the macOS host
// shows in a panel of its own, with what gained (`+`) and lost (`-`) the focus
// written above them. `OverlayFocus.test.tsx` runs it on the macOS host.
import { mount, Overlay, signal, Text, View, type ViewRef } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";

function App() {
  const anchor = signal<ViewRef | undefined>(undefined);
  const moves = signal("");
  const field = (id: string, multiline = false) => (
    <Input
      testID={id}
      multiline={multiline}
      style={{ width: 200, height: 40, backgroundColor: "white" }}
      onFocus={() => moves.set(`${moves()} +${id}`)}
      onBlur={() => moves.set(`${moves()} -${id}`)}
    />
  );
  return (
    <View style={{ flex: 1, padding: 16, gap: 8, backgroundColor: "#dddddd" }}>
      <Text>{`Focus:${moves()}`}</Text>
      {field("page")}
      <View testID="anchor" ref={(ref) => anchor.set(ref)} style={{ width: 200, height: 24 }} onPress={() => {}}>
        <Text>Anchor</Text>
      </View>
      <If when={anchor()}>
        <Overlay
          anchor={anchor()}
          placement="bottom"
          align="start"
          offset={8}
          style={{ padding: 8, gap: 8, backgroundColor: "#eeeeee" }}
        >
          {field("line")}
          {field("area", true)}
        </Overlay>
      </If>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
