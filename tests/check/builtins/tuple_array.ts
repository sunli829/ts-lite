// A tuple has a fixed length: methods that change it are errors. A tuple of
// elements of one representation is an array (used as one without a copy)
// when the array allows only values its elements allow; other tuples are
// structs.
const t: [number, string] = [1, "a"];
t.push(2);
t.sort();
const xs: (number | string)[] = t;
function f(ys: number[]): number {
  return ys.length;
}
const n: [number, number] = [1, 2];
f(n);
const ws: (number | string)[] = n;
// Allowed: methods that do not modify it, and an explicit copy.
const ys: (number | string)[] = [...t];
const rs: readonly (number | string)[] = [...n];
console.log(t.map((x) => String(x)), n.reduce((a, b) => a + b, 0), f([...n]), ys, ws, rs);
