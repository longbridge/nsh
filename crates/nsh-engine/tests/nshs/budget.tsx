// A handler that never ends, and one that does.
import { mount, signal, Text, View } from "nsh";

const count = signal(0);

function App() {
  return (
    <View>
      <View
        onPress={() => {
          let n = 0;
          while (n >= 0) n = (n + 1) % 1000;
        }}
      >
        <Text>loop</Text>
      </View>
      <View onPress={() => count.set(count() + 1)}>
        <Text>{`count ${count()}`}</Text>
      </View>
    </View>
  );
}

mount(() => <App />);
