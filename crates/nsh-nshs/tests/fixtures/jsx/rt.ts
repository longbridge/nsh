// A stand-in for nsh's renderer (`nsh:rt`) that builds a tree of plain
// nodes, to test what compiled JSX does.
export class Node {
  tag: string;
  props: string[] = [];
  kids: Node[] = [];
  constructor(tag: string) {
    this.tag = tag;
  }
}
function show(v: any): string {
  if (v instanceof Node) return dump(v);
  if (Array.isArray(v)) {
    const xs: any[] = v;
    const parts: string[] = [];
    for (const x of xs) parts.push(show(x));
    return "[" + parts.join(", ") + "]";
  }
  if (typeof v === "function") return "fn:" + show(v());
  return JSON.stringify(v);
}
export function dump(n: Node): string {
  if (n.tag === "#text") return n.props[0];
  const props = n.props.length > 0 ? " " + n.props.join(" ") : "";
  return "<" + n.tag + props + ">" + n.kids.map((k) => dump(k)).join("") + "</" + n.tag + ">";
}
export function element(tag: string): Node {
  return new Node(tag);
}
export function text(s: string): Node {
  const n = new Node("#text");
  n.props.push(JSON.stringify(s));
  return n;
}
export function append(p: Node, c: Node): void {
  p.kids.push(c);
}
function value(v: any): Node {
  if (v instanceof Node) return v;
  const n = new Node("#text");
  n.props.push("{" + show(v) + "}");
  return n;
}
export function insert(p: Node, v: any, marker?: Node): void {
  const n = value(v);
  if (marker === undefined) {
    p.kids.push(n);
  } else {
    p.kids.splice(p.kids.indexOf(marker), 0, n);
  }
}
export function prop(n: Node, name: string, v: any): void {
  n.props.push(name + "=" + show(v));
}
/** `prop` of an event handler written in place. */
export function handler(n: Node, name: string, v: any): void {
  prop(n, name, v);
}
export function bindProp(n: Node, name: string, f: () => any, made?: boolean): void {
  n.props.push(name + (made === true ? "=made:" : "=bound:") + show(f()));
}
export function spread(n: Node, source: any, skip?: any, fixed?: (name: string) => any): void {
  n.props.push("spread:" + show(source));
}
export function bindUnder(n: Node, name: string, f: () => any, made: boolean, before: string | null): string {
  n.props.push(name + (made ? "=made:" : "=bound:") + show(f()));
  return name;
}
export function spreadOver(n: Node, source: any, skip: any, before: string | null, fixed: ((name: string) => any) | null, last: boolean): string {
  n.props.push("spread over " + before + ":" + show(source));
  return "spread";
}
export function component<R>(render: () => R): R {
  return render();
}
export function bare<R>(c: (props: {}) => R): R {
  return c({});
}
// (Only the parts' count and the first: enough for the tests.)
export function merge<P extends object, R>(c: (props: P) => R, ...parts: (Partial<P> | (() => unknown))[]): R {
  const p: any = parts[0];
  const first = typeof p === "function" ? p() : p;
  const props: any = { first, count: parts.length };
  return c(props);
}
export function cond(when: () => any, then: () => any, otherwise?: () => any): any {
  return when() ? then() : otherwise === undefined ? undefined : otherwise();
}
export function condWith<T>(when: () => T, render: (value: () => NonNullable<T>) => any, otherwise?: () => any): any {
  let last: NonNullable<T> | undefined = undefined;
  return cond(when, (): any => render((): NonNullable<T> => {
    const x = when();
    if (x) last = x as NonNullable<T>;
    return last as NonNullable<T>;
  }), otherwise);
}
export function each(of: () => any, render: any, key?: any): any {
  const xs: any[] = of();
  const out: any[] = [];
  for (let i = 0; i < xs.length; i++) out.push(render(xs[i]));
  return out;
}
export function ref(target: any, node: Node, name?: string): boolean {
  if (typeof target === "function") {
    target(node);
    return true;
  }
  return false;
}
export function refField<T>(error: any, field: () => T): void {
  const held = { field: 0 };
  // (Known when this is compiled for `T`.)
  const calls = { [K in keyof held as NonNullable<T> extends never ? never : NonNullable<T> extends Function ? K : never]: true };
  if (!("field" in calls)) throw error;
}
export function list(props: any): any {
  return "list";
}
export function template(desc: any): any {
  return desc;
}
function build(d: any, all: Node[]): Node {
  if (typeof d === "string") {
    const t = text(d);
    all.push(t);
    return t;
  }
  const n = new Node(d[0]);
  all.push(n);
  const props: any = d[1];
  if (props !== null) for (const k in props) prop(n, k, props[k]);
  for (let i = 2; i < d.length; i++) n.kids.push(build(d[i], all));
  return n;
}
/** The nodes of what the last `clone`s made, by their roots. */
const made: Map<Node, Node[]> = new Map<Node, Node[]>();
/** (Its root is shown as `~tag`, followed by how many nodes it keeps.) */
export function clone(desc: any, count?: number): Node {
  const all: Node[] = [];
  const n = build(desc, all);
  n.tag = "~" + n.tag + (count === undefined ? all.length : count);
  made.set(n, all);
  return n;
}
export function part(root: Node, node: number, count: number, parent: Node, tag: string): Node {
  const all = made.get(root)!;
  const n = all[node];
  if (n.tag !== tag || !parent.kids.includes(n)) throw new Error("not the part");
  for (let i = node; i < node + count; i++) if (i >= all.length) throw new Error("too many");
  if (tag !== "#text") n.tag = "'" + n.tag + count;
  return n;
}
export function metaUrl(path: string): string {
  return "app:/" + path;
}
