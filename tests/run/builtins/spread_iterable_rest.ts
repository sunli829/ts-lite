// A spread argument of another iterable for a rest parameter: its elements.
const bytes = new Uint8Array([72, 105, 33, 63]);
console.log(String.fromCharCode(...bytes.slice(0, 3)));
console.log(Math.max(...new Set([1, 5, 2])));
function f(...xs: number[]) { return xs.length; }
console.log(f(...bytes));
