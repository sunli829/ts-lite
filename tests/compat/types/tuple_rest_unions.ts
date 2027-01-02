// nsh-core/nshs#64: a literal for one of several arrays with fixed elements, and such arrays as objects.
type Key = [string, ...unknown[]] | [number, ...unknown[]];
const keys: Key[] = [[1, "a"], ["b", 2, true], [3]];
console.log(keys.map((k) => typeof k[0] + k.length).join());
const heads = (k: Key | unknown[]): string => typeof k[0] + k.length;
console.log(heads([1, 2]), heads(["a"]), keys[1][0] === "b" ? "b" : "", keys.map(([k]) => k).join());
const plain: [string, ...number[]] | number[] = [1, 2];
const fixed: [string, ...number[]] | number[] = ["a", 2];
console.log(plain.length, fixed[0], JSON.stringify([plain, fixed]));
const more = [4, 5];
const spread: [string, ...number[]] | [boolean, ...number[]] = [true, ...more];
console.log(spread[0], spread.length);

function same<T extends object>(x: T): T {
  return x;
}
const row: [string, ...number[]] = ["r", 1];
const tagged: string[] & { tag?: string } = ["t"];
console.log(same(row)[0].toUpperCase(), same(tagged).length);
export {};
