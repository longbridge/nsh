// Failures no boundary catches: a binding, a microtask, a rejection.
import { mount, signal, Text, View } from "nsh";

const n = signal(0);

function failing(): string {
  if (n() === 1) throw new RangeError("bad");
  return `n${n()}`;
}

mount(() => (
  <View>
    <Text>{failing()}</Text>
    <Text>{`after ${n()}`}</Text>
    <View onPress={() => n.set(n() + 1)}>
      <Text>next</Text>
    </View>
    <View
      onPress={() => {
        queueMicrotask(() => {
          throw new Error("microtask");
        });
        queueMicrotask(() => n.set(7));
        Promise.reject(new Error("rejected"));
      }}
    >
      <Text>reject</Text>
    </View>
  </View>
));
