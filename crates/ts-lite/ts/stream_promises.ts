/**
 * Promise-based stream lifecycle and piping utilities for `stream/promises`.
 *
 * Wraps the callback-based `finished` and `pipeline` helpers from `stream`
 * in `Promise`-returning functions suitable for `async`/`await`.
 *
 * @example
 * ```ts
 * import { Readable, Writable } from "stream";
 * import { pipeline } from "stream/promises";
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

import { finished as _finished, pipeline as _pipeline, Stream, Readable, Writable, Transform } from "stream";

/**
 * Returns a promise that resolves when `stream` finishes, ends, or closes, and
 * rejects if `stream` emits an `"error"` event first.
 *
 * Useful for awaiting stream completion in `async` functions without manually
 * wiring `"finish"`, `"end"`, `"close"`, and `"error"` listeners. Only the
 * first terminal event settles the returned promise.
 *
 * @param stream - A readable, writable, duplex, or transform stream to observe.
 * @returns A promise that resolves once the stream has completed, or rejects on error.
 *
 * @example
 * ```ts
 * import { Writable } from "stream";
 * import { finished } from "stream/promises";
 *
 * const out: string[] = [];
 * const ws = new Writable({
 *   write(chunk, _enc, cb) { out.push(String(chunk)); cb(); },
 * });
 * ws.write("a");
 * ws.end("b");
 * await finished(ws); // out === ["a", "b"]
 * ```
 */
export function finished(stream: Stream): Promise<void> {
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
 * Pipes a sequence of streams together in order via `.pipe()` and returns a
 * promise that resolves when the final stream finishes or rejects if any
 * stream in the chain forwards an `"error"` event.
 *
 * Rejects immediately with a {@link TypeError} if fewer than two streams are
 * supplied.
 *
 * @param streams - Two or more streams (source, optional intermediate transforms, and destination).
 * @returns A promise that settles when the pipeline completes or encounters an error.
 *
 * @example
 * ```ts
 * import { Readable, Transform, Writable } from "stream";
 * import { pipeline } from "stream/promises";
 *
 * const out: string[] = [];
 * const src = Readable.from(["foo", "bar"]);
 * const upper = new Transform({
 *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
 * });
 * const dst = new Writable({
 *   write(chunk, _enc, cb) { out.push(String(chunk)); cb(); },
 * });
 * await pipeline(src, upper, dst); // out === ["FOO", "BAR"]
 * ```
 */
export function pipeline(...streams: Stream[]): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (streams.length < 2) {
      reject(new TypeError("pipeline requires at least two streams"));
      return;
    }
    let cur: Stream = streams[0];
    for (let i = 1; i < streams.length; i++) {
      const next = streams[i];
      if (cur instanceof Readable && next instanceof Writable) {
        cur = cur.pipe(next);
      } else if (cur instanceof Readable && next instanceof Transform) {
        cur = cur.pipe(next);
      } else {
        reject(new TypeError("pipeline: cannot pipe into this argument"));
        return;
      }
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
  finished(stream: Stream): Promise<void> {
    return finished(stream);
  }
  pipeline(...streams: Stream[]): Promise<void> {
    return pipeline(...streams);
  }
}

/** Default export exposing {@link finished} and {@link pipeline}. */
export default new StreamPromises();
