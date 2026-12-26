/**
 * Node-compatible streaming primitives for `stream`.
 *
 * Provides {@link Stream}, {@link Readable}, {@link Writable}, {@link Duplex},
 * {@link Transform}, and {@link PassThrough} classes along with the
 * {@link finished} and {@link pipeline} composition helpers.
 *
 * @example
 * ```ts
 * import { Readable, Writable, Transform, pipeline } from "stream";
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

import { EventEmitter } from "events";
import { call0, call1 } from "reflect";
import { Buffer } from "buffer";

/**
 * Base class for all streams in `stream`, extending {@link EventEmitter}.
 */
export class Stream extends EventEmitter {}

/**
 * Configuration options passed to the {@link Writable} constructor.
 */
export interface WritableOptions {
  /** Buffer threshold in bytes/items before {@link Writable.write} signals backpressure (`false`). Defaults to `16384`. */
  highWaterMark?: number;
  /** Custom implementation of {@link Writable._write} called for each written chunk. */
  write?: (chunk: unknown, encoding: string, cb: (err?: Error | null) => void) => void;
  /** Custom implementation of {@link Writable._final} called before the `"finish"` event is emitted. */
  final?: (cb: (err?: Error | null) => void) => void;
}

/**
 * Destination stream to which data chunks can be written with backpressure
 * tracking (`"drain"`), completion (`"finish"`), and teardown (`"close"`).
 *
 * @example
 * ```ts
 * import { Writable } from "stream";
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
/** @internal A write waiting for the one in progress. */
class _PendingWrite {
  chunk: unknown;
  encoding: string;
  cb: unknown;
  length: number;
  constructor(chunk: unknown, encoding: string, cb: unknown, length: number) {
    this.chunk = chunk;
    this.encoding = encoding;
    this.cb = cb;
    this.length = length;
  }
}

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
  _writeFn: ((chunk: unknown, encoding: string, cb: (err?: Error | null) => void) => void) | null;
  _finalFn: ((cb: (err?: Error | null) => void) => void) | null;

  /**
   * Creates a new {@link Writable} stream.
   *
   * `options.highWaterMark` defaults to `16384`. Supply `options.write` and
   * `options.final` to customize chunk handling without subclassing.
   *
   * @param options - Optional high-water mark and custom `write` / `final` handlers.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * const chunks: string[] = [];
   * const ws = new Writable({
   *   highWaterMark: 1024,
   *   write(chunk, _enc, cb) { chunks.push(String(chunk)); cb(); },
   *   final(cb) { chunks.push("<EOF>"); cb(); },
   * });
   * ws.end("data");
   * ```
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
   * or invokes `callback(null)` immediately. Implementations MUST invoke
   * `callback()` when processing completes so buffered length is decremented
   * and `"drain"` can fire; passing an {@link Error} emits `"error"` on the
   * stream.
   *
   * @param chunk - The chunk being written.
   * @param encoding - Character encoding when `chunk` is a string (defaults to `"utf8"`).
   * @param callback - Must be invoked (with an optional error) when processing finishes.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * class UpperSink extends Writable {
   *   output: string[] = [];
   *   _write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void): void {
   *     this.output.push(String(chunk).toUpperCase());
   *     cb(null);
   *   }
   * }
   * ```
   */
  _write(chunk: unknown, encoding: string, callback: (err?: Error | null) => void): void {
    if (this._writeFn !== null) {
      this._writeFn(chunk, encoding, callback);
    } else {
      callback(null);
    }
  }

  /**
   * Subclass hook invoked once by {@link Writable.end} before setting
   * {@link Writable.writableFinished} and emitting `"finish"`.
   *
   * Calls the `final` callback provided in {@link WritableOptions} if present,
   * or invokes `callback(null)` immediately. Passing an {@link Error} to
   * `callback` emits an `"error"` event before `"finish"`.
   *
   * @param callback - Must be invoked (with an optional error) once finalization completes.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * class FooterSink extends Writable {
   *   lines: string[] = [];
   *   _write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void): void {
   *     this.lines.push(String(chunk));
   *     cb(null);
   *   }
   *   _final(cb: (err?: Error | null) => void): void {
   *     this.lines.push("-- END --");
   *     cb(null);
   *   }
   * }
   * ```
   */
  _final(callback: (err?: Error | null) => void): void {
    if (this._finalFn !== null) {
      this._finalFn(callback);
    } else {
      callback(null);
    }
  }

  /**
   * Writes a chunk to the stream and returns whether the internal buffer
   * remains below {@link Writable.writableHighWaterMark}.
   *
   * Buffered length is incremented by `chunk.length` for {@link Buffer} and
   * `string` chunks, or `1` for other values, and decremented when
   * {@link Writable._write} invokes its callback. When the buffered length
   * reaches or exceeds `writableHighWaterMark`, {@link Writable.writableNeedDrain}
   * becomes `true` and `write()` returns `false` to signal backpressure; once
   * pending writes drop the buffered length below the threshold, a `"drain"`
   * event is emitted asynchronously on a microtask.
   *
   * Calling `write()` after {@link Writable.end} or {@link Writable.destroy}
   * emits an `"error"` event (`Error("write after end")`) and returns `false`.
   *
   * @param chunk - Data chunk to write.
   * @param encodingOrCb - Optional string encoding (defaults to `"utf8"`) or completion callback.
   * @param maybeCb - Optional completion callback when `encodingOrCb` is an encoding string.
   * @returns `true` if more data can be written immediately, or `false` when callers should wait for `"drain"`.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * const ws = new Writable({
   *   highWaterMark: 4,
   *   write(_chunk, _enc, cb) { cb(); },
   * });
   * ws.on("drain", () => console.log("ready for more"));
   * const ok = ws.write("12345", "utf8", () => console.log("chunk written"));
   * // ok === false because 5 >= highWaterMark (4)
   * ```
   */
  write(chunk: unknown, encodingOrCb?: unknown, maybeCb?: unknown): boolean {
    if (this.writableEnded || this.destroyed) {
      const err = new Error("write after end");
      this.emit("error", err);
      return false;
    }
    let encoding = "utf8";
    let cb: unknown = null;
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
    // (As in Node: one `_write` at a time, the others buffered.)
    if (this._writing) {
      this._buffered.push(new _PendingWrite(chunk, encoding, cb, chunkLen));
    } else {
      this._doWrite(new _PendingWrite(chunk, encoding, cb, chunkLen));
    }
    return belowHwm;
  }

  /** @internal */
  _writing: boolean = false;
  /** @internal Writes waiting for the one in progress. */
  _buffered: _PendingWrite[] = [];
  /** @internal */
  _finalCalled: boolean = false;
  /** @internal `end()`'s completion, once every write is done. */
  _finish: ((err?: Error | null) => void) | null = null;

  /** @internal */
  _doWrite(w: _PendingWrite): void {
    this._writing = true;
    this._write(w.chunk, w.encoding, (err?: Error | null) => {
      this._writing = false;
      this.writableLength = Math.max(0, this.writableLength - w.length);
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      }
      if (w.cb !== null) call1(w.cb, err);
      const next = this._buffered.shift();
      if (next !== undefined) {
        this._doWrite(next);
        return;
      }
      // (No "drain" once ending, as in Node.)
      if (this.writableNeedDrain && !this.writableEnded && this.writableLength < this.writableHighWaterMark) {
        this.writableNeedDrain = false;
        Promise.resolve(undefined).then(() => {
          this.emit("drain");
        });
      }
      this._maybeFinal();
    });
  }

  /** @internal Calls `_final` once ended and every write is done. */
  _maybeFinal(): void {
    const finish = this._finish;
    if (finish === null || this._finalCalled || this._writing || this._buffered.length > 0) return;
    this._finalCalled = true;
    this._final(finish);
  }

  /**
   * Signals that no more data will be written to this stream, optionally
   * writing one final chunk before invoking {@link Writable._final}, marking
   * {@link Writable.writableFinished} as `true` and {@link Writable.writable}
   * as `false`, and emitting `"finish"`.
   *
   * Calling `end()` more than once is safe: subsequent calls invoke the
   * provided callback (if any) immediately without re-emitting `"finish"`.
   *
   * @param chunkOrCb - Optional final chunk or completion callback.
   * @param encodingOrCb - Optional encoding string (defaults to `"utf8"`) or completion callback.
   * @param maybeCb - Optional completion callback when both chunk and encoding are supplied.
   * @returns This {@link Writable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * const log: string[] = [];
   * const ws = new Writable({
   *   write(chunk, _enc, cb) { log.push(String(chunk)); cb(); },
   * });
   * ws.write("part 1");
   * ws.end("part 2", "utf8", () => {
   *   console.log("finished:", log);
   * });
   * ```
   */
  end(chunkOrCb?: unknown, encodingOrCb?: unknown, maybeCb?: unknown): Writable {
    let cb: unknown = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) call0(cb);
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
      if (cb !== null) call0(cb);
    };
    this._finish = finish;
    this._maybeFinal();
    return this;
  }

  /**
   * Immediately destroys the stream, marking {@link Writable.destroyed} as
   * `true` and {@link Writable.writable} as `false`, then optionally emitting
   * `"error"` (when `err` is provided) followed by `"close"`.
   *
   * Subsequent calls after the stream is already destroyed are no-ops.
   *
   * @param err - Optional error to emit before `"close"`.
   * @returns This {@link Writable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Writable } from "stream";
   *
   * const ws = new Writable();
   * ws.on("error", (err: Error) => console.log("failed:", err.message));
   * ws.on("close", () => console.log("closed"));
   * ws.destroy(new Error("aborted"));
   * ```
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
 * import { Readable } from "stream";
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
  _buffer: unknown[] = [];
  _eof: boolean = false;
  _flowing: boolean = false;
  _encoding: string | null = null;
  _readFn: ((size: number) => void) | null;

  /**
   * Creates a new {@link Readable} stream in paused mode.
   *
   * Pass `options.read` to supply a pull handler without subclassing, or omit
   * `options` and push chunks manually via {@link Readable.push}.
   *
   * @param options - Optional configuration with a custom `read(size)` pull implementation.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * let n = 0;
   * const counter = new Readable({
   *   read() {
   *     n++;
   *     counter.push(n <= 3 ? String(n) : null);
   *   },
   * });
   * ```
   */
  constructor(options?: { read?: (size: number) => void }) {
    super();
    this._readFn =
      options !== undefined && options.read !== undefined ? options.read : null;
  }

  /**
   * Creates a {@link Readable} stream pre-populated with all elements from
   * `iterable` in order and already terminated with EOF.
   *
   * The returned stream starts in paused mode and can be consumed either via
   * {@link Readable.read} or by switching to flowing mode with `"data"`
   * listeners or {@link Readable.pipe}.
   *
   * @param iterable - Array of chunks to enqueue into the readable stream.
   * @returns A new {@link Readable} yielding each element in order before emitting `"end"`.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const rs = Readable.from(["one", "two", "three"]);
   * const first = rs.read(); // "one"
   * const second = rs.read(); // "two"
   * ```
   */
  static from(iterable: unknown[]): Readable {
    const r = new Readable();
    for (let i = 0; i < iterable.length; i++) {
      r._buffer.push(iterable[i]);
    }
    r._eof = true;
    return r;
  }

  /**
   * Sets the character encoding used to decode subsequently pushed
   * {@link Buffer} chunks into strings via `Buffer.prototype.toString`.
   *
   * Chunks already queued prior to calling `setEncoding()` are left unchanged.
   *
   * @param encoding - Encoding name (e.g. `"utf8"`, `"hex"`, `"base64"`).
   * @returns This {@link Readable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Buffer } from "buffer";
   * import { Readable } from "stream";
   *
   * const rs = new Readable().setEncoding("utf8");
   * rs.push(Buffer.from("hello"));
   * rs.push(null);
   * const chunk = rs.read(); // "hello" (string)
   * ```
   */
  setEncoding(encoding: string): Readable {
    this._encoding = encoding;
    return this;
  }

  /**
   * Subclass hook invoked automatically with an advisory byte count (`16384`)
   * whenever {@link Readable.read} or flowing drain needs data and the
   * internal queue is empty before EOF.
   *
   * Implementations should call {@link Readable.push} with one or more chunks,
   * or `push(null)` when no more data will be produced.
   *
   * @param size - Advisory number of bytes requested.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * class RangeStream extends Readable {
   *   cur = 1;
   *   _read(_size: number): void {
   *     this.push(this.cur <= 3 ? String(this.cur++) : null);
   *   }
   * }
   * ```
   */
  _read(size: number): void {
    if (this._readFn !== null) {
      this._readFn(size);
    }
  }

  /**
   * Appends a chunk to the internal read queue, or marks end-of-stream (EOF)
   * when `chunk` is `null`.
   *
   * If an encoding was configured via {@link Readable.setEncoding} and `chunk`
   * is a {@link Buffer}, it is converted to a string before queueing. When the
   * stream is in flowing mode, pushing a chunk or `null` immediately drains
   * queued items as `"data"` events and emits `"end"` upon reaching EOF.
   *
   * @param chunk - Chunk to enqueue, or `null` to signal EOF.
   * @returns `false` when `chunk` is `null` (EOF), otherwise `true`.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const rs = new Readable();
   * rs.push("chunk-1");
   * rs.push("chunk-2");
   * rs.push(null); // signal EOF
   * ```
   */
  push(chunk: unknown): boolean {
    if (chunk === null) {
      this._eof = true;
      if (this._flowing) {
        this._drain();
      }
      return false;
    }
    let val: unknown = chunk;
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
   * Pulls and returns the next buffered chunk from the stream in paused mode,
   * or `null` when no chunk is currently available.
   *
   * If the internal queue is empty and EOF has not been reached, calls
   * {@link Readable._read} first to attempt to populate data synchronously.
   * Once the final buffered chunk is consumed after EOF (or when reading from
   * an already-ended empty stream), sets {@link Readable.readableEnded} to
   * `true` and {@link Readable.readable} to `false` and emits `"end"`.
   *
   * @returns The next chunk, or `null` when empty or ended.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const rs = Readable.from(["a", "b"]);
   * const items: string[] = [];
   * let chunk: unknown;
   * while ((chunk = rs.read()) !== null) {
   *   items.push(chunk);
   * }
   * // items === ["a", "b"]
   * ```
   */
  read(): unknown {
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    if (this._buffer.length > 0) {
      const item: unknown = this._buffer.shift();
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

  private _drain(): void {
    if (!this._flowing || this.destroyed) return;
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    while (this._flowing && this._buffer.length > 0 && !this.destroyed) {
      const item: unknown = this._buffer.shift();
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
   * of buffered chunks as `"data"` events (followed by `"end"` at EOF) on a
   * microtask.
   *
   * @returns This {@link Readable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const rs = Readable.from(["x", "y"]);
   * rs.pause();
   * rs.on("end", () => console.log("drained"));
   * rs.resume();
   * ```
   */
  resume(): Readable {
    this._flowing = true;
    Promise.resolve(undefined).then(() => {
      this._drain();
    });
    return this;
  }

  /**
   * Stops the stream from emitting `"data"` events, returning it to paused
   * mode.
   *
   * Any unread chunks remain buffered and can still be pulled with
   * {@link Readable.read} or emitted later by calling {@link Readable.resume}.
   *
   * @returns This {@link Readable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const rs = Readable.from(["first", "second"]);
   * rs.on("data", (chunk) => {
   *   console.log(chunk);
   *   rs.pause(); // stop emitting after first chunk
   * });
   * ```
   */
  pause(): Readable {
    this._flowing = false;
    return this;
  }

  /**
   * Returns whether this stream is currently in paused (non-flowing) mode.
   *
   * Newly constructed streams begin paused (`true`) until
   * {@link Readable.resume}, {@link Readable.pipe}, or `on("data", ...)` is
   * called.
   *
   * @returns `true` if paused, `false` if flowing.
   */
  isPaused(): boolean {
    return !this._flowing;
  }

  /**
   * Registers an event listener on the stream.
   *
   * Attaching a `"data"` listener automatically switches the stream into
   * flowing mode by calling {@link Readable.resume}, scheduling queued chunks
   * to be emitted on a microtask.
   *
   * @param eventName - Name of the event to listen for (e.g. `"data"`, `"end"`, `"error"`, `"close"`).
   * @param listener - Callback invoked when the event fires.
   * @returns This {@link Readable} instance for chaining.
   *
   * @example
   * ```ts
   * import { Readable } from "stream";
   *
   * const chunks: string[] = [];
   * const rs = Readable.from(["hello", "world"]);
   * rs.on("data", (chunk: string) => chunks.push(chunk));
   * rs.on("end", () => console.log(chunks.join(" ")));
   * ```
   */
  on(eventName: string, listener: unknown): Readable {
    super.on(eventName, listener);
    if (eventName === "data") {
      this.resume();
    }
    return this;
  }

  /**
   * Connects this readable stream to `dest`, switching the source to flowing
   * mode and forwarding `"data"` chunks to `dest.write(...)`, `"end"` to
   * `dest.end()`, and `"error"` to `dest.emit("error", err)`.
   *
   * Returns `dest` so multiple {@link Transform} or {@link PassThrough} stages
   * can be chained fluently (`src.pipe(t1).pipe(t2).pipe(dst)`).
   *
   * @param dest - Writable, duplex, or transform destination stream.
   * @returns The destination stream `dest` to allow chained piping.
   *
   * @example
   * ```ts
   * import { Readable, Transform, Writable } from "stream";
   *
   * const out: string[] = [];
   * const src = Readable.from(["hello", "world"]);
   * const exclaim = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, String(chunk) + "!"); },
   * });
   * const dst = new Writable({
   *   write(chunk, _enc, cb) { out.push(String(chunk)); cb(); },
   * });
   * src.pipe(exclaim).pipe(dst);
   * ```
   */
  pipe<T extends Writable | Transform>(dest: T): T {
    this.on("data", (chunk: unknown) => {
      dest.write(chunk, undefined, undefined);
    });
    this.on("end", () => {
      dest.end(undefined, undefined, undefined);
    });
    this.on("error", (err: Error) => {
      dest.emit("error", err);
    });
    return dest;
  }

  /**
   * Destroys the stream, stops flowing mode, marks {@link Readable.destroyed}
   * as `true` and {@link Readable.readable} as `false`, and optionally emits
   * `"error"` (if `err` is provided) followed by `"close"`.
   *
   * Subsequent calls after the stream is already destroyed are no-ops.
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
 * import { Transform } from "stream";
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
  _transformFn: ((chunk: unknown, encoding: string, cb: (err?: Error | null, data?: unknown) => void) => void) | null;
  _flushFn: ((cb: (err?: Error | null, data?: unknown) => void) => void) | null;

  /**
   * Creates a new {@link Transform} stream.
   *
   * Supply `options.transform` to transform each incoming chunk and
   * `options.flush` to emit trailing data when the writable side ends. When
   * omitted, chunks pass through unchanged.
   *
   * @param options - Optional custom `transform` and `flush` handlers.
   *
   * @example
   * ```ts
   * import { Transform } from "stream";
   *
   * let count = 0;
   * const tagger = new Transform({
   *   transform(chunk, _enc, cb) {
   *     count++;
   *     cb(null, `${count}: ${String(chunk)}`);
   *   },
   *   flush(cb) {
   *     cb(null, `total=${count}`);
   *   },
   * });
   * ```
   */
  constructor(options?: {
    transform?: (chunk: unknown, encoding: string, cb: (err?: Error | null, data?: unknown) => void) => void;
    flush?: (cb: (err?: Error | null, data?: unknown) => void) => void;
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
   * Subclass hook invoked for each chunk written via {@link Transform.write}
   * to produce zero, one, or more output chunks on the readable side.
   *
   * Implementations may call `this.push(out)` multiple times before calling
   * `callback(null)`, pass a single output chunk directly via
   * `callback(null, out)`, or report failure via `callback(err)` (which emits
   * `"error"`). Defaults to passing `chunk` through unchanged when no
   * `transform` option was supplied.
   *
   * @param chunk - Incoming chunk written to the stream.
   * @param encoding - Encoding name when `chunk` is a string (defaults to `"utf8"`).
   * @param callback - Must be invoked with `(err?, transformedChunk?)` when done.
   *
   * @example
   * ```ts
   * import { Transform } from "stream";
   *
   * class SplitWords extends Transform {
   *   _transform(
   *     chunk: unknown,
   *     _enc: string,
   *     cb: (err?: Error | null, data?: unknown) => void
   *   ): void {
   *     for (const word of String(chunk).split(" ")) {
   *       this.push(word);
   *     }
   *     cb(null);
   *   }
   * }
   * ```
   */
  _transform(
    chunk: unknown,
    encoding: string,
    callback: (err?: Error | null, data?: unknown) => void
  ): void {
    if (this._transformFn !== null) {
      this._transformFn(chunk, encoding, callback);
    } else {
      callback(null, chunk);
    }
  }

  /**
   * Subclass hook invoked once by {@link Transform.end} after all written
   * chunks have been processed and right before EOF (`null`) is pushed to the
   * readable side and `"finish"` is emitted.
   *
   * Use `_flush` to emit buffered trailing state, summaries, or delimiters.
   * Passing an {@link Error} to `callback` emits `"error"` before finishing.
   *
   * @param callback - Must be invoked with `(err?, finalChunk?)` when flushing completes.
   *
   * @example
   * ```ts
   * import { Transform } from "stream";
   *
   * class LineBuffer extends Transform {
   *   pending = "";
   *   _transform(chunk: unknown, _enc: string, cb: (err?: Error | null, data?: unknown) => void): void {
   *     const parts = (this.pending + String(chunk)).split("\n");
   *     this.pending = parts.pop()!;
   *     for (const line of parts) this.push(line);
   *     cb(null);
   *   }
   *   _flush(cb: (err?: Error | null, data?: unknown) => void): void {
   *     cb(null, this.pending.length > 0 ? this.pending : undefined);
   *   }
   * }
   * ```
   */
  _flush(callback: (err?: Error | null, data?: unknown) => void): void {
    if (this._flushFn !== null) {
      this._flushFn(callback);
    } else {
      callback(null);
    }
  }

  /**
   * Writes a chunk to the transform stream, passing it through
   * {@link Transform._transform} and pushing any non-`undefined` output chunk
   * to the readable side.
   *
   * If `_transform` passes an error to its callback, `"error"` is emitted on
   * the stream. Calling `write()` after {@link Transform.end} or
   * {@link Readable.destroy} emits `Error("write after end")` and returns
   * `false`.
   *
   * @param chunk - Input chunk to transform.
   * @param encodingOrCb - Optional string encoding (defaults to `"utf8"`) or completion callback.
   * @param maybeCb - Optional completion callback when `encodingOrCb` is an encoding string.
   * @returns `true` if accepted, or `false` if the stream has already ended or been destroyed.
   *
   * @example
   * ```ts
   * import { Transform } from "stream";
   *
   * const t = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
   * });
   * t.write("hello");
   * t.end();
   * const out = t.read(); // "HELLO"
   * ```
   */
  write(chunk: unknown, encodingOrCb?: unknown, maybeCb?: unknown): boolean {
    if (this.writableEnded || this.destroyed) {
      this.emit("error", new Error("write after end"));
      return false;
    }
    let encoding = "utf8";
    let cb: unknown = null;
    if (typeof encodingOrCb === "string") {
      encoding = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    this._transform(chunk, encoding, (err?: Error | null, data?: unknown) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      if (cb !== null) call1(cb, err);
    });
    return true;
  }

  /**
   * Ends the writable side of the transform stream, optionally writing one
   * final chunk, then flushing remaining output via {@link Transform._flush},
   * pushing `null` (EOF) to the readable side, and emitting `"finish"`.
   *
   * Subsequent calls after the stream has already ended invoke `cb` (if
   * provided) immediately and return `this`.
   *
   * @param chunkOrCb - Optional final chunk or completion callback.
   * @param encodingOrCb - Optional encoding string (defaults to `"utf8"`) or completion callback.
   * @param maybeCb - Optional completion callback when both chunk and encoding are supplied.
   * @returns This {@link Transform} instance for chaining.
   *
   * @example
   * ```ts
   * import { Transform } from "stream";
   *
   * const t = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, `[${String(chunk)}]`); },
   * });
   * t.write("a");
   * t.end("b", () => console.log("transform finished"));
   * ```
   */
  end(chunkOrCb?: unknown, encodingOrCb?: unknown, maybeCb?: unknown): Transform {
    let cb: unknown = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) call0(cb);
      return this;
    }
    this.writableEnded = true;
    this._flush((err?: Error | null, data?: unknown) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      this.push(null);
      this.writableFinished = true;
      this.writable = false;
      this.emit("finish");
      if (cb !== null) call0(cb);
    });
    return this;
  }
}

/**
 * Trivial {@link Transform} stream that passes every written chunk through to
 * its readable side without modification.
 *
 * Useful for inspecting or tapping a stream pipeline, or buffering writes into
 * a {@link Readable}-compatible source for stream consumers.
 *
 * @example
 * ```ts
 * import { PassThrough } from "stream";
 *
 * const pt = new PassThrough();
 * pt.write("alpha");
 * pt.end("beta");
 * const a = pt.read(); // "alpha"
 * const b = pt.read(); // "beta"
 * ```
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
 *
 * @example
 * ```ts
 * import { Duplex } from "stream";
 *
 * const d = new Duplex();
 * d.write("ping");
 * d.end();
 * const msg = d.read(); // "ping"
 * ```
 */
export class Duplex extends Transform {}

/**
 * Registers a one-time notification callback invoked when `stream` finishes,
 * ends, closes, or emits an `"error"`.
 *
 * Listens once to `"finish"`, `"end"`, `"close"`, and `"error"`; only the
 * first event to fire invokes `callback`. Non-{@link Error} values emitted on
 * `"error"` are wrapped in `new Error(String(err))`.
 *
 * @param stream - Stream instance emitting `"finish"`, `"end"`, `"close"`, or `"error"`.
 * @param callback - Invoked once with `null` on clean completion or with the emitted {@link Error}.
 *
 * @example
 * ```ts
 * import { Readable, finished } from "stream";
 *
 * const rs = Readable.from(["a", "b"]);
 * rs.on("data", () => {});
 * finished(rs, (err) => {
 *   if (err !== null) {
 *     console.error("stream failed:", err);
 *   } else {
 *     console.log("stream completed");
 *   }
 * });
 * ```
 */
export function finished(stream: Stream, callback: (err?: Error | null) => void): void {
  let done = false;
  const finish = (err?: Error | null) => {
    if (done) return;
    done = true;
    callback(err !== undefined ? err : null);
  };
  stream.once("finish", () => finish(null));
  stream.once("end", () => finish(null));
  stream.once("close", () => finish(null));
  stream.once("error", (err: Error) => finish(err));
}

/**
 * Pipes two or more streams together in sequence via `.pipe()` and optionally
 * invokes a trailing completion callback via {@link finished} when the last
 * stream completes or receives a forwarded error.
 *
 * If the final argument is a function, it is treated as the completion
 * callback `(err?: Error | null) => void`; otherwise all arguments are piped
 * as streams.
 *
 * @param streamsAndCb - Two or more streams, optionally followed by a `(err?: Error | null) => void` callback.
 * @throws {TypeError} If fewer than two arguments are provided.
 *
 * @example
 * ```ts
 * import { Readable, Transform, Writable, pipeline } from "stream";
 *
 * const result: string[] = [];
 * const src = Readable.from(["one", "two"]);
 * const upper = new Transform({
 *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
 * });
 * const dst = new Writable({
 *   write(chunk, _enc, cb) { result.push(String(chunk)); cb(); },
 * });
 * pipeline(src, upper, dst, (err) => {
 *   if (err === null) console.log(result); // ["ONE", "TWO"]
 * });
 * ```
 */
export function pipeline(...streamsAndCb: (Stream | ((err?: Error | null) => void))[]): void {
  if (streamsAndCb.length < 2) {
    throw new TypeError("pipeline requires at least two streams");
  }
  const last = streamsAndCb[streamsAndCb.length - 1];
  let cb: ((err?: Error | null) => void) | null = null;
  let count = streamsAndCb.length;
  if (!(last instanceof Stream)) {
    cb = last;
    count--;
  }
  const first = streamsAndCb[0];
  if (!(first instanceof Stream)) {
    throw new TypeError("pipeline: the first argument must be a stream");
  }
  let cur: Stream = first;
  for (let i = 1; i < count; i++) {
    const next = streamsAndCb[i];
    if (cur instanceof Readable && next instanceof Writable) {
      cur = cur.pipe(next);
    } else if (cur instanceof Readable && next instanceof Transform) {
      cur = cur.pipe(next);
    } else {
      throw new TypeError("pipeline: cannot pipe into this argument");
    }
  }
  if (cb !== null) {
    const done = cb;
    finished(cur, (err?: Error | null) => done(err));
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
