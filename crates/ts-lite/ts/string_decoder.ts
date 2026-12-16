/**
 * Streaming binary-to-string decoder preserving incomplete multi-byte
 * character sequences across chunks via `string_decoder`.
 *
 * @example
 * ```ts
 * import { StringDecoder } from "string_decoder";
 * import { Buffer } from "buffer";
 *
 * const decoder = new StringDecoder("utf8");
 * const part1 = decoder.write(Buffer.from([0xe2, 0x82])); // ""
 * const part2 = decoder.end(Buffer.from([0xac]));         // "€"
 * ```
 *
 * @module
 */

import { Buffer } from "buffer";

function utf8ExpectedLen(firstByte: number): number {
  if ((firstByte & 0x80) === 0) return 1;
  if ((firstByte & 0xe0) === 0xc0) return 2;
  if ((firstByte & 0xf0) === 0xe0) return 3;
  if ((firstByte & 0xf8) === 0xf0) return 4;
  return 1;
}

/**
 * Decodes {@link Buffer} chunks into strings while buffering trailing
 * incomplete multi-byte sequences (UTF-8, UTF-16LE, or Base64) until the
 * remaining bytes arrive in subsequent {@link StringDecoder.write} or
 * {@link StringDecoder.end} calls.
 *
 * @example
 * ```ts
 * import { StringDecoder } from "string_decoder";
 * import { Buffer } from "buffer";
 *
 * const decoder = new StringDecoder("utf8");
 * const a = decoder.write(Buffer.from([0xc2]));
 * const b = decoder.write(Buffer.from([0xa2])); // "¢"
 * const rest = decoder.end();
 * ```
 */
export class StringDecoder {
  /** Normalized character encoding used by this decoder (e.g. `"utf8"`, `"utf16le"`, `"base64"`). */
  encoding: string = "utf8";
  _pending: u8[] = [];

  /**
   * Creates a new {@link StringDecoder} for the specified character encoding.
   *
   * Encoding names are matched case-insensitively and normalized onto
   * {@link StringDecoder.encoding}:
   * - `"utf8"`, `"utf-8"` -> `"utf8"` (default)
   * - `"utf16le"`, `"utf-16le"`, `"ucs2"`, `"ucs-2"` -> `"utf16le"`
   * - `"base64"` -> `"base64"`
   * - `"latin1"`, `"binary"` -> `"latin1"`
   * - `"ascii"` -> `"ascii"`
   * - `"hex"` -> `"hex"`
   *
   * @param encoding - Character encoding name. Defaults to `"utf8"`.
   * @throws {TypeError} If `encoding` is not one of the supported encoding names.
   *
   * @example
   * ```ts
   * import { StringDecoder } from "string_decoder";
   *
   * const utf8 = new StringDecoder();          // utf8.encoding === "utf8"
   * const utf16 = new StringDecoder("utf-16le"); // utf16.encoding === "utf16le"
   * ```
   */
  constructor(encoding?: string) {
    const enc = encoding !== undefined ? encoding.toLowerCase() : "utf8";
    if (enc === "utf-8" || enc === "utf8") {
      this.encoding = "utf8";
    } else if (enc === "utf-16le" || enc === "utf16le" || enc === "ucs2" || enc === "ucs-2") {
      this.encoding = "utf16le";
    } else if (enc === "base64") {
      this.encoding = "base64";
    } else if (enc === "latin1" || enc === "binary") {
      this.encoding = "latin1";
    } else if (enc === "ascii") {
      this.encoding = "ascii";
    } else if (enc === "hex") {
      this.encoding = "hex";
    } else {
      throw new TypeError(`Unknown encoding: ${encoding}`);
    }
    this._pending = [];
  }

  /**
   * Decodes `buffer` into a string while holding back any trailing incomplete
   * multi-byte sequence so it can be combined with the next chunk:
   * - `"utf8"`: retains up to 3 trailing bytes belonging to an incomplete 2–4 byte UTF-8 character.
   * - `"utf16le"`: retains a single trailing odd byte until the next byte arrives.
   * - `"base64"`: retains 1 or 2 trailing bytes (`length % 3`) to avoid premature `=` padding.
   * - `"latin1"`, `"ascii"`, `"hex"`: decodes every byte immediately with no buffering.
   *
   * If `buffer` is a `string`, it is converted to UTF-8 bytes first. Empty
   * inputs return `""` without disturbing pending bytes.
   *
   * @param buffer - Input bytes as a {@link Buffer} or UTF-8 string.
   * @returns The decoded string for all complete characters available so far (may be `""`).
   *
   * @example
   * ```ts
   * import { StringDecoder } from "string_decoder";
   * import { Buffer } from "buffer";
   *
   * const decoder = new StringDecoder("utf8");
   * // Euro sign "€" is 3 UTF-8 bytes: 0xE2 0x82 0xAC
   * decoder.write(Buffer.from([0xe2]));       // ""
   * decoder.write(Buffer.from([0x82]));       // ""
   * decoder.write(Buffer.from([0xac, 0x21])); // "€!"
   * ```
   */
  write(buffer: Buffer | string): string {
    const input = typeof buffer === "string" ? Buffer.from(buffer, "utf8") : buffer;
    if (input.length === 0) return "";
    const combined: u8[] = [];
    for (let i: i32 = 0; i < this._pending.length; i++) {
      combined.push(this._pending[i]);
    }
    const raw = input._raw();
    for (let i: i32 = 0; i < raw.length; i++) {
      combined.push(raw[i]);
    }
    this._pending = [];

    if (this.encoding === "utf8") {
      // Find trailing incomplete UTF-8 sequence (at most 3 bytes).
      const len = f64(combined.length);
      let cut = len;
      let back = 1;
      while (back <= 3 && len - back >= 0) {
        const b = f64(combined[i32(len - back)]);
        if ((b & 0xc0) !== 0x80) {
          const need = utf8ExpectedLen(b);
          if (need > back) {
            cut = len - back;
          }
          break;
        }
        back++;
      }
      for (let i = i32(cut); i < combined.length; i++) {
        this._pending.push(combined[i]);
      }
      if (cut === 0) return "";
      const emit: u8[] = [];
      for (let i: i32 = 0; i < i32(cut); i++) {
        emit.push(combined[i]);
      }
      return new Buffer(emit).toString("utf8");
    }

    if (this.encoding === "utf16le") {
      const len = combined.length;
      if (len % 2 !== 0) {
        this._pending.push(combined[len - 1]);
        const emit: u8[] = [];
        for (let i: i32 = 0; i < len - 1; i++) emit.push(combined[i]);
        return new Buffer(emit).toString("utf16le");
      }
      return new Buffer(combined).toString("utf16le");
    }

    if (this.encoding === "base64") {
      const rem = combined.length % 3;
      const cut = combined.length - rem;
      for (let i: i32 = cut; i < combined.length; i++) {
        this._pending.push(combined[i]);
      }
      if (cut === 0) return "";
      const emit: u8[] = [];
      for (let i: i32 = 0; i < cut; i++) emit.push(combined[i]);
      return new Buffer(emit).toString("base64");
    }

    return new Buffer(combined).toString(this.encoding);
  }

  /**
   * Flushes any buffered trailing bytes as a decoded string and resets the
   * internal pending buffer, optionally decoding one final `buffer` chunk via
   * {@link StringDecoder.write} first.
   *
   * For `"utf8"`, any incomplete trailing byte sequence is decoded as
   * replacement characters (`U+FFFD`). For `"base64"`, remaining 1–2 bytes
   * are emitted with standard `=` padding. After `end()` returns, the decoder
   * has no pending bytes and can be reused for a new stream.
   *
   * @param buffer - Optional final chunk to decode before flushing pending bytes.
   * @returns The remaining decoded text, or `""` if nothing was buffered.
   *
   * @example
   * ```ts
   * import { StringDecoder } from "string_decoder";
   * import { Buffer } from "buffer";
   *
   * const b64 = new StringDecoder("base64");
   * const first = b64.write(Buffer.from("abcd")); // "YWJj" (buffers "d")
   * const last = b64.end();                        // "ZA=="
   * ```
   */
  end(buffer?: Buffer | string): string {
    let out = "";
    if (buffer !== undefined) {
      out += this.write(buffer);
    }
    if (this._pending.length > 0) {
      const rest = new Buffer(this._pending);
      this._pending = [];
      out += rest.toString(this.encoding);
    }
    return out;
  }
}

/** Default export containing {@link StringDecoder}. */
export default {
  StringDecoder,
};
