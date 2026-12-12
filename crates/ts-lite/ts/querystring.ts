/**
 * URL query string parsing, serialization, and percent-encoding utilities.
 *
 * Mirrors Node.js `querystring` for encoding and decoding `key=value&...`
 * strings using custom or default separators.
 *
 * @example
 * ```ts
 * import { parse, stringify } from "tsl:querystring";
 *
 * const params = parse("foo=bar&tag=a&tag=b"); // { foo: "bar", tag: ["a", "b"] }
 * const qs = stringify({ foo: "bar", page: 2 }); // "foo=bar&page=2"
 * ```
 *
 * @module
 */
import * as _core from "host:tsl_std_core";

function hexDigit(ch: number): number {
  if (ch >= 48 && ch <= 57) return ch - 48;
  if (ch >= 65 && ch <= 70) return ch - 55;
  if (ch >= 97 && ch <= 102) return ch - 87;
  return -1;
}

/**
 * Percent-encodes a string for safe inclusion in a URL query string.
 *
 * Leaves ASCII alphanumerics and `! ' ( ) * - . _ ~` unescaped and encodes all
 * other UTF-8 bytes as uppercase `%XX` sequences.
 *
 * @param str - Input string to percent-encode.
 * @returns The percent-encoded string.
 */
export function escape(str: string): string {
  const bytes = _core.strToBytes(str, "utf8");
  const hex = "0123456789ABCDEF";
  let out = "";
  for (let i: i32 = 0; i < bytes.length; i++) {
    const b = f64(bytes[i]);
    if (
      (b >= 0x41 && b <= 0x5a) ||
      (b >= 0x61 && b <= 0x7a) ||
      (b >= 0x30 && b <= 0x39) ||
      b === 0x21 ||
      b === 0x27 ||
      b === 0x28 ||
      b === 0x29 ||
      b === 0x2a ||
      b === 0x2d ||
      b === 0x2e ||
      b === 0x5f ||
      b === 0x7e
    ) {
      out += String.fromCharCode(b);
    } else {
      out += "%" + hex[i32(Math.trunc(b / 16))] + hex[i32(b % 16)];
    }
  }
  return out;
}

/**
 * Decodes a percent-encoded query string component back into a UTF-8 string.
 *
 * Converts `+` characters to ASCII spaces (`0x20`) and valid `%XX` hexadecimal
 * escapes to their corresponding bytes.
 *
 * @param str - Percent-encoded string to decode.
 * @returns The decoded UTF-8 string.
 */
export function unescape(str: string): string {
  const bytes: u8[] = [];
  let i = 0;
  while (i < str.length) {
    const ch = str.charCodeAt(i);
    if (ch === 43) {
      bytes.push(u8(32));
      i++;
    } else if (ch === 37 && i + 2 < str.length) {
      const hi = hexDigit(str.charCodeAt(i + 1));
      const lo = hexDigit(str.charCodeAt(i + 2));
      if (hi >= 0 && lo >= 0) {
        bytes.push(u8(hi * 16 + lo));
        i += 3;
        continue;
      }
      bytes.push(u8(37));
      i++;
    } else {
      const sub = _core.strToBytes(str[i], "utf8");
      for (let j: i32 = 0; j < sub.length; j++) {
        bytes.push(sub[j]);
      }
      i++;
    }
  }
  return _core.bytesToStr(bytes, "utf8");
}

/**
 * Parses a URL query string into a plain object mapping keys to values.
 *
 * Repeated keys are collected into a `string[]`; single occurrences map to a `string`.
 *
 * @param str - Query string to parse (without a leading `?`).
 * @param sep - Substring separating key-value pairs. Defaults to `"&"`.
 * @param eq - Substring separating keys and values. Defaults to `"="`.
 * @returns An object mapping decoded parameter names to decoded string values or arrays of values.
 * @example
 * ```ts
 * parse("a=1&b=2&b=3"); // { a: "1", b: ["2", "3"] }
 * ```
 */
export function parse(
  str: string,
  sep?: string,
  eq?: string
): Record<string, string | string[]> {
  const separator = sep !== undefined && sep.length > 0 ? sep : "&";
  const equals = eq !== undefined && eq.length > 0 ? eq : "=";
  const out: Record<string, string | string[]> = {};
  if (str.length === 0) return out;
  const parts = str.split(separator);
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
    if (part.length === 0) continue;
    const idx = part.indexOf(equals);
    let k: string;
    let v: string;
    if (idx === -1) {
      k = unescape(part);
      v = "";
    } else {
      k = unescape(part.slice(0, idx));
      v = unescape(part.slice(idx + equals.length));
    }
    const existing = out[k];
    if (existing === undefined) {
      out[k] = v;
    } else if (Array.isArray(existing)) {
      existing.push(v);
    } else {
      out[k] = [existing, v];
    }
  }
  return out;
}

/**
 * Serializes an object of key-value pairs into a URL query string.
 *
 * String, number, and boolean values are percent-encoded; arrays emit one
 * `key=value` pair per element; unsupported value types serialize as empty values.
 *
 * @param obj - Record of keys and values to serialize.
 * @param sep - Substring used to join key-value pairs. Defaults to `"&"`.
 * @param eq - Substring used between keys and values. Defaults to `"="`.
 * @returns The encoded query string.
 * @example
 * ```ts
 * stringify({ q: "hello world", tag: ["ts", "lite"] });
 * // "q=hello%20world&tag=ts&tag=lite"
 * ```
 */
export function stringify(
  obj: Record<string, any>,
  sep?: string,
  eq?: string
): string {
  const separator = sep !== undefined ? sep : "&";
  const equals = eq !== undefined ? eq : "=";
  const ks = Object.keys(obj);
  const parts: string[] = [];
  for (let i = 0; i < ks.length; i++) {
    const k = ks[i];
    const ek = escape(k);
    const val: any = obj[k];
    const isArr = Array.isArray(val);
    if (isArr) {
      const n: number = val.length;
      for (let j = 0; j < n; j++) {
        const item: any = val[j];
        const s =
          typeof item === "string" ||
          typeof item === "number" ||
          typeof item === "boolean"
            ? String(item)
            : "";
        parts.push(`${ek}${equals}${escape(s)}`);
      }
    } else if (
      typeof val === "string" ||
      typeof val === "number" ||
      typeof val === "boolean"
    ) {
      parts.push(`${ek}${equals}${escape(String(val))}`);
    } else {
      parts.push(`${ek}${equals}`);
    }
  }
  return parts.join(separator);
}

/** Alias for {@link stringify}. */
export const encode = stringify;
/** Alias for {@link parse}. */
export const decode = parse;

/** Default export containing all query string utilities. */
export default {
  parse,
  stringify,
  escape,
  unescape,
  encode,
  decode,
};
