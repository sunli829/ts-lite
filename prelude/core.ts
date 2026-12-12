// Core runtime helpers and tagged-template support.

/** `Number(x)` of a value whose kind is known only at run time. */
function __toNumber(x: unknown): number {
  if (typeof x === "number") {
    return x;
  }
  if (typeof x === "string") {
    return Number(x);
  }
  if (typeof x === "boolean") {
    return x ? 1 : 0;
  }
  if (x === null) {
    return 0;
  }
  return NaN;
}

/** First argument of a tagged template literal (`strings` and `strings.raw`). */
class TemplateStringsArray {
  constructor(readonly __cooked: string[], readonly raw: string[]) {}
  get length(): i32 {
    return this.__cooked.length;
  }
  join(sep?: string): string {
    return sep === undefined ? this.__cooked.join() : this.__cooked.join(sep);
  }
  slice(start?: number, end?: number): string[] {
    if (start === undefined) return this.__cooked.slice();
    if (end === undefined) return this.__cooked.slice(start);
    return this.__cooked.slice(start, end);
  }
  map<U>(fn: (s: string, i: i32) => U): U[] {
    return this.__cooked.map(fn);
  }
  at(i: i32): string | undefined {
    return this.__cooked.at(i);
  }
}
