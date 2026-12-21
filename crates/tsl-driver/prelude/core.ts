/**
 * Core runtime helpers and tagged template literal support
 * ({@link TemplateStringsArray}).
 *
 * @remarks
 * Tagged template literals pass a {@link TemplateStringsArray} as the first
 * argument to the tag function, followed by each interpolated expression value.
 * Indexing `strings[i]` returns the cooked string segment (escape sequences
 * interpreted), while `strings.raw[i]` preserves escape sequences verbatim.
 *
 * @example
 * ```ts
 * function rawTag(strings: TemplateStringsArray, value: number): string {
 *   return strings.raw[0] + value + strings.raw[1];
 * }
 * console.log(rawTag`a\n${1}b`); // "a\\n1b"
 * ```
 *
 * @module
 */

declare module "native:operator" {
  /**
   * Operator overloading (prelude only): `@operator("+")` on an instance
   * method makes `a + b` call it for instances of its class (see the
   * checker's `operator` module for the operators and their methods).
   */
  export function operator(op: string): void;
}
import { operator as __operator } from "native:operator";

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

/** `a + b` of values whose kinds are known only at run time (`any`):
 * strings (and objects, as their strings) concatenated, otherwise numbers
 * added. */
function __anyAdd(a: unknown, b: unknown): unknown {
  const text = (x: unknown): boolean => typeof x === "string" || (typeof x === "object" && x !== null);
  if (text(a) || text(b)) {
    return `${a}${b}`;
  }
  return __toNumber(a) + __toNumber(b);
}

/** The elements `for...of` visits in an `any` value (design doc 11.17):
 * the characters of a string or the elements of an array. */
/** Writes through an interface to a property with only a getter. */
function __noSetter(name: string): void {
  throw new TypeError(`Cannot set property ${name} which has only a getter`);
}

function __anyElems(x: any): any[] {
  const out: any[] = [];
  if (typeof x === "string") {
    for (const c of x) {
      out.push(c);
    }
    return out;
  }
  if (!__isArray(x)) {
    throw new TypeError("the value is not iterable");
  }
  const n: number = x.length;
  for (let i = 0; i < n; i++) {
    out.push(x[i]);
  }
  return out;
}

/** The order of values whose kinds are known only at run time (`any`):
 * strings by their code units, otherwise as numbers; `NaN` when they are
 * not ordered (so that every comparison is `false`). */
function __anyCompare(a: unknown, b: unknown): number {
  if (typeof a === "string" && typeof b === "string") {
    return a < b ? -1 : a > b ? 1 : 0;
  }
  const x = __toNumber(a);
  const y = __toNumber(b);
  return x < y ? -1 : x > y ? 1 : x === y ? 0 : NaN;
}

/**
 * Immutable array-like object passed as the first argument to a tagged template
 * literal function.
 *
 * Indexed elements yield the cooked template segments (with escape sequences
 * such as `\n` and `\t` processed), while {@link raw} exposes the raw,
 * unescaped source segments exactly as written in the template literal.
 *
 * @remarks
 * A template with `N` interpolated `${...}` expressions always produces
 * `N + 1` string segments in both the cooked elements and {@link raw} (even
 * when an expression appears at the very start or end of the template, in
 * which case the boundary segment is `""`).
 *
 * @example
 * Building a simple SQL-style parameterized query tag:
 * ```ts
 * function sql(strings: TemplateStringsArray, ...params: unknown[]): { text: string; params: unknown[] } {
 *   let text = strings[0];
 *   for (let i = 0; i < params.length; i++) {
 *     text += "$" + (i + 1) + strings[i + 1];
 *   }
 *   return { text, params };
 * }
 * const q = sql`SELECT * FROM users WHERE id = ${42} AND active = ${true}`;
 * // q.text === "SELECT * FROM users WHERE id = $1 AND active = $2"
 * ```
 *
 * @example
 * Inspecting raw escape sequences with `strings.raw`:
 * ```ts
 * function inspect(strings: TemplateStringsArray): string {
 *   return strings.raw[0];
 * }
 * console.log(inspect`line1\nline2`); // "line1\\nline2"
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
   * Always equals the number of interpolated expressions plus one, and matches
   * `this.raw.length`.
   *
   * @returns Segment count as a 32-bit integer.
   *
   * @example
   * ```ts
   * function countSegments(strings: TemplateStringsArray, ..._vals: unknown[]): number {
   *   return strings.length;
   * }
   * console.log(countSegments`a${1}b${2}c`); // 3
   * ```
   */
  get length(): i32 {
    return this.__cooked.length;
  }
}
