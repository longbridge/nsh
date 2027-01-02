import { mount, signal, Text, View } from "nsh";

// Two sources that leave the tree as a drag of theirs comes over the
// target, as a tab does when the drag switches what its bar shows. The app
// keeps the element of one; the other's is garbage, which the JS engine frees
// when it likes: `churn` gives it a reason to.
let kept: unknown = null;

function App() {
  const shown = signal(true);
  const log = signal("");
  const churned = signal(false);
  const say = (what: string) => log.set(`${log()}${what} `);
  const churn = (rounds: number) => {
    const garbage: unknown[] = [];
    for (let i = 0; i < 20000; i++) garbage.push({ i, name: `garbage ${i}` });
    if (rounds > 0 && garbage.length > 0) setTimeout(() => churn(rounds - 1), 1);
    else churned.set(true);
  };
  return (
    <View style={{ flex: 1 }}>
      <View style={{ height: 80 }}>
        {shown() && (
          <View>
            <View testID="garbage" dragValue={1} dragPreview={<Text>Moving</Text>} style={{ height: 40 }} />
            <View
              testID="kept"
              ref={(node) => (kept = node ?? kept)}
              dragValue={2}
              dragPreview={<Text>Moving</Text>}
              style={{ height: 40 }}
            />
          </View>
        )}
      </View>
      <View
        testID="target"
        onDragEnter={() => {
          say("enter");
          shown.set(false);
          churn(20);
        }}
        onDragLeave={() => say("leave")}
        onDrop={({ value }) => say(`drop ${value}`)}
        style={{ height: 100 }}
      />
      <Text>{`Heard: ${log()}`}</Text>
      <Text>{churned() ? "Churned" : ""}</Text>
    </View>
  );
}

mount(App);
