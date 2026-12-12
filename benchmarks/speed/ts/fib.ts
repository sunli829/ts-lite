// Recursive calls on `number` and on `i32`.
function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

function fibI32(n: i32): i32 {
  return n < 2 ? n : fibI32(n - 1) + fibI32(n - 2);
}

print("" + fib(32));
print("" + fibI32(35));
