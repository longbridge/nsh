import { List, Text, View, batch, mount, signal } from "nsh";
import type { ListRef, ReadonlyListSource } from "nsh";

interface Item {
  id: number;
  name: string;
}

const make = (n: number, from: number = 0): Item[] => {
  const out: Item[] = [];
  for (let i = 0; i < n; i++) out.push({ id: from + i, name: `item ${from + i}` });
  return out;
};

const items = signal<Item[]>(make(100));
const note = signal("");
const log: string[] = [];
let rendered = 0;
let node: ListRef | undefined;

/** An immutable snapshot whose rows are counted as they are read. */
class Snapshot implements ReadonlyListSource<string> {
  readonly length: number;
  reads: number = 0;
  constructor(length: number) {
    this.length = length;
  }
  at(index: number): string {
    this.reads++;
    return `line ${index}`;
  }
  spliceFrom(previous: readonly string[] | ReadonlyListSource<string>): readonly [number, number, number] | undefined {
    return [previous.length, 0, this.length - previous.length];
  }
}
const lines = signal<Snapshot>(new Snapshot(1000000));

function Header() {
  return <Text>header {items().length}</Text>;
}

const steps: { [name: string]: () => void } = {
  moveUp: () => items.set([items()[5], ...items().filter((_, i) => i !== 5)]),
  rebuild: () => items.set(items().map((i) => ({ id: i.id, name: i.name + "!" }))),
  dropFirst: () => items.set(items().slice(1)),
  clear: () => items.set([]),
  fill: () => items.set(make(3, 200)),
  grow: () => lines.set(new Snapshot(1000010)),
  jump: () => node?.scrollToIndex({ index: 40, animated: false }),
  report: () => {
    note.set([`rendered ${rendered}`, `reads ${lines().reads}`, ...log].join("; "));
    log.length = 0;
  },
};

mount(() => (
  <View>
    <List
      each={items()}
      testID="items"
      keyExtractor={(i: Item) => String(i.id)}
      header={Header}
      footer={<If when={items().length > 50}><Text>many</Text></If>}
      empty={<Text>nothing</Text>}
      separator={<View testID="line" />}
      initialScrollIndex={3}
      estimatedItemSize={20}
      viewabilityConfig={{ itemVisibleThreshold: 0.5 }}
      onViewableItemsChange={(e) =>
        log.push(
          `view ${e.viewableItems.map((t) => t.key).join()} changed ${e.changed.map((t) => (t.isViewable ? "+" : "-") + t.key).join()}`,
        )
      }
      ref={(n: ListRef) => (node = n)}
    >
      {(item, index) => {
        rendered++;
        return <Text>{index()}: {item().name}</Text>;
      }}
    </List>
    <List each={lines()}>{(line) => <Text>{line()}</Text>}</List>
    <Text testID="note">{note()}</Text>
    <Each of={Object.keys(steps)}>
      {(name) => <View testID={name()} onPress={() => batch(() => steps[name()]())} />}
    </Each>
  </View>
));
