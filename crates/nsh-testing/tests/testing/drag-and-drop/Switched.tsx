import { mount, signal, Text, View } from "nsh";

// Two pages, each a destination. A drag from the first switches to the
// second, mounted under the pointer as the source goes.
function App() {
  const second = signal(false);
  const log = signal("");
  return (
    <View style={{ flex: 1 }}>
      {second() ? (
        <View
          canDrop={(value) => value === 1}
          onDragEnter={() => log.set(`${log()}enter `)}
          onDrop={({ value }) => log.set(`${log()}drop ${value}`)}
          style={{ height: 200 }}
        />
      ) : (
        <View style={{ height: 200 }}>
          <View testID="source" dragValue={1} style={{ height: 40 }} />
          <View
            testID="first"
            onDragEnter={() => second.set(true)}
            onDrop={() => log.set("the first page's")}
            style={{ height: 160 }}
          />
        </View>
      )}
      <Text>{`Heard: ${log()}`}</Text>
    </View>
  );
}

mount(App);
