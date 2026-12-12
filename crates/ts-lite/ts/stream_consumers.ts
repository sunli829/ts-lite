/**
 * Convenience helpers for consuming a {@link Readable} stream into a
 * {@link Buffer}, UTF-8 string, or parsed JSON value via `tsl:stream/consumers`.
 *
 * @example
 * ```ts
 * import { Readable } from "tsl:stream";
 * import { json } from "tsl:stream/consumers";
 *
 * const data = await json(Readable.from(['{"ok":true}']));
 * ```
 *
 * @module
 */

import { Buffer } from "tsl:buffer";
import { Readable } from "tsl:stream";

/**
 * Consumes all chunks emitted by `stream` and concatenates them into a single
 * {@link Buffer}.
 *
 * Non-{@link Buffer} chunks are converted to UTF-8 strings before buffering.
 * Rejects if `stream` emits an `"error"` event.
 *
 * @param stream - The readable stream to consume.
 * @returns A promise resolving to a {@link Buffer} containing all streamed bytes.
 */
export function buffer(stream: Readable): Promise<Buffer> {
  return new Promise<Buffer>((resolve, reject) => {
    const chunks: Buffer[] = [];
    stream.on("data", (chunk: any) => {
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
 * Consumes `stream` to completion and decodes its contents as a UTF-8 string.
 *
 * @param stream - The readable stream to consume.
 * @returns A promise resolving to the decoded UTF-8 string.
 */
export async function text(stream: Readable): Promise<string> {
  const buf = await buffer(stream);
  return buf.toString("utf8");
}

/**
 * Consumes `stream` as UTF-8 text and parses the result with `JSON.parse`.
 *
 * Rejects if the stream emits an error or if the collected text is not valid JSON.
 *
 * @param stream - The readable stream containing UTF-8 encoded JSON text.
 * @returns A promise resolving to the parsed JSON value.
 */
export async function json(stream: Readable): Promise<any> {
  const s = await text(stream);
  return JSON.parse(s);
}

/** Default export bundling {@link buffer}, {@link text}, and {@link json}. */
export default {
  buffer,
  text,
  json,
};
