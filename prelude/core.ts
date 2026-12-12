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
}
