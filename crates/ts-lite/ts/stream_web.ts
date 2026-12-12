/**
 * Strongly-typed WHATWG Web Streams API (`ReadableStream`, `WritableStream`,
 * and `TransformStream`) for `stream/web`.
 *
 * @example
 * ```ts
 * import { ReadableStream, TransformStream } from "stream/web";
 *
 * const source = new ReadableStream<number>({
 *   start(controller) {
 *     controller.enqueue(1);
 *     controller.enqueue(2);
 *     controller.close();
 *   },
 * });
 * const doubled = source.pipeThrough(
 *   new TransformStream<number, number>({
 *     transform(chunk, controller) {
 *       controller.enqueue(chunk * 2);
 *     },
 *   })
 * );
 * const reader = doubled.getReader();
 * const first = await reader.read(); // { value: 2, done: false }
 * ```
 *
 * @module
 */

/**
 * Result object returned by {@link ReadableStreamDefaultReader.read}.
 *
 * @template T - The chunk type yielded by the stream.
 */
export interface ReadResult<T> {
  /** The next chunk value, or `undefined` when {@link ReadResult.done} is `true`. */
  value: T | undefined;
  /** `true` when the stream has closed and no more chunks will be produced. */
  done: boolean;
}

/**
 * Controller passed to {@link UnderlyingSource} callbacks to enqueue chunks,
 * close the stream, or signal an error on a {@link ReadableStream}.
 *
 * @template T - The chunk type produced by the stream.
 */
export class ReadableStreamDefaultController<T> {
  _stream: ReadableStream<T>;

  /**
   * Creates a controller bound to `stream`.
   *
   * @param stream - The owning {@link ReadableStream}.
   */
  constructor(stream: ReadableStream<T>) {
    this._stream = stream;
  }

  /**
   * Enqueues `chunk` into the readable stream.
   *
   * If a reader is currently awaiting {@link ReadableStreamDefaultReader.read},
   * the oldest pending read resolves immediately with `{ value: chunk, done: false }`;
   * otherwise `chunk` is buffered in FIFO order for future reads. Ignored if
   * the stream is already closed or errored.
   *
   * @param chunk - The chunk to enqueue.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * const stream = new ReadableStream<number>({
   *   start(controller) {
   *     controller.enqueue(10);
   *     controller.enqueue(20);
   *     controller.close();
   *   },
   * });
   * ```
   */
  enqueue(chunk: T): void {
    this._stream._enqueue(chunk);
  }

  /**
   * Closes the readable stream so all pending and subsequent reads (once any
   * already-buffered chunks are drained) resolve with
   * `{ value: undefined, done: true }`.
   *
   * Calling `close()` on an already-closed stream is a no-op.
   */
  close(): void {
    this._stream._close();
  }

  /**
   * Transitions the readable stream into an errored state with `e`,
   * immediately rejecting all pending reader promises and causing future reads
   * (after any already-queued chunks) to reject with `e`.
   *
   * Subsequent calls after the stream is already errored are ignored.
   *
   * @param e - The error to propagate to readers.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * const failing = new ReadableStream<string>({
   *   start(controller) {
   *     controller.error(new Error("source failed"));
   *   },
   * });
   * ```
   */
  error(e: Error): void {
    this._stream._error(e);
  }
}

/**
 * Source callbacks supplied to the {@link ReadableStream} constructor to
 * produce chunks on startup or demand.
 *
 * @template T - The chunk type produced by the source.
 */
export interface UnderlyingSource<T> {
  /**
   * Invoked once immediately during {@link ReadableStream} construction.
   *
   * @param controller - Controller used to enqueue initial chunks or close the stream.
   */
  start?: (controller: ReadableStreamDefaultController<T>) => void;
  /**
   * Invoked when a reader requests a chunk and the internal queue is empty.
   *
   * @param controller - Controller used to enqueue additional chunks or close the stream.
   */
  pull?: (controller: ReadableStreamDefaultController<T>) => void;
  /**
   * Invoked when the stream is cancelled via {@link ReadableStream.cancel} or
   * {@link ReadableStreamDefaultReader.cancel}.
   *
   * @param reason - Optional cancellation reason.
   */
  cancel?: (reason?: string) => void;
}

/**
 * Reader providing exclusive locked access to pull chunks from a
 * {@link ReadableStream}.
 *
 * Obtain an instance via {@link ReadableStream.getReader} and release it with
 * {@link ReadableStreamDefaultReader.releaseLock} when done.
 *
 * @template T - The chunk type read from the stream.
 */
export class ReadableStreamDefaultReader<T> {
  _stream: ReadableStream<T>;

  /**
   * Creates a reader associated with `stream`.
   *
   * @param stream - The {@link ReadableStream} to read from.
   */
  constructor(stream: ReadableStream<T>) {
    this._stream = stream;
  }

  /**
   * Reads the next chunk from the underlying {@link ReadableStream}.
   *
   * Returns a queued chunk immediately when available; otherwise invokes
   * `underlyingSource.pull` (if configured) to request one, or returns a
   * pending promise that settles when the controller calls `enqueue`, `close`,
   * or `error`.
   *
   * @returns A promise resolving to `{ value, done }`, or rejecting if the stream is errored.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * const stream = new ReadableStream<string>({
   *   start(c) { c.enqueue("a"); c.enqueue("b"); c.close(); },
   * });
   * const reader = stream.getReader();
   * const items: string[] = [];
   * while (true) {
   *   const { value, done } = await reader.read();
   *   if (done) break;
   *   if (value !== undefined) items.push(value);
   * }
   * reader.releaseLock();
   * ```
   */
  read(): Promise<ReadResult<T>> {
    return this._stream._readNext();
  }

  /**
   * Releases this reader's lock on the underlying {@link ReadableStream}
   * (`stream.locked = false`) so another reader can be acquired or the stream
   * can be passed to {@link ReadableStream.pipeTo} / {@link ReadableStream.pipeThrough}.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * const stream = new ReadableStream<number>({
   *   start(c) { c.enqueue(1); c.enqueue(2); c.close(); },
   * });
   * const r1 = stream.getReader();
   * const first = await r1.read(); // { value: 1, done: false }
   * r1.releaseLock();
   * const r2 = stream.getReader();
   * const second = await r2.read(); // { value: 2, done: false }
   * ```
   */
  releaseLock(): void {
    this._stream.locked = false;
  }

  /**
   * Cancels the underlying {@link ReadableStream} with an optional reason,
   * closing it and invoking `underlyingSource.cancel(reason)` if present.
   *
   * @param reason - Optional cancellation reason forwarded to the underlying source.
   * @returns A promise that resolves once cancellation completes.
   */
  async cancel(reason?: string): Promise<void> {
    await this._stream.cancel(reason);
  }
}

/**
 * Readable source of typed chunks conforming to the WHATWG Web Streams pattern.
 *
 * @template T - The chunk type emitted by this stream.
 *
 * @example
 * ```ts
 * import { ReadableStream } from "stream/web";
 *
 * const stream = new ReadableStream<string>({
 *   start(c) {
 *     c.enqueue("hello");
 *     c.close();
 *   },
 * });
 * const reader = stream.getReader();
 * const res = await reader.read(); // { value: "hello", done: false }
 * ```
 */
export class ReadableStream<T> {
  /** Whether this stream is currently locked to an active reader. */
  locked: boolean = false;
  _queue: T[] = [];
  _closed: boolean = false;
  _errored: Error | null = null;
  _waiters: ((res: ReadResult<T>) => void)[] = [];
  _rejecters: ((err: Error) => void)[] = [];
  _source: UnderlyingSource<T> | null;
  _controller: ReadableStreamDefaultController<T>;

  /**
   * Creates a new {@link ReadableStream} backed by an optional
   * {@link UnderlyingSource}.
   *
   * If `underlyingSource.start` is provided, it is invoked synchronously
   * during construction with the stream's controller. If `underlyingSource.pull`
   * is provided, it is invoked on demand whenever a reader calls `read()` and
   * the internal queue is empty.
   *
   * @param underlyingSource - Optional source callbacks controlling chunk production.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * let i = 0;
   * const lazy = new ReadableStream<number>({
   *   pull(controller) {
   *     if (i < 3) {
   *       controller.enqueue(i++);
   *     } else {
   *       controller.close();
   *     }
   *   },
   * });
   * ```
   */
  constructor(underlyingSource?: UnderlyingSource<T>) {
    this._source = underlyingSource !== undefined ? underlyingSource : null;
    this._controller = new ReadableStreamDefaultController<T>(this);
    if (this._source !== null) {
      const startFn = this._source.start;
      if (startFn !== undefined) {
        startFn(this._controller);
      }
    }
  }

  /** @internal */
  _enqueue(chunk: T): void {
    if (this._closed || this._errored !== null) return;
    if (this._waiters.length > 0) {
      const resolve = this._waiters.shift()!;
      this._rejecters.shift();
      resolve({ value: chunk, done: false });
    } else {
      this._queue.push(chunk);
    }
  }

  /** @internal */
  _close(): void {
    if (this._closed) return;
    this._closed = true;
    while (this._waiters.length > 0) {
      const resolve = this._waiters.shift()!;
      this._rejecters.shift();
      resolve({ value: undefined, done: true });
    }
  }

  /** @internal */
  _error(e: Error): void {
    if (this._errored !== null) return;
    this._errored = e;
    while (this._rejecters.length > 0) {
      this._waiters.shift();
      const reject = this._rejecters.shift()!;
      reject(e);
    }
  }

  /** @internal */
  _readNext(): Promise<ReadResult<T>> {
    if (this._queue.length > 0) {
      const v = this._queue.shift()!;
      return Promise.resolve<ReadResult<T>>({ value: v, done: false });
    }
    if (this._errored !== null) {
      return Promise.reject<ReadResult<T>>(this._errored);
    }
    if (this._closed) {
      return Promise.resolve<ReadResult<T>>({ value: undefined, done: true });
    }
    if (this._source !== null) {
      const pullFn = this._source.pull;
      if (pullFn !== undefined) {
        pullFn(this._controller);
        if (this._queue.length > 0) {
          const v = this._queue.shift()!;
          return Promise.resolve<ReadResult<T>>({ value: v, done: false });
        }
        if (this._closed) {
          return Promise.resolve<ReadResult<T>>({ value: undefined, done: true });
        }
      }
    }
    return new Promise<ReadResult<T>>((resolve, reject) => {
      this._waiters.push(resolve);
      this._rejecters.push(reject);
    });
  }

  /**
   * Creates a {@link ReadableStreamDefaultReader} and locks this stream to it
   * (`this.locked = true`).
   *
   * Only one reader may hold a lock at a time; call
   * {@link ReadableStreamDefaultReader.releaseLock} before acquiring another
   * reader or piping the stream.
   *
   * @returns A new reader locked to this stream.
   * @throws {TypeError} If the stream is already locked to another reader.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * const stream = new ReadableStream<string>({
   *   start(c) { c.enqueue("item"); c.close(); },
   * });
   * const reader = stream.getReader();
   * const { value } = await reader.read(); // "item"
   * reader.releaseLock();
   * ```
   */
  getReader(): ReadableStreamDefaultReader<T> {
    if (this.locked) {
      throw new TypeError("ReadableStream is already locked to a reader");
    }
    this.locked = true;
    return new ReadableStreamDefaultReader<T>(this);
  }

  /**
   * Closes the stream (resolving any pending reads with
   * `{ value: undefined, done: true }`) and invokes the underlying source's
   * `cancel` callback if defined.
   *
   * @param reason - Optional cancellation reason passed to `underlyingSource.cancel`.
   * @returns A promise that resolves once cancellation completes.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "stream/web";
   *
   * let cancelReason: string | undefined;
   * const stream = new ReadableStream<string>({
   *   cancel(reason) { cancelReason = reason; },
   * });
   * await stream.cancel("user aborted");
   * // cancelReason === "user aborted"
   * ```
   */
  async cancel(reason?: string): Promise<void> {
    this._close();
    if (this._source !== null) {
      const cancelFn = this._source.cancel;
      if (cancelFn !== undefined) {
        cancelFn(reason);
      }
    }
  }

  /**
   * Pipes all chunks from this readable stream sequentially into `dest` and
   * closes `dest` once this stream finishes.
   *
   * Acquires exclusive locks on both `this` and `dest` for the duration of
   * piping and guarantees both locks are released in a `finally` block even if
   * reading or writing fails. Rejects with a {@link TypeError} if either
   * stream is already locked, or with any error emitted by the source or sink.
   *
   * @param dest - The destination {@link WritableStream} to pipe chunks into.
   * @returns A promise that resolves when all chunks have been written and `dest` is closed.
   *
   * @example
   * ```ts
   * import { ReadableStream, WritableStream } from "stream/web";
   *
   * const received: number[] = [];
   * const src = new ReadableStream<number>({
   *   start(c) { c.enqueue(1); c.enqueue(2); c.close(); },
   * });
   * const dst = new WritableStream<number>({
   *   write(chunk) { received.push(chunk); },
   * });
   * await src.pipeTo(dst); // received === [1, 2]
   * ```
   */
  async pipeTo(dest: WritableStream<T>): Promise<void> {
    const reader = this.getReader();
    const writer = dest.getWriter();
    try {
      while (true) {
        const r = await reader.read();
        if (r.done) break;
        if (r.value !== undefined) {
          await writer.write(r.value);
        }
      }
      await writer.close();
    } finally {
      reader.releaseLock();
      writer.releaseLock();
    }
  }

  /**
   * Pipes this stream into `transform.writable` via {@link ReadableStream.pipeTo}
   * and immediately returns `transform.readable` for chaining additional
   * transforms or piping to a final {@link WritableStream}.
   *
   * @template O - Output chunk type produced by `transform`.
   * @param transform - The {@link TransformStream} to pipe chunks through.
   * @returns The readable side of `transform`.
   *
   * @example
   * ```ts
   * import { ReadableStream, TransformStream, WritableStream } from "stream/web";
   *
   * const out: string[] = [];
   * const src = new ReadableStream<number>({
   *   start(c) { c.enqueue(1); c.enqueue(2); c.close(); },
   * });
   * const toLabel = new TransformStream<number, string>({
   *   transform(n, ctrl) { ctrl.enqueue(`#${n}`); },
   * });
   * const dst = new WritableStream<string>({
   *   write(s) { out.push(s); },
   * });
   * await src.pipeThrough(toLabel).pipeTo(dst); // out === ["#1", "#2"]
   * ```
   */
  pipeThrough<O>(transform: TransformStream<T, O>): ReadableStream<O> {
    this.pipeTo(transform.writable);
    return transform.readable;
  }
}

/**
 * Sink callbacks supplied to the {@link WritableStream} constructor to handle
 * incoming chunks and stream completion.
 *
 * @template T - The chunk type accepted by the sink.
 */
export interface UnderlyingSink<T> {
  /** Synchronous callback invoked for each written chunk when `writeAsync` is not set. */
  write?: (chunk: T) => void;
  /** Asynchronous callback invoked for each written chunk, taking precedence over `write`. */
  writeAsync?: (chunk: T) => Promise<void>;
  /** Synchronous callback invoked when the stream is closed and `closeAsync` is not set. */
  close?: () => void;
  /** Asynchronous callback invoked when the stream is closed, taking precedence over `close`. */
  closeAsync?: () => Promise<void>;
  /** Optional callback for handling stream aborts. */
  abort?: (reason?: string) => void;
}

/**
 * Writer providing exclusive locked access to write chunks to and close a
 * {@link WritableStream}.
 *
 * Obtain an instance via {@link WritableStream.getWriter} and release it with
 * {@link WritableStreamDefaultWriter.releaseLock} when finished.
 *
 * @template T - The chunk type written to the stream.
 */
export class WritableStreamDefaultWriter<T> {
  _stream: WritableStream<T>;

  /**
   * Creates a writer associated with `stream`.
   *
   * @param stream - The {@link WritableStream} to write to.
   */
  constructor(stream: WritableStream<T>) {
    this._stream = stream;
  }

  /**
   * Writes a single `chunk` to the underlying {@link WritableStream}, awaiting
   * `underlyingSink.writeAsync(chunk)` if defined or calling
   * `underlyingSink.write(chunk)` otherwise.
   *
   * @param chunk - The chunk to write.
   * @returns A promise that resolves once the underlying sink finishes accepting the chunk.
   * @throws {TypeError} Rejects with a `TypeError` if the stream has already been closed.
   *
   * @example
   * ```ts
   * import { WritableStream } from "stream/web";
   *
   * const log: string[] = [];
   * const ws = new WritableStream<string>({
   *   write(chunk) { log.push(chunk); },
   * });
   * const writer = ws.getWriter();
   * await writer.write("first");
   * await writer.write("second");
   * await writer.close();
   * writer.releaseLock();
   * ```
   */
  async write(chunk: T): Promise<void> {
    await this._stream._write(chunk);
  }

  /**
   * Closes the underlying {@link WritableStream} and invokes its sink's
   * `closeAsync` (if defined) or `close` handler.
   *
   * Subsequent calls after the stream is already closed are no-ops.
   *
   * @returns A promise that resolves once the stream is closed.
   */
  async close(): Promise<void> {
    await this._stream._close();
  }

  /**
   * Releases this writer's lock on the underlying {@link WritableStream} so
   * another writer can be acquired.
   */
  releaseLock(): void {
    this._stream.locked = false;
  }
}

/**
 * Writable destination for typed chunks conforming to the WHATWG Web Streams pattern.
 *
 * @template T - The chunk type accepted by this stream.
 *
 * @example
 * ```ts
 * import { WritableStream } from "stream/web";
 *
 * const out: string[] = [];
 * const writable = new WritableStream<string>({
 *   write(chunk) { out.push(chunk); },
 * });
 * const writer = writable.getWriter();
 * await writer.write("a");
 * await writer.close();
 * ```
 */
export class WritableStream<T> {
  /** Whether this stream is currently locked to an active writer. */
  locked: boolean = false;
  _closed: boolean = false;
  _sink: UnderlyingSink<T> | null;

  /**
   * Creates a new {@link WritableStream} backed by an optional
   * {@link UnderlyingSink}.
   *
   * When both synchronous and asynchronous handlers are specified on
   * `underlyingSink`, `writeAsync` takes precedence over `write` and
   * `closeAsync` takes precedence over `close`.
   *
   * @param underlyingSink - Optional sink callbacks handling writes and closing.
   *
   * @example
   * ```ts
   * import { WritableStream } from "stream/web";
   *
   * const saved: string[] = [];
   * const sink = new WritableStream<string>({
   *   async writeAsync(chunk) {
   *     saved.push(chunk);
   *   },
   *   async closeAsync() {
   *     saved.push("DONE");
   *   },
   * });
   * ```
   */
  constructor(underlyingSink?: UnderlyingSink<T>) {
    this._sink = underlyingSink !== undefined ? underlyingSink : null;
  }

  /** @internal */
  async _write(chunk: T): Promise<void> {
    if (this._closed) {
      throw new TypeError("Cannot write to a closed WritableStream");
    }
    if (this._sink !== null) {
      const writeAsyncFn = this._sink.writeAsync;
      if (writeAsyncFn !== undefined) {
        await writeAsyncFn(chunk);
        return;
      }
      const writeFn = this._sink.write;
      if (writeFn !== undefined) {
        writeFn(chunk);
      }
    }
  }

  /** @internal */
  async _close(): Promise<void> {
    if (this._closed) return;
    this._closed = true;
    if (this._sink !== null) {
      const closeAsyncFn = this._sink.closeAsync;
      if (closeAsyncFn !== undefined) {
        await closeAsyncFn();
        return;
      }
      const closeFn = this._sink.close;
      if (closeFn !== undefined) {
        closeFn();
      }
    }
  }

  /**
   * Creates a {@link WritableStreamDefaultWriter} and locks this stream to it
   * (`this.locked = true`).
   *
   * Only one writer may hold a lock at a time; release it with
   * {@link WritableStreamDefaultWriter.releaseLock} before acquiring another
   * writer or calling {@link ReadableStream.pipeTo}.
   *
   * @returns A new writer locked to this stream.
   * @throws {TypeError} If the stream is already locked to another writer.
   *
   * @example
   * ```ts
   * import { WritableStream } from "stream/web";
   *
   * const chunks: number[] = [];
   * const ws = new WritableStream<number>({ write(n) { chunks.push(n); } });
   * const writer = ws.getWriter();
   * await writer.write(42);
   * await writer.close();
   * writer.releaseLock();
   * ```
   */
  getWriter(): WritableStreamDefaultWriter<T> {
    if (this.locked) {
      throw new TypeError("WritableStream is already locked to a writer");
    }
    this.locked = true;
    return new WritableStreamDefaultWriter<T>(this);
  }
}

/**
 * Controller passed to {@link Transformer} callbacks to enqueue transformed
 * output chunks onto a {@link TransformStream}'s readable side or terminate it.
 *
 * @template O - The output chunk type emitted by the transform stream.
 */
export class TransformStreamDefaultController<O> {
  _readable: ReadableStream<O>;

  /**
   * Creates a controller bound to the transform's readable side.
   *
   * @param readable - The {@link ReadableStream} receiving transformed chunks.
   */
  constructor(readable: ReadableStream<O>) {
    this._readable = readable;
  }

  /**
   * Enqueues a transformed output chunk onto the readable side of the
   * {@link TransformStream}.
   *
   * May be called zero, one, or multiple times inside `transformer.transform`
   * or `transformer.flush` to filter, map, or expand chunks.
   *
   * @param chunk - Output chunk to enqueue.
   */
  enqueue(chunk: O): void {
    this._readable._enqueue(chunk);
  }

  /**
   * Closes the readable side of the {@link TransformStream} immediately so
   * downstream readers observe EOF without waiting for the writable side to
   * close.
   *
   * @example
   * ```ts
   * import { TransformStream } from "stream/web";
   *
   * const stopOnZero = new TransformStream<number, number>({
   *   transform(n, ctrl) {
   *     if (n === 0) ctrl.terminate();
   *     else ctrl.enqueue(n);
   *   },
   * });
   * ```
   */
  terminate(): void {
    this._readable._close();
  }
}

/**
 * Transformation callbacks supplied to the {@link TransformStream} constructor.
 *
 * @template I - Input chunk type accepted by the writable side.
 * @template O - Output chunk type emitted by the readable side.
 */
export interface Transformer<I, O> {
  /**
   * Called for each chunk written to the {@link TransformStream.writable} side.
   *
   * @param chunk - The incoming chunk to transform.
   * @param controller - Controller used to enqueue zero or more output chunks.
   */
  transform?: (chunk: I, controller: TransformStreamDefaultController<O>) => void;
  /**
   * Called once when the {@link TransformStream.writable} side is closed,
   * right before the readable side is closed.
   *
   * @param controller - Controller used to enqueue any final output chunks.
   */
  flush?: (controller: TransformStreamDefaultController<O>) => void;
}

/**
 * Connected pair of a {@link WritableStream} and a {@link ReadableStream} that
 * transforms chunks of type `I` into chunks of type `O`.
 *
 * @template I - Input chunk type written to {@link TransformStream.writable}.
 * @template O - Output chunk type read from {@link TransformStream.readable}.
 *
 * @example
 * ```ts
 * import { TransformStream } from "stream/web";
 *
 * const upper = new TransformStream<string, string>({
 *   transform(chunk, ctrl) { ctrl.enqueue(chunk.toUpperCase()); },
 * });
 * ```
 */
export class TransformStream<I, O> {
  /** Readable side yielding transformed output chunks. */
  readable: ReadableStream<O>;
  /** Writable side accepting input chunks to transform. */
  writable: WritableStream<I>;

  /**
   * Creates a new {@link TransformStream} configured with an optional
   * {@link Transformer}.
   *
   * Each chunk written to {@link TransformStream.writable} invokes
   * `transformer.transform(chunk, controller)` if provided; when the writable
   * side closes, `transformer.flush(controller)` (if provided) runs before
   * {@link TransformStream.readable} is closed. Note that if `transformer` or
   * `transformer.transform` is omitted, written chunks are not forwarded
   * automatically.
   *
   * @param transformer - Optional `transform` and `flush` callbacks.
   *
   * @example
   * ```ts
   * import { TransformStream } from "stream/web";
   *
   * let sum = 0;
   * const runningTotal = new TransformStream<number, number>({
   *   transform(n, ctrl) {
   *     sum += n;
   *     ctrl.enqueue(sum);
   *   },
   *   flush(ctrl) {
   *     ctrl.enqueue(sum);
   *   },
   * });
   * ```
   */
  constructor(transformer?: Transformer<I, O>) {
    const readable = new ReadableStream<O>();
    const ctrl = new TransformStreamDefaultController<O>(readable);
    this.readable = readable;
    const transformFn = transformer !== undefined ? transformer.transform : undefined;
    const flushFn = transformer !== undefined ? transformer.flush : undefined;
    this.writable = new WritableStream<I>({
      write: (chunk: I): void => {
        if (transformFn !== undefined) {
          transformFn!(chunk, ctrl);
        }
      },
      close: (): void => {
        if (flushFn !== undefined) {
          flushFn!(ctrl);
        }
        readable._close();
      },
    });
  }
}
