// Recursive and iterative Fibonacci over several numeric types.
export function fib(n: number): number {
  if (n < 2) {
    return n;
  }
  return fib(n - 1) + fib(n - 2);
}

function fibI32(n: i32): i32 {
  let a: i32 = 0;
  let b: i32 = 1;
  for (let i: i32 = 0; i < n; i++) {
    const t = a + b;
    a = b;
    b = t;
  }
  return a;
}

function fibI64(n: i32): i64 {
  let a: i64 = 0;
  let b: i64 = 1;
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
print("fibI32(30) = " + fibI32(30));
print("fibI32(50) wraps: " + fibI32(50));
print("fibI64(90) = " + fibI64(90));
