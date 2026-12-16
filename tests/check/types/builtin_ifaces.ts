// Built-in values as interface values: what cannot be done.
// Properties of strings and arrays are not read through interfaces.
interface HasLength {
  length: number;
}
const h: HasLength = [1, 2, 3];
const s: HasLength = "abc";
// A method with another signature.
interface Joinable {
  join(separator: number): string;
}
const j: Joinable = [1];
console.log(h, s, j);
