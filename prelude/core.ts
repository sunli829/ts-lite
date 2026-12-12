/**
 * Core runtime helpers and tagged template literal support
 * ({@link TemplateStringsArray}).
 *
 * @example
 * ```ts
 * function rawTag(strings: TemplateStringsArray, value: number): string {
 *   return strings.raw[0] + value + strings.raw[1];
 * }
 * rawTag`a\n${1}b`;
 * ```
 *
 * @module
 */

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

/**
 * Immutable array-like object passed as the first argument to a tagged template
 * literal function.
 *
 * Indexed elements yield the cooked template segments (with escape sequences
 * processed), while {@link raw} exposes the raw, unescaped source segments.
 *
 * @example
 * ```ts
 * function tag(strings: TemplateStringsArray, ...values: unknown[]): string {
 *   return strings.raw.join("|");
 * }
 * ```
 */
class TemplateStringsArray {
  /**
   * Creates a `TemplateStringsArray` from cooked and raw template segments.
   *
   * @param __cooked - Cooked template string segments with escape sequences interpreted.
   * @param raw - Raw template string segments as written in source code.
   */
  constructor(readonly __cooked: string[], readonly raw: string[]) {}
  /**
   * The number of template string segments in this array.
   *
   * @returns Segment count as a 32-bit integer.
   */
  get length(): i32 {
    return this.__cooked.length;
  }
}
