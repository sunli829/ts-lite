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
 * The methods of strings are given to `String.prototype` (indices and
 * lengths count UTF-16 code units). `match`, `matchAll`, `search`,
 * `replace`, `replaceAll` and `split` are built into the compiler for now
 * (they take regular expressions).
 *
 * @example
 * ```ts
 * console.log(String(4.5), String.fromCharCode(72, 105), String.fromCodePoint(0x1f600));
 * console.log("abc".at(-1), " x ".trim().padStart(3, "-"), "a,b".indexOf(","));
 * ```
 *
 * @module
 */

import {
  fromCharCode as __string_fromCharCode,
  fromCodePoint as __string_fromCodePoint,
  charAt as __string_charAt,
  charCodeAt as __string_charCodeAt,
  codePointAt as __string_codePointAt,
  at as __string_at,
  indexOf as __string_indexOf,
  lastIndexOf as __string_lastIndexOf,
  includes as __string_includes,
  startsWith as __string_startsWith,
  endsWith as __string_endsWith,
  slice as __string_slice,
  substring as __string_substring,
  toUpperCase as __string_toUpperCase,
  toLowerCase as __string_toLowerCase,
  trim as __string_trim,
  trimStart as __string_trimStart,
  trimEnd as __string_trimEnd,
  padStart as __string_padStart,
  padEnd as __string_padEnd,
  repeat as __string_repeat,
  compare as __string_compare,
  encodeUri as __string_encodeUri,
  decodeUri as __string_decodeUri,
} from "native:string";

/** `value` converted to a string. */
function String<T>(value: T): string {
  return `${value}`;
}

/** `String(...values)`, where `String` is a value. */
function __builtin_String(...values: any[]): string {
  return values.length === 0 ? "" : String(values[0]);
}

namespace String {
  /**
   * The raw text of a template literal with `substitutions` in its gaps
   * (used as a tag: ``String.raw`C:\dir\${name}` ``).
   */
  export function raw(
    template: TemplateStringsArray | { raw: readonly string[] },
    ...substitutions: unknown[]
  ): string {
    const parts: readonly string[] = template.raw;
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

/** The UTF-16 code unit at `pos` as a string (`""` out of range). */
String.prototype.charAt = function (this: string, pos: number): string {
  return __string_charAt(this, pos);
};

/** The UTF-16 code unit at `index` (`NaN` out of range). */
String.prototype.charCodeAt = function (this: string, index: number): number {
  return __string_charCodeAt(this, index);
};

/** The code point starting at `pos` (`undefined` out of range). */
String.prototype.codePointAt = function (this: string, pos: number): number | undefined {
  const c = __string_codePointAt(this, pos);
  return c === c ? c : undefined;
};

/** The UTF-16 code unit at `index` (negative: from the end) as a string. */
String.prototype.at = function (this: string, index: number): string | undefined {
  return __string_at(this, index);
};

/** The first index of `searchString` from `position` (`-1`: none). */
String.prototype.indexOf = function (
  this: string,
  searchString: string,
  position: number = 0,
): number {
  return __string_indexOf(this, searchString, position);
};

/** The last index of `searchString` at or before `position` (`-1`: none). */
String.prototype.lastIndexOf = function (
  this: string,
  searchString: string,
  position: number = Infinity,
): number {
  return __string_lastIndexOf(this, searchString, position);
};

/** Whether `searchString` occurs at or after `position`. */
String.prototype.includes = function (
  this: string,
  searchString: string,
  position: number = 0,
): boolean {
  return __string_includes(this, searchString, position);
};

/** Whether `searchString` occurs at `position`. */
String.prototype.startsWith = function (
  this: string,
  searchString: string,
  position: number = 0,
): boolean {
  return __string_startsWith(this, searchString, position);
};

/** Whether `searchString` ends at `endPosition`. */
String.prototype.endsWith = function (
  this: string,
  searchString: string,
  endPosition: number = Infinity,
): boolean {
  return __string_endsWith(this, searchString, endPosition);
};

/** The part from `start` to before `end` (negative: from the end). */
String.prototype.slice = function (this: string, start: number = 0, end: number = Infinity): string {
  return __string_slice(this, start, end);
};

/** The part between `start` and `end` (either order, clamped to the string). */
String.prototype.substring = function (this: string, start: number, end: number = Infinity): string {
  return __string_substring(this, start, end);
};

/** The string in upper case. */
String.prototype.toUpperCase = function (this: string): string {
  return __string_toUpperCase(this);
};

/** The string in lower case. */
String.prototype.toLowerCase = function (this: string): string {
  return __string_toLowerCase(this);
};

/** The string in upper case, as `toUpperCase`: in every language. */
String.prototype.toLocaleUpperCase = function (this: string, _locales?: string | readonly string[]): string {
  return __string_toUpperCase(this);
};

/** The string in lower case, as `toLowerCase`: in every language. */
String.prototype.toLocaleLowerCase = function (this: string, _locales?: string | readonly string[]): string {
  return __string_toLowerCase(this);
};

/** The string without leading and trailing white space. */
String.prototype.trim = function (this: string): string {
  return __string_trim(this);
};

/** The string without leading white space. */
String.prototype.trimStart = function (this: string): string {
  return __string_trimStart(this);
};

/** The string without trailing white space. */
String.prototype.trimEnd = function (this: string): string {
  return __string_trimEnd(this);
};

/** The string without leading white space (as `trimStart`). */
String.prototype.trimLeft = function (this: string): string {
  return __string_trimStart(this);
};

/** The string without trailing white space (as `trimEnd`). */
String.prototype.trimRight = function (this: string): string {
  return __string_trimEnd(this);
};

/** The string padded at the start with `fillString` to `maxLength`. */
String.prototype.padStart = function (
  this: string,
  maxLength: number,
  fillString: string = " ",
): string {
  return __string_padStart(this, maxLength, fillString);
};

/** The string padded at the end with `fillString` to `maxLength`. */
String.prototype.padEnd = function (
  this: string,
  maxLength: number,
  fillString: string = " ",
): string {
  return __string_padEnd(this, maxLength, fillString);
};

/** The string `count` times (`RangeError` for a negative or infinite count). */
String.prototype.repeat = function (this: string, count: number): string {
  return __string_repeat(this, count);
};

/** The string followed by `strings`. */
String.prototype.concat = function (this: string, ...strings: string[]): string {
  let s = this;
  for (const x of strings) {
    s += x;
  }
  return s;
};

/** The string itself. */
String.prototype.toString = function (this: string): string {
  return this;
};

/** The string itself. */
String.prototype.valueOf = function (this: string): string {
  return this;
};

/**
 * A generator of the code points, as strings: what makes a string an
 * `Iterable<string>` (`for...of` over a string does not call it).
 */
String.prototype[Symbol.iterator] = function* (this: string): Generator<string> {
  ("String Iterator");
  for (const c of this) {
    yield c;
  }
};

/** `s`, unless it is `undefined`: the text was malformed. */
function __uriResult(s: string | undefined): string {
  if (s === undefined) {
    throw new URIError("URI malformed");
  }
  return s;
}

/** `uriComponent` with all but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as `%XX` escapes of their UTF-8 bytes. */
function encodeURIComponent(uriComponent: string | number | boolean): string {
  return __uriResult(__string_encodeUri(`${uriComponent}`, true));
}

/** `uri` with all but letters, digits and `- _ . ! ~ * ' ( ) ; , / ? : @ & = + $ #` as `%XX` escapes. */
function encodeURI(uri: string): string {
  return __uriResult(__string_encodeUri(uri, false));
}

/** `encodedURIComponent` with its `%XX` escapes decoded (a `URIError` if malformed). */
function decodeURIComponent(encodedURIComponent: string): string {
  return __uriResult(__string_decodeUri(encodedURIComponent, true));
}

/** `encodedURI` with its `%XX` escapes decoded, but those of `; / ? : @ & = + $ , #`. */
function decodeURI(encodedURI: string): string {
  return __uriResult(__string_decodeUri(encodedURI, false));
}
