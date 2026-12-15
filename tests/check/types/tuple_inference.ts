function tup<T extends readonly unknown[] | []>(x: T): T {
  return x;
}
const a = tup([1, "a"]);
const bad: number = a[1];
const oob = a[2];
const t: [number, string] = [1, "a"];
declare const i: number;
const w: number = t[i];
function pack<T extends unknown[]>(...args: T): T {
  return args;
}
const p: [number, number] = pack(1, "x");
