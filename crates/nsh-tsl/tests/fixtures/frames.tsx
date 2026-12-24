import { mount, signal, Text } from "nsh";
const n = signal(0);
let last = -1;
const tick = (time: number): void => {
  last = time;
  n.set(n() + 1);
  if (n() < 3) requestAnimationFrame(tick);
};
requestAnimationFrame(tick);
const never = requestAnimationFrame((): void => n.set(100));
cancelAnimationFrame(never);
mount(() => <Text>{`frames ${n()} ${last >= 0}`}</Text>);
