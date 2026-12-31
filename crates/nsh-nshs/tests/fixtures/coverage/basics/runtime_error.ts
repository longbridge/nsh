// An uncaught error reports its call stack.
function divide(a: number, b: number): number {
  if (b === 0) throw new RangeError("division by zero");
  return a / b;
}

function compute(): number {
  return divide(10, 0);
}

print("before");
print("result " + compute());
print("not reached");
