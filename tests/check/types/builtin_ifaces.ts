// Built-in values as interface values: what cannot be done.
// A property strings and arrays do not have.
interface HasSize {
  size: number;
}
const h: HasSize = [1, 2, 3];
// A method with another signature.
interface Joinable {
  join(separator: number): string;
}
const j: Joinable = [1];
// The length of a string or a readonly array is read-only.
const s = "abc";
s.length = 1;
const r: readonly number[] = [1, 2];
r.length = 1;
console.log(h, j, s, r);
