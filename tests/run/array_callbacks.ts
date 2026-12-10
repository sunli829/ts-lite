// Array methods with known closures are specialized (the callback becomes
// a direct call); behaviour must not change.
const xs = [5, 3, 8, 1];
let calls = 0;
const doubled = xs.map((x) => {
  calls++;
  return x * 2;
});
console.log(doubled.join(","), calls);

// One lambda, different captured values.
function scale(k: number): number[] {
  return xs.map((x) => x * k);
}
console.log(scale(2).join(","), scale(10).join(","));

// Nested callbacks.
const grid = [1, 2, 3].map((r) => [1, 2, 3].map((c) => r * c));
console.log(grid.map((row) => row.join(" ")).join(" | "));

// A named function passed as a callback, and a sort comparator.
function isOdd(x: number): boolean {
  return x % 2 === 1;
}
console.log(xs.filter(isOdd).join(","), [...xs].sort((a, b) => b - a).join(","));

// A callback that throws.
try {
  xs.forEach((x, i) => {
    if (x === 8) {
      throw new RangeError("bad element at " + i);
    }
  });
} catch (e) {
  console.log(e.name, e.message);
}

// A user function taking a callback, called with several lambdas.
function sumBy(a: number[], f: (x: number) => number): number {
  let s = 0;
  for (const x of a) {
    s += f(x);
  }
  return s;
}
let offset = 1;
const g = (x: number): number => x + offset;
console.log(sumBy(xs, (x) => x * x), sumBy(xs, g));
offset = 100;
console.log(sumBy(xs, g));

// A callback stored and called later is not specialized away.
function keep(f: (x: number) => number): (x: number) => number {
  return f;
}
console.log(keep((x) => x - 1)(10));
console.log(xs.reduce((acc, x) => acc + x, 0), xs.some((x) => x > 7), xs.every((x) => x > 0), xs.findIndex((x) => x === 1));

// Named functions and constants with fewer parameters than the callback.
function show(x: number): string {
  return "<" + x + ">";
}
const triple = (x: number): number => x * 3;
function logIt(x: number): number {
  console.log("item", x);
  return x;
}
console.log(xs.map(show).join(""), xs.map(triple).join(","));
xs.slice(0, 2).forEach(logIt);
