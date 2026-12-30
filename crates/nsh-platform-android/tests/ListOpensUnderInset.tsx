import { List, mount, signal, Text, View } from "nsh";

const rows = signal(Array.from({ length: 40 }, (_, i) => i));
const loads = signal(0);

// A list under a bar, with a page more at its start.
mount(() => (
  <View style={{ flex: 1, paddingTop: 60 }}>
    <Text testID="loads">{`loads ${loads()}`}</Text>
    <List
      testID="list"
      each={rows()}
      contentInset={{ top: 40 }}
      onLoadMoreAtStart={() => {
        loads.update((n) => n + 1);
        rows.update((r) => [...Array.from({ length: 40 }, (_, i) => r[0] - 40 + i), ...r]);
      }}
      style={{ height: 200 }}
    >
      {(row) => (
        <View style={{ height: 40 }}>
          <Text>{`Row ${row()}`}</Text>
        </View>
      )}
    </List>
  </View>
));
