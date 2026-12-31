// switch, for...in, var, declarations without values, comma, void, in,
// delete and definite fields.

function kind(n: number): string {
  let out = "";
  switch (n) {
    case 0:
      out += "zero ";
    case 1:
      out += "small ";
      break;
    case 2:
    case 3:
      out += "few ";
      break;
    default:
      out += "many ";
    case 10:
      out += "(ten or default)";
  }
  return out;
}
for (let i: number = 0; i < 5; i++) {
  print(i + ": " + kind(i));
}
print("10: " + kind(10));

function color(s: string): number {
  switch (s) {
    case "red":
      return 1;
    case "green":
      return 2;
  }
  return 0;
}
print("" + color("red") + color("green") + color("blue"));

// break and continue inside a switch in a loop.
let seen = "";
outer: for (let i: number = 0; i < 6; i++) {
  switch (i % 3) {
    case 0:
      continue;
    case 1:
      seen += "a" + i;
      break;
    default:
      if (i > 4) {
        break outer;
      }
      seen += "b" + i;
  }
  seen += ",";
}
print(seen);

// for...in
const d: Record<string, number> = { x: 1, y: 2 };
let keys = "";
for (const k in d) {
  keys += k + "=" + d[k] + " ";
}
class Pt {
  constructor(
    public x: number,
    public y: number,
  ) {}
}
for (const k in new Pt(1, 2)) {
  keys += k + " ";
}
print(keys);

// var is function scoped; a second var assigns.
function vars(): number {
  if (true) {
    var a: number = 1;
  }
  for (var i: number = 0; i < 3; i++) {}
  var a: number = a + i;
  return a;
}
print("" + vars());

// Declared without a value, assigned on every path before use.
function pick(c: boolean): string {
  let s: string;
  if (c) {
    s = "yes";
  } else {
    s = "no";
  }
  return s;
}
let late: Pt;
late = new Pt(3, 4);
print(pick(true) + pick(false) + " " + late.x);

// Comma, void, in, delete.
let n: number = 0;
const last = (n++, n++, n * 10);
void n++;
print("" + last + " " + n);
class Opt {
  name?: string = "named";
  size: number = 1;
}
const o = new Opt();
print("" + ("name" in o) + ("size" in o) + ("nope" in o));
delete o.name;
print("" + (o.name ?? "deleted"));

// Definite assignment assertions.
class Lazy {
  value!: string;
  init(): void {
    this.value = "ready";
  }
}
const lz = new Lazy();
lz.init();
print(lz.value);

// A module variable of a reference type read before it is assigned.
class Q { constructor(public x: number) {} }
let qv: Q;
function read(): number { return qv.x; }
try { print("" + read()); } catch (e) { print(e.name + ": " + e.message); }
qv = new Q(7);
print("" + read());
