import { List, type ListRef, mount, type PressEvent, signal, Text, View, type ViewRef } from "nsh";
import { MenuButton } from "nsh/base";
import { Line, Plot, PlotAxis } from "nsh/base/plot";

const items = [{ id: "share", label: "Share" }];

const saved = signal(0);
const read = signal(0);
const rows = Array.from({ length: 500 }, (_, i) => i);
let list!: ListRef;

const opened = signal("nothing");
const held = signal("nowhere");
let holds!: ViewRef;
/** Where a long press was: in the view, and in the page from the view's corner. */
async function hold({ position, pagePosition, clickCount }: PressEvent) {
  const corner = (await holds.measure())!.pagePosition;
  const [x, y] = [pagePosition.x - corner.x, pagePosition.y - corner.y].map(Math.round);
  held.set(`${Math.round(position.x)}, ${Math.round(position.y)}, page ${x}, ${y}, clicks ${clickCount}`);
}
const count = signal(5);
const row = signal<number | null>(null);
const steps = [{ name: "increment" }, { name: "decrement" }];
const step = ({ actionName }: { actionName: string }) => count.set(count() + (actionName === "increment" ? 1 : -1));
const link = (name: string) => <Text onPress={() => opened.set(name)}>{name}</Text>;

/** Menu buttons that need no view of their own, beside each other and a text; texts that change, some of them in a list; links and views in texts; a view that takes long presses; and, at the right, elements that step with texts in them. */
mount(() => (
  <View style={{ flex: 1, padding: 80, gap: 16 }}>
    <MenuButton accessibilityLabel="Sort" items={items}>
      <Text>By name</Text>
    </MenuButton>
    <MenuButton accessibilityLabel="Filter" items={items}>
      <View>
        <Text>Unread only</Text>
      </View>
    </MenuButton>
    <Text>Beside the menus</Text>
    <Text onPress={() => saved.set(saved() + 1)}>Save</Text>
    <Text accessibilityLiveRegion="polite">{`Saved ${saved()}`}</Text>
    <Text>{`Sent ${saved()}`}</Text>
    <Text onPress={() => read.set(read() + 1)}>Read</Text>
    <Text onPress={() => list.scrollToIndex({ index: 300, animated: false })}>Jump</Text>
    <Text onPress={() => list.scrollToIndex({ index: 0, animated: false })}>Back</Text>
    <List ref={list} each={rows} estimatedItemSize={40} accessibilityLabel="Rows" style={{ height: 200 }}>
      {(row) => (
        <View style={{ height: 40 }}>
          <Text accessibilityLiveRegion="polite">{`Row ${row()} read ${read()}`}</Text>
          <View accessibilityLiveRegion="polite">
            <Text>{`In ${row()} read ${read()}`}</Text>
          </View>
        </View>
      )}
    </List>
    <Text>
      Read {link("the terms")} and {link("the policy")} first.
    </Text>
    <Text>See {link("the help")}.</Text>
    <Text>
      Paid <View><Text>{`${saved()} of 3`}</Text></View> times, see <View accessibilityLabel="pinned" style={{ width: 8, height: 8 }} /> {link("the bill")}.
    </Text>
    <Text accessibilityActions={[{ name: "activate" }]} onAccessibilityAction={() => opened.set("both")}>
      Take {link("one")} or {link("two")}.
    </Text>
    <Text>{`Opened ${opened()}`}</Text>
    <View ref={holds} accessibilityLabel="Hold" onLongPress={hold} style={{ width: 120, height: 24 }} />
    <Text>{`Held at ${held()}`}</Text>
    <View style={{ position: "absolute", top: 80, right: 16, width: 140, gap: 24 }}>
      <Plot accessibilityLabel="Counts" data={[{ x: 0, y: 1 }, { x: 1, y: 3 }]} x="x" onHoverChange={({ index }) => row.set(index)} style={{ height: 60, marginLeft: 24 }}>
        <Line y="y" class="stroke-blue-600 stroke-2" />
        <PlotAxis placement="left" tickValues={[1, 3]} format={(v) => `left ${v}`} />
        <PlotAxis placement="bottom" labelPlacement="inside" tickValues={[0, 1]} format={(v) => `bottom ${v}`} />
      </Plot>
      <Text>{`At row ${row() ?? "none"}`}</Text>
      <View accessibilityLiveRegion="polite">
        <View accessible role="adjustable" accessibilityLabel="Total" accessibilityValue={{ text: String(count()) }} accessibilityActions={steps} onAccessibilityAction={step}>
          <Text>{`${count()} in all`}</Text>
        </View>
      </View>
      <View accessible role="adjustable" accessibilityLabel="Quantity" accessibilityValue={{ text: String(count()) }} accessibilityActions={steps} onAccessibilityAction={step}>
        <View style={{ pointerEvents: "none" }}>
          <Text>{`${count()} pieces`}</Text>
        </View>
        <Text accessibilityLiveRegion="polite">{`${count()} to pay`}</Text>
        <View accessibilityLabel="In stock" style={{ width: 8, height: 8 }} />
        <View onPress={() => count.set(0)}>
          <Text>Empty</Text>
        </View>
      </View>
      <View accessible role="adjustable" accessibilityLabel="Weight" accessibilityActions={steps} onAccessibilityAction={step}>
        <Text>{`${count()} without a value`}</Text>
      </View>
      <View accessible role="adjustable" accessibilityLabel={count() > 5 ? "Named later" : undefined} accessibilityValue={{ text: "some" }} accessibilityActions={steps} onAccessibilityAction={step}>
        <Text>So far</Text>
      </View>
    </View>
  </View>
));
