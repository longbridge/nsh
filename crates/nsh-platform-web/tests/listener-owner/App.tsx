// A computed made in a press handler whose button goes away in the same press
// (#7160). Two buttons share the handler: `kept` sits in a plain View, `gone`
// in the `If` the press switches off. Listeners run unowned, as headless.
import { computed, ErrorBoundary, mount, signal, Text, View, type Accessor } from "nsh";
import { Button } from "nsh/base";

interface Store {
  rows: Accessor<number>;
  add: () => void;
}

const makeStore = (): Store => {
  const rev = signal(0);
  const data: number[] = [];
  const rows = computed(() => {
    rev();
    return data.length;
  });
  return {
    rows,
    add: () => {
      data.push(1);
      rev.update((n) => n + 1);
    },
  };
};

function App() {
  const store = signal<Store | null>(null);
  const open = () => {
    const s = makeStore();
    s.add();
    store.set(s);
  };
  return (
    <View>
      <View>
        <Button testID="kept" onPress={open}>
          <Text>kept</Text>
        </Button>
      </View>
      <If when={store() === null}>
        <Button testID="gone" onPress={open}>
          <Text>gone</Text>
        </Button>
      </If>
      <Button testID="add" onPress={() => store()?.add()}>
        <Text>add</Text>
      </Button>
      <ErrorBoundary fallback={(error) => <Text>{`failed: ${(error as Error).message}`}</Text>}>
        <View testID="throw" onPress={() => { throw new Error("press failed"); }}>
          <Text>throw</Text>
        </View>
      </ErrorBoundary>
      <If when={store() !== null}>{() => <Text testID="rows">{`rows=${store()!.rows()}`}</Text>}</If>
    </View>
  );
}

mount(App);
