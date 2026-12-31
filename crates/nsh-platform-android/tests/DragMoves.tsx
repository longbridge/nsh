import { mount, signal, Text, View } from "nsh";
import { Input } from "nsh/base";

// Views that change places among their siblings during a touch or with the focus: a card raised above the others while
// it is dragged, a row that goes to its new place under the finger, a box that goes to another parent, and a row with
// the focus in it.
function App() {
  const raised = signal(false);
  const order = signal(["a", "b", "c", "d"]);
  const last = signal("none");
  const lit = signal(false);
  const ended = signal("no");
  const blurs = signal(0);
  const end = (name: string, e: { translation: { x: number; y: number } }) =>
    last.set(`${name} ${Math.round(e.translation.x)} ${Math.round(e.translation.y)}`);
  return (
    <View class="flex-1 pt-20">
      <View class="h-24">
        <View
          testID="card"
          class="h-20 bg-sky-200"
          style={{ zIndex: raised() ? 1 : 0 }}
          onPanStart={() => raised.set(true)}
          onPanEnd={(e) => {
            raised.set(false);
            end("card", e);
          }}
        />
        <View class="h-4 bg-slate-200" />
      </View>
      {/* Has no Android view until its color, then the box in it goes from the page's view into its own. */}
      <View style={{ backgroundColor: lit() ? "#fecdd3" : undefined }}>
        <View
          testID="rehomed"
          class="h-12 bg-rose-200"
          onPanStart={() => setTimeout(() => lit.set(true), 100)}
          onPanEnd={(e) => {
            ended.set(Math.abs(e.translation.x) < 2 && e.translation.y > 0 ? "where it was" : JSON.stringify(e.translation));
          }}
        />
      </View>
      <Each of={order()} key={(name) => name}>
        {(name) => (
          <View
            testID={`row-${name()}`}
            class="h-16 bg-amber-100"
            onPanStart={() => order.set(["b", "c", "d", "a"])}
            onPanEnd={(e) => end(name(), e)}
          />
        )}
      </Each>
      <Each of={order()} key={(name) => name}>
        {(name) => <Input testID={`field-${name()}`} class="h-12" onBlur={() => blurs.update((n) => n + 1)} />}
      </Each>
      <View testID="turn" class="h-12 bg-lime-200" onPress={() => order.set([...order()].reverse())} />
      <Text>{`last: ${last()}`}</Text>
      <Text>{`ended: ${ended()}`}</Text>
      <Text>{`order: ${order().join("")}`}</Text>
      <Text>{`blurs: ${blurs()}`}</Text>
    </View>
  );
}

mount(App);
