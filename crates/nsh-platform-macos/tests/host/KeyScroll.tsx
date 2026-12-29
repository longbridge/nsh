// A page that scrolls down, all of it rows that scroll across, so that one is
// always under the pointer. Three screens of 320 points: 640 to scroll.
import { mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

const rows = [0, 1, 2];

function App() {
  const down = signal(0);
  const across = signal(0);
  return (
    <View style={{ flex: 1 }}>
      <Scroll testID="page" style={{ flex: 1 }} onScroll={(e) => down.set(Math.round(e.offset.y))}>
        {rows.map((row) => (
          <Scroll horizontal style={{ height: 320 }} onScroll={(e) => across.set(Math.round(e.offset.x))}>
            <View style={{ width: 1200 }}>
              <Text>{`Row ${row}`}</Text>
            </View>
          </Scroll>
        ))}
      </Scroll>
      <Text style={{ position: "absolute" }}>{`down ${down()}, across ${across()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main" title="Key scroll">{() => <App />}</Window>);
