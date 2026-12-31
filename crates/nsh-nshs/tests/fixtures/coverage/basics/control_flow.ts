// Loops, labels, short-circuit evaluation and truthiness.
let log = "";
outer: for (let i = 0; i < 4; i++) {
  for (let j = 0; j < 4; j++) {
    if (j > i) {
      continue outer;
    }
    if (i == 3) {
      break outer;
    }
    log += `${i}${j} `;
  }
}
print(log);

let n = 0;
do {
  n++;
} while (n < 5);
print("do-while ran " + n + " times");

block: {
  print("inside block");
  if (n == 5) {
    break block;
  }
  print("not printed");
}

let calls = 0;
function touch(v: boolean): boolean {
  calls++;
  return v;
}
const r1 = touch(false) && touch(true);
const r2 = touch(true) || touch(false);
print(`short-circuit: ${r1} ${r2} calls=${calls}`);

function truthy(s: string, x: number): string {
  return (s ? "s" : "-") + (x ? "x" : "-") + (!s ? "!" : "");
}
print(truthy("", 0) + " " + truthy("a", NaN) + " " + truthy("a", 2));

let i = 0;
const first = i++;
const second = ++i;
print(`postfix ${first}, prefix ${second}, now ${i}`);

let a = 1;
const sum = a + (a = 10);
print("left operand is read before the assignment: " + sum);

const cmp = "apple" < "banana" && "b" > "a" && "x" == "x";
print("string comparison: " + cmp);
