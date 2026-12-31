import { List, mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

// Rows of stops laid out right to left in a left-to-right app, each stop
// logging the focus it takes: a plain row, a scroll view, a list of its own,
// and two lists that place their cells from the left all the same (one of
// several columns, one that scrolls with the view around it), each cell with
// two stops from the right.
function App() {
  const log = signal("focus");
  const stop = (name: string) => (
    <View focusable onFocus={() => log.set(`${log()} ${name}`)} style={{ width: 60, height: 30 }}>
      <Text>{name}</Text>
    </View>
  );
  const cell = (name: string) => (
    <View style={{ flexDirection: "row", width: 140 }}>
      {stop(`${name}a`)}
      {stop(`${name}b`)}
    </View>
  );
  return (
    <View style={{ flex: 1, padding: 20, gap: 8 }}>
      <Text>{log()}</Text>
      {stop("first")}
      <View style={{ direction: "rtl", gap: 8 }}>
        <View style={{ flexDirection: "row" }}>{["P1", "P2", "P3"].map(stop)}</View>
        <Scroll horizontal style={{ height: 30 }}>
          {["R1", "R2", "R3"].map(stop)}
        </Scroll>
        <List horizontal each={["M1", "M2", "M3"]} estimatedItemSize={60} style={{ height: 30 }}>
          {(name) => stop(name())}
        </List>
        <List each={["G1", "G2", "G3", "G4"]} numColumns={2} estimatedItemSize={30} style={{ height: 60 }}>
          {(name) => cell(name())}
        </List>
        <Scroll horizontal style={{ height: 30 }}>
          <List viewport="parent" horizontal each={["H1", "H2"]} estimatedItemSize={140} style={{ height: 30 }}>
            {(name) => cell(name())}
          </List>
        </Scroll>
      </View>
      {stop("last")}
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
