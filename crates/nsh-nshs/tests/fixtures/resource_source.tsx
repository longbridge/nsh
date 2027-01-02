import { mount, resource, signal, Text, View } from "nsh";
const id = signal<number | null>(1);
function User() {
  const user = resource(id, (n) => {
    if (n === 1) throw new Error("no user 1");
    return `user ${n}`;
  });
  return <Text>{`${user.state()} ${user() ?? "none"} ${user.error() === undefined ? "fine" : "failed"}`}</Text>;
}
mount(() => (
  <View>
    <User />
  </View>
));
// Frame 1: no source after a failure. Frames 2 and 3: a load, and one that
// fails. Frame 4: no source again, with a value.
requestAnimationFrame(() => {
  id.set(null);
  requestAnimationFrame(() => {
    id.set(2);
    requestAnimationFrame(() => {
      id.set(1);
      requestAnimationFrame(() => id.set(null));
    });
  });
});
