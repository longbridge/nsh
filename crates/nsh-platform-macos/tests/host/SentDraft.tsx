// Two inputs whose app is busy before it replaces their text, so the keys that
// follow land first: one is emptied on Return, one is given a mark at its end a
// moment after.
import { mount, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";

function busy(ms: number) {
  const end = Date.now() + ms;
  while (Date.now() < end);
}

function App() {
  const draft = signal("");
  const sent = signal<string[]>([]);
  const marked = signal("");
  return (
    <View style={{ flex: 1, padding: 12, gap: 6 }}>
      <Text>{`Sent: ${sent().join("|")}`}</Text>
      <Text>{`Draft: ${draft()}`}</Text>
      <Input
        testID="draft"
        submitBehavior="submit"
        value={draft()}
        onChange={({ value }) => draft.set(value)}
        onSubmit={({ text }) => {
          busy(300);
          sent.set([...sent(), text]);
          draft.set("");
        }}
        style={{ height: 28 }}
      />
      <Text>{`Marked: ${marked()}`}</Text>
      <Input
        testID="marked"
        submitBehavior="submit"
        value={marked()}
        onChange={({ value }) => marked.set(value)}
        onSubmit={() => {
          setTimeout(() => {
            busy(800);
            marked.set(`${marked()}[m]`);
          }, 200);
        }}
        style={{ height: 28 }}
      />
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
