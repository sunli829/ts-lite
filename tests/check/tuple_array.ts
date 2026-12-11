// A tuple is a fixed-length struct: methods that modify it, and using it
// where an array is expected, are errors.
const t: [number, string] = [1, "a"];
t.push(2);
t.sort();
const xs: (number | string)[] = t;
function f(ys: number[]): number {
  return ys.length;
}
const n: [number, number] = [1, 2];
f(n);
// Allowed: methods that do not modify it, and an explicit copy.
const ys: (number | string)[] = [...t];
console.log(t.map((x) => String(x)), n.reduce((a, b) => a + b, 0), f([...n]), ys);
