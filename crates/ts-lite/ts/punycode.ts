/**
 * Punycode and Internationalized Domain Name (IDNA) conversion utilities.
 *
 * Converts Unicode domain names and labels to and from their ASCII-compatible
 * Punycode representations.
 *
 * @example
 * ```ts
 * import { toASCII, toUnicode } from "punycode";
 *
 * const ascii = toASCII("bücher.example"); // "xn--bcher-kva.example"
 * const unicode = toUnicode(ascii);        // "bücher.example"
 * ```
 *
 * @module
 */
import * as _core from "native:core";

/**
 * Converts a Unicode domain name into its ASCII-compatible (Punycode/IDNA) form.
 *
 * Each dot-separated label containing non-ASCII characters is Punycode-encoded
 * and prefixed with `xn--`; pure ASCII labels are normalized and preserved as-is.
 *
 * @param domain - Unicode domain name to convert (e.g. `"mañana.com"`).
 * @returns The ASCII-compatible representation of the domain.
 * @example
 * ```ts
 * import { toASCII } from "punycode";
 *
 * toASCII("mañana.com");     // "xn--maana-pta.com"
 * toASCII("bücher.example"); // "xn--bcher-kva.example"
 * toASCII("example.com");    // "example.com"
 * ```
 */
export function toASCII(domain: string): string {
  return _core.domainToAscii(domain);
}

/**
 * Converts a Punycode ASCII domain name back into its Unicode representation.
 *
 * Labels starting with `xn--` are decoded to Unicode; plain ASCII labels are
 * returned unchanged.
 *
 * @param domain - ASCII/Punycode domain name to convert (e.g. `"xn--maana-pta.com"`).
 * @returns The decoded Unicode representation of the domain.
 * @example
 * ```ts
 * import { toUnicode } from "punycode";
 *
 * toUnicode("xn--maana-pta.com");     // "mañana.com"
 * toUnicode("xn--bcher-kva.example"); // "bücher.example"
 * ```
 */
export function toUnicode(domain: string): string {
  return _core.domainToUnicode(domain);
}

/**
 * Encodes a single Unicode label string into a Punycode ASCII string without
 * the `xn--` ACE prefix.
 *
 * If the input consists solely of ASCII characters, it is returned without an
 * `xn--` prefix. For full multi-label domain names, use {@link toASCII}.
 *
 * @param input - Unicode label string to encode.
 * @returns The Punycode-encoded ASCII string (without `xn--`).
 * @example
 * ```ts
 * import { encode } from "punycode";
 *
 * encode("mañana"); // "maana-pta"
 * encode("bücher"); // "bcher-kva"
 * ```
 */
export function encode(input: string): string {
  const ascii = _core.domainToAscii(input);
  return ascii.startsWith("xn--") ? ascii.slice(4) : ascii;
}

/**
 * Decodes a Punycode ASCII label string (without the `xn--` ACE prefix) back
 * to its Unicode representation.
 *
 * Internally prepends `"xn--"` before invoking IDNA decoding. For full
 * multi-label domain names that already include `xn--`, use {@link toUnicode}.
 *
 * @param input - Punycode-encoded ASCII string (without `xn--`) to decode.
 * @returns The decoded Unicode string.
 * @example
 * ```ts
 * import { decode } from "punycode";
 *
 * decode("maana-pta"); // "mañana"
 * decode("bcher-kva"); // "bücher"
 * ```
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
