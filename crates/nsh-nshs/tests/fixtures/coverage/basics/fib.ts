// Recursive and iterative Fibonacci over several numeric types.
export function fib(n: number): number {
  if (n < 2) {
    return n;
  }
  return fib(n - 1) + fib(n - 2);
}

function fibLoop(n: number): number {
  let a: number = 0;
  let b: number = 1;
  for (let i: number = 0; i < n; i++) {
    const t = a + b;
    a = b;
    b = t;
  }
  return a;
}

function fibWhile(n: number): number {
  let a: number = 0;
  let b: number = 1;
  let i = 0;
  while (i < n) {
    const t = a + b;
    a = b;
    b = t;
    i += 1;
  }
  return a;
}

print("fib(20) = " + fib(20));
print("fibLoop(30) = " + fibLoop(30));
print("fibLoop(50): " + fibLoop(50));
print("fibWhile(90) = " + fibWhile(90));
