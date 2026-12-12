/**
 * Promise-based stream lifecycle and piping utilities for `tsl:stream/promises`.
 *
 * Wraps the callback-based `finished` and `pipeline` helpers from `tsl:stream`
 * in `Promise`-returning functions suitable for `async`/`await`.
 *
 * @example
 * ```ts
 * import { Readable, Writable } from "tsl:stream";
 * import { pipeline } from "tsl:stream/promises";
 *
 * const chunks: string[] = [];
 * const src = Readable.from(["hello ", "world"]);
 * const dst = new Writable({
 *   write(chunk, _enc, cb) { chunks.push(String(chunk)); cb(); },
 * });
 * await pipeline(src, dst);
 * ```
 *
 * @module
 */

import { finished as _finished, pipeline as _pipeline } from "tsl:stream";

/**
 * Returns a promise that resolves when `stream` finishes, ends, or closes, and
 * rejects if `stream` emits an `"error"` event.
 *
 * @param stream - A readable, writable, or transform stream to observe.
 * @returns A promise that resolves once the stream has completed, or rejects on error.
 */
export function finished(stream: any): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    _finished(stream, (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        reject(err);
      } else {
        resolve(undefined);
      }
    });
  });
}

/**
 * Pipes a sequence of streams together in order and returns a promise that
 * resolves when the final stream finishes or rejects if an error occurs.
 *
 * Rejects with a {@link TypeError} if fewer than two streams are provided.
 *
 * @param streams - Two or more streams to connect via `.pipe()`.
 * @returns A promise that settles when the pipeline completes or fails.
 */
export function pipeline(...streams: any[]): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (streams.length < 2) {
      reject(new TypeError("pipeline requires at least two streams"));
      return;
    }
    let cur: any = streams[0];
    for (let i = 1; i < streams.length; i++) {
      cur = cur.pipe(streams[i]);
    }
    _finished(cur, (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        reject(err);
      } else {
        resolve(undefined);
      }
    });
  });
}

class StreamPromises {
  finished(stream: any): Promise<void> {
    return finished(stream);
  }
  pipeline(...streams: any[]): Promise<void> {
    return pipeline(...streams);
  }
}

/** Default export exposing {@link finished} and {@link pipeline}. */
export default new StreamPromises();
