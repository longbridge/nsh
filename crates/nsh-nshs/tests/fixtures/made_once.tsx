import { mount, signal, Text, View, type JSX } from "nsh";

// What a component's `children`, an `<Each>`'s rows and lists hold is made
// once: a change in what one shows runs only that one.
const made = signal<string[]>([]);
const said: string[] = [];
const n = signal(0);
const names = signal(["a", "b"]);

/** Logs when it is made; its root is an `<If>`. */
function Part(props: { name: string }) {
  said.push(props.name);
  return (
    <If when={n() % 2 === 0} else={<Text>{`${props.name} odd`}</Text>}>
      <Text>{`${props.name} even`}</Text>
    </If>
  );
}

function Box(props: { children: JSX.Element }) {
  return <View>{props.children}</View>;
}

function App() {
  return (
    <View>
      <Box>
        <Part name="alone" />
      </Box>
      <Box>
        <Part name="one" />
        <Part name="two" />
        {n() > 1 ? <Text>more</Text> : null}
      </Box>
      <Each of={names()}>{(name) => <Part name={name()} />}</Each>
      <Text onPress={() => n.set(n() + 1)}>next</Text>
      <Text onPress={() => names.set(["c", ...names()])}>add</Text>
      <Text onPress={() => made.set([...said])}>show</Text>
      <Text>{made().join(" ")}</Text>
    </View>
  );
}

mount(() => <App />);
