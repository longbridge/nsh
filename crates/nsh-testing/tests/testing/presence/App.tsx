import { mount, Presence, signal, Text, View } from "nsh";

// Children of `<Presence>` that fade out (`data-ending-style:opacity-0`)
// and in (`data-starting-style:opacity-0`) over 300 ms: a banner shown by
// `when`, one that leaves out of flow, and rows of an `Each`.
const LOOK =
  "h-10 transition-opacity duration-300 data-starting-style:opacity-0 data-ending-style:opacity-0";

function Banner(props: { id: string }) {
  // State of its own: kept while the same banner stays mounted.
  const presses = signal(0);
  return (
    <View testID={props.id} class={LOOK} onPress={() => presses.set(presses() + 1)}>
      <Text>{`${props.id} pressed ${presses()}`}</Text>
    </View>
  );
}

function Button(props: { label: string; press: () => void }) {
  return (
    <View onPress={props.press} style={{ height: 30 }}>
      <Text>{props.label}</Text>
    </View>
  );
}

function App() {
  const shown = signal(true);
  const flow = signal(true);
  const items = signal(["a", "b", "c"]);
  return (
    <View style={{ flex: 1 }}>
      <Button label="Toggle" press={() => shown.set(!shown())} />
      <Button label="Toggle flow" press={() => flow.set(!flow())} />
      <Button label="Drop b" press={() => items.set(items().filter((i) => i !== "b"))} />
      <Presence when={shown()}>
        <Banner id="banner" />
      </Presence>
      <View testID="below" style={{ height: 10 }} />
      <Presence outOfFlow>{flow() && <Banner id="flow" />}</Presence>
      <View testID="after-flow" style={{ height: 10 }} />
      <Presence>
        <Each of={items()}>{(item) => <Banner id={"row-" + item()} />}</Each>
      </Presence>
    </View>
  );
}

mount(App);
