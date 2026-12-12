/**
 * Node-compatible streaming primitives for `tsl:stream`.
 *
 * Provides {@link Stream}, {@link Readable}, {@link Writable}, {@link Duplex},
 * {@link Transform}, and {@link PassThrough} classes along with the
 * {@link finished} and {@link pipeline} composition helpers.
 *
 * @example
 * ```ts
 * import { Readable, Writable, Transform, pipeline } from "tsl:stream";
 *
 * const src = Readable.from(["hello ", "world"]);
 * const upper = new Transform({
 *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
 * });
 * const out: string[] = [];
 * const dst = new Writable({
 *   write(chunk, _enc, cb) { out.push(String(chunk)); cb(); },
 * });
 * pipeline(src, upper, dst, () => {
 *   // out === ["HELLO ", "WORLD"]
 * });
 * ```
 *
 * @module
 */

import { EventEmitter } from "tsl:events";
import { Buffer } from "tsl:buffer";

/**
 * Base class for all streams in `tsl:stream`, extending {@link EventEmitter}.
 */
export class Stream extends EventEmitter {}

/**
 * Configuration options passed to the {@link Writable} constructor.
 */
export interface WritableOptions {
  /** Buffer threshold in bytes/items before {@link Writable.write} signals backpressure (`false`). Defaults to `16384`. */
  highWaterMark?: number;
  /** Custom implementation of {@link Writable._write} called for each written chunk. */
  write?: (chunk: any, encoding: string, cb: (err?: Error | null) => void) => void;
  /** Custom implementation of {@link Writable._final} called before the `"finish"` event is emitted. */
  final?: (cb: (err?: Error | null) => void) => void;
}

/**
 * Destination stream to which data chunks can be written with backpressure
 * tracking (`"drain"`), completion (`"finish"`), and teardown (`"close"`).
 *
 * @example
 * ```ts
 * import { Writable } from "tsl:stream";
 *
 * const collected: string[] = [];
 * const ws = new Writable({
 *   write(chunk, _enc, cb) {
 *     collected.push(String(chunk));
 *     cb();
 *   },
 * });
 * ws.write("hello");
 * ws.end("!");
 * ```
 */
export class Writable extends Stream {
  /** Whether it is safe to call {@link Writable.write} on this stream. */
  writable: boolean = true;
  /** Whether {@link Writable.end} has been called on this stream. */
  writableEnded: boolean = false;
  /** Whether the `"finish"` event has been emitted. */
  writableFinished: boolean = false;
  /** Configured high-water mark threshold used to signal backpressure. */
  writableHighWaterMark: number = 16384;
  /** Current number of buffered bytes or items awaiting write completion. */
  writableLength: number = 0;
  /** Whether the stream hit its high-water mark and will emit `"drain"` once cleared. */
  writableNeedDrain: boolean = false;
  /** Whether {@link Writable.destroy} has been called on this stream. */
  destroyed: boolean = false;
  _writeFn: ((chunk: any, encoding: string, cb: (err?: Error | null) => void) => void) | null;
  _finalFn: ((cb: (err?: Error | null) => void) => void) | null;

  /**
   * Creates a new {@link Writable} stream.
   *
   * @param options - Optional high-water mark and custom `write` / `final` handlers.
   */
  constructor(options?: WritableOptions) {
    super();
    if (options !== undefined && options.highWaterMark !== undefined) {
      this.writableHighWaterMark = options.highWaterMark;
    }
    this._writeFn =
      options !== undefined && options.write !== undefined ? options.write : null;
    this._finalFn =
      options !== undefined && options.final !== undefined ? options.final : null;
  }

  /**
   * Subclass hook invoked by {@link Writable.write} to process a single chunk.
   *
   * Calls the `write` callback provided in {@link WritableOptions} if present,
   * or invokes `callback(null)` immediately.
   *
   * @param chunk - The chunk being written.
   * @param encoding - Character encoding when `chunk` is a string.
   * @param callback - Must be invoked (with an optional error) when processing finishes.
   */
  _write(chunk: any, encoding: string, callback: (err?: Error | null) => void): void {
    if (this._writeFn !== null) {
      this._writeFn(chunk, encoding, callback);
    } else {
      callback(null);
    }
  }

  /**
   * Subclass hook invoked by {@link Writable.end} before emitting `"finish"`.
   *
   * Calls the `final` callback provided in {@link WritableOptions} if present,
   * or invokes `callback(null)` immediately.
   *
   * @param callback - Must be invoked (with an optional error) once finalization completes.
   */
  _final(callback: (err?: Error | null) => void): void {
    if (this._finalFn !== null) {
      this._finalFn(callback);
    } else {
      callback(null);
    }
  }

  /**
   * Writes a chunk to the stream and returns `false` when buffered length
   * reaches {@link Writable.writableHighWaterMark} to signal backpressure.
   *
   * Emits an `"error"` event if called after the stream has ended or been destroyed.
   *
   * @param chunk - Data chunk to write.
   * @param encodingOrCb - Optional string encoding or completion callback.
   * @param maybeCb - Optional completion callback when `encodingOrCb` is an encoding string.
   * @returns `true` if the stream can accept more data immediately, or `false` to wait for `"drain"`.
   */
  write(chunk: any, encodingOrCb?: any, maybeCb?: any): boolean {
    if (this.writableEnded || this.destroyed) {
      const err = new Error("write after end");
      this.emit("error", err);
      return false;
    }
    let encoding = "utf8";
    let cb: any = null;
    if (typeof encodingOrCb === "string") {
      encoding = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    const chunkLen =
      chunk instanceof Buffer
        ? chunk.length
        : typeof chunk === "string"
          ? chunk.length
          : 1;
    this.writableLength += chunkLen;
    const belowHwm = this.writableLength < this.writableHighWaterMark;
    if (!belowHwm) {
      this.writableNeedDrain = true;
    }
    this._write(chunk, encoding, (err?: Error | null) => {
      this.writableLength = Math.max(0, this.writableLength - chunkLen);
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (this.writableNeedDrain && this.writableLength < this.writableHighWaterMark) {
        this.writableNeedDrain = false;
        Promise.resolve(undefined).then(() => {
          this.emit("drain");
        });
      }
      if (cb !== null) cb(err);
    });
    return belowHwm;
  }

  /**
   * Signals that no more data will be written to this stream, optionally
   * writing one final chunk before invoking {@link Writable._final} and
   * emitting `"finish"`.
   *
   * @param chunkOrCb - Optional final chunk or completion callback.
   * @param encodingOrCb - Optional encoding string or completion callback.
   * @param maybeCb - Optional completion callback when both chunk and encoding are supplied.
   * @returns This {@link Writable} instance for chaining.
   */
  end(chunkOrCb?: any, encodingOrCb?: any, maybeCb?: any): Writable {
    let cb: any = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) cb();
      return this;
    }
    this.writableEnded = true;
    const finish = (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      }
      this.writableFinished = true;
      this.writable = false;
      this.emit("finish");
      if (cb !== null) cb();
    };
    this._final(finish);
    return this;
  }

  /**
   * Destroys the stream, optionally emitting an `"error"` event followed by
   * `"close"`. Subsequent calls are no-ops.
   *
   * @param err - Optional error to emit before `"close"`.
   * @returns This {@link Writable} instance for chaining.
   */
  destroy(err?: Error): Writable {
    if (this.destroyed) return this;
    this.destroyed = true;
    this.writable = false;
    if (err !== undefined) {
      this.emit("error", err);
    }
    this.emit("close");
    return this;
  }
}

/**
 * Source stream from which data chunks can be consumed in paused mode via
 * {@link Readable.read} or in flowing mode via `"data"` events and
 * {@link Readable.pipe}.
 *
 * @example
 * ```ts
 * import { Readable } from "tsl:stream";
 *
 * const rs = Readable.from(["a", "b", "c"]);
 * rs.on("data", (chunk) => console.log(chunk));
 * ```
 */
export class Readable extends Stream {
  /** Whether data can still be read from this stream. */
  readable: boolean = true;
  /** Whether the `"end"` event has been emitted. */
  readableEnded: boolean = false;
  /** Whether {@link Readable.destroy} has been called on this stream. */
  destroyed: boolean = false;
  _buffer: any[] = [];
  _eof: boolean = false;
  _flowing: boolean = false;
  _encoding: string | null = null;
  _readFn: ((size: number) => void) | null;

  /**
   * Creates a new {@link Readable} stream.
   *
   * @param options - Optional configuration with a custom `read(size)` pull implementation.
   */
  constructor(options?: { read?: (size: number) => void }) {
    super();
    this._readFn =
      options !== undefined && options.read !== undefined ? options.read : null;
  }

  /**
   * Creates a {@link Readable} stream pre-populated with all elements from
   * `iterable`, terminated immediately with EOF.
   *
   * @param iterable - Array of chunks to push into the readable stream.
   * @returns A new {@link Readable} yielding each element in order.
   */
  static from(iterable: any[]): Readable {
    const r = new Readable();
    for (let i = 0; i < iterable.length; i++) {
      r._buffer.push(iterable[i]);
    }
    r._eof = true;
    return r;
  }

  /**
   * Sets the character encoding used to convert pushed {@link Buffer} chunks
   * into strings.
   *
   * @param encoding - Encoding name passed to `Buffer.prototype.toString` (e.g. `"utf8"`).
   * @returns This {@link Readable} instance for chaining.
   */
  setEncoding(encoding: string): Readable {
    this._encoding = encoding;
    return this;
  }

  /**
   * Subclass hook invoked when the stream needs more data to satisfy a read
   * or drain operation.
   *
   * Implementations should call {@link Readable.push} with new chunks or
   * `null` to signal EOF.
   *
   * @param size - Advisory number of bytes to read.
   */
  _read(size: number): void {
    if (this._readFn !== null) {
      this._readFn(size);
    }
  }

  /**
   * Appends a chunk to the internal read queue, or signals end-of-stream when
   * `chunk` is `null`.
   *
   * @param chunk - Chunk to enqueue, or `null` to mark EOF.
   * @returns `false` when `chunk` is `null` (EOF), otherwise `true`.
   */
  push(chunk: any): boolean {
    if (chunk === null) {
      this._eof = true;
      if (this._flowing) {
        this._drain();
      }
      return false;
    }
    let val: any = chunk;
    if (this._encoding !== null && val instanceof Buffer) {
      val = val.toString(this._encoding);
    }
    this._buffer.push(val);
    if (this._flowing) {
      this._drain();
    }
    return true;
  }

  /**
   * Pulls and returns the next buffered chunk from the stream, or `null` if no
   * data is available.
   *
   * Emits `"end"` once all buffered chunks have been consumed after EOF.
   *
   * @returns The next chunk, or `null` when empty or ended.
   */
  read(): any {
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    if (this._buffer.length > 0) {
      const item: any = this._buffer.shift();
      if (this._buffer.length === 0 && this._eof && !this.readableEnded) {
        this.readableEnded = true;
        this.readable = false;
        this.emit("end");
      }
      return item;
    }
    if (this._eof && !this.readableEnded) {
      this.readableEnded = true;
      this.readable = false;
      this.emit("end");
    }
    return null;
  }

  _drain(): void {
    if (!this._flowing || this.destroyed) return;
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    while (this._flowing && this._buffer.length > 0 && !this.destroyed) {
      const item: any = this._buffer.shift();
      this.emit("data", item);
    }
    if (this._flowing && this._buffer.length === 0 && this._eof && !this.readableEnded) {
      this.readableEnded = true;
      this.readable = false;
      this.emit("end");
    }
  }

  /**
   * Switches the stream into flowing mode and schedules asynchronous draining
   * of buffered chunks as `"data"` events.
   *
   * @returns This {@link Readable} instance for chaining.
   */
  resume(): Readable {
    this._flowing = true;
    Promise.resolve(undefined).then(() => {
      this._drain();
    });
    return this;
  }

  /**
   * Stops the stream from emitting `"data"` events, returning it to paused mode.
   *
   * @returns This {@link Readable} instance for chaining.
   */
  pause(): Readable {
    this._flowing = false;
    return this;
  }

  /**
   * Returns whether this stream is currently in paused (non-flowing) mode.
   *
   * @returns `true` if paused, `false` if flowing.
   */
  isPaused(): boolean {
    return !this._flowing;
  }

  /**
   * Registers an event listener on the stream. Attaching a `"data"` listener
   * automatically switches the stream into flowing mode via {@link Readable.resume}.
   *
   * @param eventName - Name of the event to listen for (e.g. `"data"`, `"end"`, `"error"`).
   * @param listener - Callback invoked when the event fires.
   * @returns This {@link Readable} instance for chaining.
   */
  on(eventName: string, listener: any): Readable {
    super.on(eventName, listener);
    if (eventName === "data") {
      this.resume();
    }
    return this;
  }

  /**
   * Connects this readable stream to `dest`, forwarding `"data"` chunks to
   * `dest.write`, `"end"` to `dest.end`, and `"error"` to `dest.emit("error", err)`.
   *
   * @param dest - Writable or transform destination stream.
   * @returns The destination stream `dest` to allow chained piping.
   */
  pipe(dest: any): any {
    this.on("data", (chunk: any) => {
      dest.write(chunk, undefined, undefined);
    });
    this.on("end", () => {
      dest.end(undefined, undefined, undefined);
    });
    this.on("error", (err: any) => {
      dest.emit("error", err);
    });
    return dest;
  }

  /**
   * Destroys the stream, stops flowing mode, and optionally emits `"error"`
   * followed by `"close"`. Subsequent calls are no-ops.
   *
   * @param err - Optional error to emit before `"close"`.
   * @returns This {@link Readable} instance for chaining.
   */
  destroy(err?: Error): Readable {
    if (this.destroyed) return this;
    this.destroyed = true;
    this.readable = false;
    this._flowing = false;
    if (err !== undefined) {
      this.emit("error", err);
    }
    this.emit("close");
    return this;
  }
}

/**
 * Duplex stream whose output is computed from its input via
 * {@link Transform._transform} and {@link Transform._flush}.
 *
 * @example
 * ```ts
 * import { Transform } from "tsl:stream";
 *
 * const trim = new Transform({
 *   transform(chunk, _enc, cb) {
 *     cb(null, String(chunk).trim());
 *   },
 * });
 * ```
 */
export class Transform extends Readable {
  /** Whether the writable side still accepts chunks. */
  writable: boolean = true;
  /** Whether {@link Transform.end} has been called on this stream. */
  writableEnded: boolean = false;
  /** Whether the writable side has emitted `"finish"`. */
  writableFinished: boolean = false;
  _transformFn: ((chunk: any, encoding: string, cb: (err?: Error | null, data?: any) => void) => void) | null;
  _flushFn: ((cb: (err?: Error | null, data?: any) => void) => void) | null;

  /**
   * Creates a new {@link Transform} stream.
   *
   * @param options - Optional custom `transform` and `flush` handlers.
   */
  constructor(options?: {
    transform?: (chunk: any, encoding: string, cb: (err?: Error | null, data?: any) => void) => void;
    flush?: (cb: (err?: Error | null, data?: any) => void) => void;
  }) {
    super();
    this._transformFn =
      options !== undefined && options.transform !== undefined
        ? options.transform
        : null;
    this._flushFn =
      options !== undefined && options.flush !== undefined ? options.flush : null;
  }

  /**
   * Subclass hook invoked for each written chunk to produce transformed output.
   *
   * Defaults to passing `chunk` through unchanged when no `transform` option
   * was supplied.
   *
   * @param chunk - Incoming chunk written to the stream.
   * @param encoding - Encoding name when `chunk` is a string.
   * @param callback - Callback invoked with `(err, transformedChunk)`.
   */
  _transform(
    chunk: any,
    encoding: string,
    callback: (err?: Error | null, data?: any) => void
  ): void {
    if (this._transformFn !== null) {
      this._transformFn(chunk, encoding, callback);
    } else {
      callback(null, chunk);
    }
  }

  /**
   * Subclass hook invoked when {@link Transform.end} is called, allowing any
   * remaining buffered output to be pushed before EOF.
   *
   * @param callback - Callback invoked with `(err, finalChunk)` when flushing completes.
   */
  _flush(callback: (err?: Error | null, data?: any) => void): void {
    if (this._flushFn !== null) {
      this._flushFn(callback);
    } else {
      callback(null);
    }
  }

  /**
   * Writes a chunk to the transform stream, passing it through
   * {@link Transform._transform} and pushing any resulting output to the
   * readable side.
   *
   * @param chunk - Input chunk to transform.
   * @param encodingOrCb - Optional string encoding or completion callback.
   * @param maybeCb - Optional completion callback when `encodingOrCb` is an encoding string.
   * @returns `true` if accepted, or `false` if the stream has already ended or been destroyed.
   */
  write(chunk: any, encodingOrCb?: any, maybeCb?: any): boolean {
    if (this.writableEnded || this.destroyed) {
      this.emit("error", new Error("write after end"));
      return false;
    }
    let encoding = "utf8";
    let cb: any = null;
    if (typeof encodingOrCb === "string") {
      encoding = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    this._transform(chunk, encoding, (err?: Error | null, data?: any) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      if (cb !== null) cb(err);
    });
    return true;
  }

  /**
   * Ends the writable side of the transform stream, flushing any remaining
   * data via {@link Transform._flush}, pushing `null` (EOF) to the readable
   * side, and emitting `"finish"`.
   *
   * @param chunkOrCb - Optional final chunk or completion callback.
   * @param encodingOrCb - Optional encoding string or completion callback.
   * @param maybeCb - Optional completion callback when both chunk and encoding are supplied.
   * @returns This {@link Transform} instance for chaining.
   */
  end(chunkOrCb?: any, encodingOrCb?: any, maybeCb?: any): Transform {
    let cb: any = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) cb();
      return this;
    }
    this.writableEnded = true;
    this._flush((err?: Error | null, data?: any) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      this.push(null);
      this.writableFinished = true;
      this.writable = false;
      this.emit("finish");
      if (cb !== null) cb();
    });
    return this;
  }
}

/**
 * Trivial {@link Transform} stream that passes every written chunk through to
 * its readable side without modification.
 */
export class PassThrough extends Transform {
  /** Creates a new {@link PassThrough} stream. */
  constructor() {
    super();
  }
}

/**
 * Bidirectional stream that is both readable and writable, extending
 * {@link Transform}.
 */
export class Duplex extends Transform {}

/**
 * Registers a one-time notification callback invoked when `stream` finishes,
 * ends, closes, or emits an `"error"`.
 *
 * @param stream - Stream instance emitting `"finish"`, `"end"`, `"close"`, or `"error"`.
 * @param callback - Invoked once with `null` on clean completion or with the emitted {@link Error}.
 */
export function finished(stream: any, callback: (err?: Error | null) => void): void {
  let done = false;
  const finish = (err?: Error | null) => {
    if (done) return;
    done = true;
    callback(err !== undefined ? err : null);
  };
  stream.once("finish", () => finish(null));
  stream.once("end", () => finish(null));
  stream.once("close", () => finish(null));
  stream.once("error", (err: any) =>
    finish(err instanceof Error ? err : new Error(String(err)))
  );
}

/**
 * Pipes two or more streams together in sequence and optionally invokes a
 * trailing completion callback via {@link finished} when the last stream
 * completes or errors.
 *
 * @param streamsAndCb - Two or more streams, optionally followed by a `(err?: Error | null) => void` callback.
 * @throws {TypeError} If fewer than two arguments are provided.
 */
export function pipeline(...streamsAndCb: any[]): void {
  if (streamsAndCb.length < 2) {
    throw new TypeError("pipeline requires at least two streams");
  }
  const last = streamsAndCb[streamsAndCb.length - 1];
  const hasCb = typeof last === "function";
  const count = hasCb ? streamsAndCb.length - 1 : streamsAndCb.length;
  let cb: any = null;
  if (hasCb) cb = last;

  let cur: any = streamsAndCb[0];
  for (let i = 1; i < count; i++) {
    cur = cur.pipe(streamsAndCb[i]);
  }
  if (cb !== null) {
    finished(cur, (err?: Error | null) => cb(err));
  }
}

/** Default export bundling all stream classes and composition helpers. */
export default {
  Stream,
  Readable,
  Writable,
  Duplex,
  Transform,
  PassThrough,
  finished,
  pipeline,
};
