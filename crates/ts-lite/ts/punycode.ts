/**
 * Punycode and Internationalized Domain Name (IDNA) conversion utilities.
 *
 * Converts Unicode domain names and labels to and from their ASCII-compatible
 * Punycode representations.
 *
 * @example
 * ```ts
 * import { toASCII, toUnicode } from "tsl:punycode";
 *
 * const ascii = toASCII("bücher.example"); // "xn--bcher-kva.example"
 * const unicode = toUnicode(ascii);        // "bücher.example"
 * ```
 *
 * @module
 */
import * as _core from "host:tsl_std_core";

/**
 * Converts a Unicode domain name into its ASCII-compatible (Punycode/IDNA) form.
 *
 * @param domain - Unicode domain name to convert.
 * @returns The ASCII representation of the domain.
 * @example
 * ```ts
 * toASCII("mañana.com"); // "xn--maana-pta.com"
 * ```
 */
export function toASCII(domain: string): string {
  return _core.domainToAscii(domain);
}

/**
 * Converts a Punycode ASCII domain name back into its Unicode representation.
 *
 * @param domain - ASCII/Punycode domain name to convert.
 * @returns The Unicode representation of the domain.
 * @example
 * ```ts
 * toUnicode("xn--maana-pta.com"); // "mañana.com"
 * ```
 */
export function toUnicode(domain: string): string {
  return _core.domainToUnicode(domain);
}

/**
 * Encodes a Unicode label string into a Punycode ASCII string (without the `xn--` prefix).
 *
 * @param input - Unicode string to encode.
 * @returns The Punycode-encoded ASCII string.
 */
export function encode(input: string): string {
  const ascii = _core.domainToAscii(input);
  return ascii.startsWith("xn--") ? ascii.slice(4) : ascii;
}

/**
 * Decodes a Punycode ASCII string (without the `xn--` prefix) back to Unicode.
 *
 * @param input - Punycode-encoded ASCII string to decode.
 * @returns The decoded Unicode string.
 */
export function decode(input: string): string {
  return _core.domainToUnicode("xn--" + input);
}

/** Default export exposing all Punycode conversion functions. */
export default {
  toASCII,
  toUnicode,
  encode,
  decode,
};
