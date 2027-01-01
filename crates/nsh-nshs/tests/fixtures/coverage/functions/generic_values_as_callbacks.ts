// Values of generic function types given to parameters of other function
// types, and functions with fewer parameters called through `any`.
type El = string | number | { a(): void } | (() => El) | null | undefined;

interface LineProps<T = any> {
  data?: T[] | null;
  curve?: string;
}

const Line: <T = any>(props: LineProps<T>) => El = (p) => "line " + (p.curve ?? "straight");

function bare<R>(c: (props: {}) => R): R {
  return c({});
}

const made: El = bare(Line);
console.log(made, bare(Line));

type Row<T> = (row: () => T, index: () => number) => El;

interface ListProps<T> {
  each: T[];
  children: Row<T>;
}

function show(props: any): El {
  const f = props.children as Row<any>;
  return f(
    () => props.each[0],
    () => 0,
  );
}

const List: <T>(props: ListProps<T>) => El = (props: any) => show(props);
const rows = [{ label: "x" }];
const texts: string[] = [];

// (The same code, called with its own type of row and with `any`.)
for (const made of [
  List({ each: rows, children: (row: () => any) => ({ a() { texts.push(row().label); } }) }),
  List({ each: rows, children: (row) => ({ a() { texts.push(row().label); } }) }),
]) {
  if (typeof made === "object" && made !== null) made.a();
}
console.log(texts.join());
