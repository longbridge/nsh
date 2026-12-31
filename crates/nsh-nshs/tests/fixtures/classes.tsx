// A UI set's class: `new`, a static, accessors, methods, another instance
// as an argument, a callback Rust posts to, an `async` member, `dispose()`.
import { mount, signal, Text, View } from "nsh";
import { Tally } from "test/tally";

const t = new Tally(2);
const u = Tally.parse("5");
const changes = signal("none");
t.onChange((count: number): void => changes.set(`changed ${count}`));
t.add(3);
t.label = "main";
const moved = t.transfer(u, 1);
const same = Tally.parse("7");
let disposed = "no";
same.dispose();
try {
  same.add(1);
} catch (e) {
  disposed = e instanceof TypeError ? "TypeError" : "other";
}
const twins = t.selfAgain() === t;

function App() {
  const later = signal("waiting");
  t.later().then((n: number) => later.set(`later ${n}`));
  return (
    <View>
      <Text>{`count ${t.count} ${t.label} ${u.count} ${moved} ${disposed} ${twins} ${t instanceof Tally}`}</Text>
      <Text>{changes()}</Text>
      <Text>{later()}</Text>
    </View>
  );
}

mount(() => <App />);
