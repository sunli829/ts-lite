/**
 * `String` and its static functions.
 *
 * @remarks
 * `String(x)` converts like a template literal (`${x}`): numbers as in
 * JavaScript, `null` / `undefined` by name, objects with `toString()` by
 * calling it. `String.raw` is the tag giving a template's raw text.
 * `fromCharCode` / `fromCodePoint` build a string from UTF-16
 * code units / code points (native primitives, `native:string`).
 *
 * @example
 * ```ts
 * console.log(String(4.5), String.fromCharCode(72, 105), String.fromCodePoint(0x1f600));
 * ```
 *
 * @module
 */

import {
  fromCharCode as __string_fromCharCode,
  fromCodePoint as __string_fromCodePoint,
} from "native:string";

/** `value` converted to a string. */
function String<T>(value: T): string {
  return `${value}`;
}

namespace String {
  /**
   * The raw text of a template literal with `substitutions` in its gaps
   * (used as a tag: ``String.raw`C:\dir\${name}` ``).
   */
  export function raw(template: TemplateStringsArray, ...substitutions: any[]): string {
    const parts = template.raw;
    let s = "";
    for (let i = 0; i < parts.length; i++) {
      s += parts[i];
      if (i + 1 < parts.length && i < substitutions.length) {
        s += `${substitutions[i]}`;
      }
    }
    return s;
  }

  /** The string of the UTF-16 code units `codes`. */
  export function fromCharCode(...codes: number[]): string {
    let s = "";
    for (const c of codes) {
      s += __string_fromCharCode(c);
    }
    return s;
  }

  /** The string of the code points `codePoints` (`RangeError` for an invalid one). */
  export function fromCodePoint(...codePoints: number[]): string {
    let s = "";
    for (const c of codePoints) {
      s += __string_fromCodePoint(c);
    }
    return s;
  }
}
