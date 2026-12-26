// The runtime treats prelude classes specially (inspection, typeof, JSON)
// by what the compiler marks them as, not by name: user classes with the
// same names are ordinary objects.
class RegExp {
  constructor(public source: string) {}
}
class __bigint {
  constructor(public n: number) {}
}
class Uint8Array {
  constructor(public len: number) {}
}
const r = new RegExp("x");
const b = new __bigint(5);
const u = new Uint8Array(2);
console.log(r, b, u);
console.log(typeof b, JSON.stringify([r, b, u]));
console.log(typeof 5n, /y/g);
