// One of two pages of many views each at a time: a press of the first view
// shows the other.
import { mount, signal, View } from "nsh";

const second = signal(false);

function Page(props: { width: number }) {
  return (
    <View>
      <Each of={Array.from({ length: 1200 }, (_, i) => i)}>
        {(i) => <View style={{ width: props.width + i() }} />}
      </Each>
    </View>
  );
}

mount(() => (
  <View>
    <View onPress={() => second.set(!second())} />
    <If when={second()} else={<Page width={1} />}>
      <Page width={2} />
    </If>
  </View>
));
