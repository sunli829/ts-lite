/**
 * Convenience helpers for consuming a {@link Readable} stream into a
 * {@link Buffer}, UTF-8 string, or parsed JSON value via `stream/consumers`.
 *
 * @example
 * ```ts
 * import { Readable } from "stream";
 * import { json } from "stream/consumers";
 *
 * const data = await json(Readable.from(['{"ok":true}']));
 * ```
 *
 * @module
 */

import { Buffer } from "buffer";
import { Readable } from "stream";

/**
 * Consumes all chunks emitted by `stream` and concatenates them into a single
 * {@link Buffer}.
 *
 * Attaching a `"data"` listener places `stream` into flowing mode until it
 * emits `"end"`. {@link Buffer} chunks are appended directly without copying,
 * while non-{@link Buffer} chunks are converted to strings and encoded as
 * UTF-8. Resolves to an empty {@link Buffer} if the stream ends without
 * emitting any chunks, and rejects if `stream` emits an `"error"` event.
 *
 * @param stream - The readable stream to consume.
 * @returns A promise resolving to a {@link Buffer} containing all streamed bytes.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 * import { Readable } from "stream";
 * import { buffer } from "stream/consumers";
 *
 * const src = Readable.from([Buffer.from("foo"), Buffer.from("bar")]);
 * const combined = await buffer(src);
 * console.log(combined.toString("utf8")); // "foobar"
 * ```
 */
export function buffer(stream: Readable): Promise<Buffer> {
  return new Promise<Buffer>((resolve, reject) => {
    const chunks: Buffer[] = [];
    stream.on("data", (chunk: unknown) => {
      if (chunk instanceof Buffer) {
        chunks.push(chunk);
      } else {
        chunks.push(Buffer.from(String(chunk), "utf8"));
      }
    });
    stream.on("error", (err: Error) => {
      reject(err);
    });
    stream.on("end", () => {
      resolve(Buffer.concat(chunks));
    });
  });
}

/**
 * Consumes `stream` to completion and decodes its concatenated bytes as a
 * UTF-8 string.
 *
 * Because all chunks are buffered via {@link buffer} before decoding,
 * multi-byte UTF-8 characters split across chunk boundaries are decoded
 * accurately. Rejects if `stream` emits an `"error"` event.
 *
 * @param stream - The readable stream to consume.
 * @returns A promise resolving to the decoded UTF-8 string.
 *
 * @example
 * ```ts
 * import { Buffer } from "buffer";
 * import { Readable } from "stream";
 * import { text } from "stream/consumers";
 *
 * const src = Readable.from([Buffer.from("hello "), Buffer.from("world")]);
 * const result = await text(src); // "hello world"
 * ```
 */
export async function text(stream: Readable): Promise<string> {
  const buf = await buffer(stream);
  return buf.toString("utf8");
}

/**
 * Consumes `stream` as UTF-8 text via {@link text} and parses the result with
 * `JSON.parse`.
 *
 * Rejects if `stream` emits an `"error"` event or if the collected text is not
 * valid JSON (rejecting with a `SyntaxError`).
 *
 * @param stream - The readable stream containing UTF-8 encoded JSON text.
 * @returns A promise resolving to the parsed JSON value.
 *
 * @example
 * ```ts
 * import { Readable } from "stream";
 * import { json } from "stream/consumers";
 *
 * const src = Readable.from(['{"name":"ts-lite",', '"version":1}']);
 * const parsed = await json<{ name: string; version: number }>(src);
 * ```
 */
export async function json<T = unknown>(stream: Readable): Promise<T> {
  const s = await text(stream);
  return JSON.parse<T>(s);
}

/** Default export bundling {@link buffer}, {@link text}, and {@link json}. */
export default {
  buffer,
  text,
  json,
};
