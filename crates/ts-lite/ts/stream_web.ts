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
   * Enqueues `chunk` into the readable stream, immediately fulfilling any
   * pending reader request or buffering it for future reads.
   *
   * Ignored if the stream is already closed or errored.
   *
   * @param chunk - The chunk to enqueue.
   */
  enqueue(chunk: T): void {
    this._stream._enqueue(chunk);
  }

  /**
   * Closes the readable stream so subsequent reads resolve with
   * `{ value: undefined, done: true }`.
   */
  close(): void {
    this._stream._close();
  }

  /**
   * Transitions the readable stream into an errored state with `e`, rejecting
   * all pending and future reads.
   *
   * @param e - The error to propagate to readers.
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
   * Reads the next chunk from the stream.
   *
   * @returns A promise resolving to `{ value, done }`, or rejecting if the stream is errored.
   */
  read(): Promise<ReadResult<T>> {
    return this._stream._readNext();
  }

  /**
   * Releases this reader's lock on the underlying {@link ReadableStream} so
   * another reader can be acquired.
   */
  releaseLock(): void {
    this._stream.locked = false;
  }

  /**
   * Cancels the underlying {@link ReadableStream} with an optional reason.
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
   * If `underlyingSource.start` is provided, it is invoked synchronously with
   * the stream's controller.
   *
   * @param underlyingSource - Optional source callbacks controlling chunk production.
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
   * Creates a {@link ReadableStreamDefaultReader} and locks this stream to it.
   *
   * @returns A new reader locked to this stream.
   * @throws {TypeError} If the stream is already locked to another reader.
   */
  getReader(): ReadableStreamDefaultReader<T> {
    if (this.locked) {
      throw new TypeError("ReadableStream is already locked to a reader");
    }
    this.locked = true;
    return new ReadableStreamDefaultReader<T>(this);
  }

  /**
   * Closes the stream and invokes the underlying source's `cancel` callback if
   * defined.
   *
   * @param reason - Optional cancellation reason passed to `underlyingSource.cancel`.
   * @returns A promise that resolves once cancellation completes.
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
   * Pipes all chunks from this readable stream into `dest` and closes `dest`
   * when this stream completes, releasing both locks afterwards.
   *
   * @param dest - The destination {@link WritableStream} to pipe chunks into.
   * @returns A promise that resolves when piping finishes and `dest` is closed.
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
   * Pipes this stream through `transform`'s writable side and returns its
   * readable side for chaining.
   *
   * @template O - Output chunk type produced by `transform`.
   * @param transform - The {@link TransformStream} to pipe chunks through.
   * @returns The readable side of `transform`.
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
   * Writes a single `chunk` to the underlying {@link WritableStream}.
   *
   * @param chunk - The chunk to write.
   * @returns A promise that resolves once the underlying sink accepts the chunk.
   * @throws {TypeError} If the stream is already closed.
   */
  async write(chunk: T): Promise<void> {
    await this._stream._write(chunk);
  }

  /**
   * Closes the underlying {@link WritableStream} and invokes its sink's close
   * handler if provided.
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
   * @param underlyingSink - Optional sink callbacks handling writes and closing.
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
   * Creates a {@link WritableStreamDefaultWriter} and locks this stream to it.
   *
   * @returns A new writer locked to this stream.
   * @throws {TypeError} If the stream is already locked to another writer.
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
   * @param chunk - Output chunk to enqueue.
   */
  enqueue(chunk: O): void {
    this._readable._enqueue(chunk);
  }

  /**
   * Closes the readable side of the {@link TransformStream} immediately.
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
   * @param transformer - Optional `transform` and `flush` callbacks.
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
