// Function values (possibly `undefined`) with fewer parameters than the
// expected function type: adapted, as JavaScript allows.
interface PressEvent { x: number }
interface ViewProps { onPress?: (e: PressEvent) => void }
function press(p: ViewProps): void { p.onPress?.({ x: 1 }); }
interface MyProps { onPress?: () => void; id: string }
function Row(props: MyProps): void { press({ onPress: props.onPress }); }
const tap = () => console.log("tapped");
Row({ id: "a", onPress: tap });
Row({ id: "b" });
const counter = { hits: 0, hit(): number { return ++this.hits; } };
const handlers: { run: (e: PressEvent) => void } = { run: () => counter.hit() };
handlers.run({ x: 2 });
console.log(counter.hits);
