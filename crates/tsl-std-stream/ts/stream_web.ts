// Strongly-typed WHATWG Web Streams (`ReadableStream<T>`, `WritableStream<T>`,
// `TransformStream<I, O>`) for `node:stream/web`.

export interface ReadResult<T> {
  value: T | undefined;
  done: boolean;
}

export class ReadableStreamDefaultController<T> {
  _stream: ReadableStream<T>;

  constructor(stream: ReadableStream<T>) {
    this._stream = stream;
  }

  enqueue(chunk: T): void {
    this._stream._enqueue(chunk);
  }

  close(): void {
    this._stream._close();
  }

  error(e: Error): void {
    this._stream._error(e);
  }
}

export interface UnderlyingSource<T> {
  start?: (controller: ReadableStreamDefaultController<T>) => void;
  pull?: (controller: ReadableStreamDefaultController<T>) => void;
  cancel?: (reason?: string) => void;
}

export class ReadableStreamDefaultReader<T> {
  _stream: ReadableStream<T>;

  constructor(stream: ReadableStream<T>) {
    this._stream = stream;
  }

  read(): Promise<ReadResult<T>> {
    return this._stream._readNext();
  }

  releaseLock(): void {
    this._stream.locked = false;
  }

  async cancel(reason?: string): Promise<void> {
    await this._stream.cancel(reason);
  }
}

export class ReadableStream<T> {
  locked: boolean = false;
  _queue: T[] = [];
  _closed: boolean = false;
  _errored: Error | null = null;
  _waiters: ((res: ReadResult<T>) => void)[] = [];
  _rejecters: ((err: Error) => void)[] = [];
  _source: UnderlyingSource<T> | null;
  _controller: ReadableStreamDefaultController<T>;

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

  _close(): void {
    if (this._closed) return;
    this._closed = true;
    while (this._waiters.length > 0) {
      const resolve = this._waiters.shift()!;
      this._rejecters.shift();
      resolve({ value: undefined, done: true });
    }
  }

  _error(e: Error): void {
    if (this._errored !== null) return;
    this._errored = e;
    while (this._rejecters.length > 0) {
      this._waiters.shift();
      const reject = this._rejecters.shift()!;
      reject(e);
    }
  }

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

  getReader(): ReadableStreamDefaultReader<T> {
    if (this.locked) {
      throw new TypeError("ReadableStream is already locked to a reader");
    }
    this.locked = true;
    return new ReadableStreamDefaultReader<T>(this);
  }

  async cancel(reason?: string): Promise<void> {
    this._close();
    if (this._source !== null) {
      const cancelFn = this._source.cancel;
      if (cancelFn !== undefined) {
        cancelFn(reason);
      }
    }
  }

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

  pipeThrough<O>(transform: TransformStream<T, O>): ReadableStream<O> {
    this.pipeTo(transform.writable);
    return transform.readable;
  }
}

export interface UnderlyingSink<T> {
  write?: (chunk: T) => void;
  writeAsync?: (chunk: T) => Promise<void>;
  close?: () => void;
  closeAsync?: () => Promise<void>;
  abort?: (reason?: string) => void;
}

export class WritableStreamDefaultWriter<T> {
  _stream: WritableStream<T>;

  constructor(stream: WritableStream<T>) {
    this._stream = stream;
  }

  async write(chunk: T): Promise<void> {
    await this._stream._write(chunk);
  }

  async close(): Promise<void> {
    await this._stream._close();
  }

  releaseLock(): void {
    this._stream.locked = false;
  }
}

export class WritableStream<T> {
  locked: boolean = false;
  _closed: boolean = false;
  _sink: UnderlyingSink<T> | null;

  constructor(underlyingSink?: UnderlyingSink<T>) {
    this._sink = underlyingSink !== undefined ? underlyingSink : null;
  }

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

  getWriter(): WritableStreamDefaultWriter<T> {
    if (this.locked) {
      throw new TypeError("WritableStream is already locked to a writer");
    }
    this.locked = true;
    return new WritableStreamDefaultWriter<T>(this);
  }
}

export class TransformStreamDefaultController<O> {
  _readable: ReadableStream<O>;

  constructor(readable: ReadableStream<O>) {
    this._readable = readable;
  }

  enqueue(chunk: O): void {
    this._readable._enqueue(chunk);
  }

  terminate(): void {
    this._readable._close();
  }
}

export interface Transformer<I, O> {
  transform?: (chunk: I, controller: TransformStreamDefaultController<O>) => void;
  flush?: (controller: TransformStreamDefaultController<O>) => void;
}

export class TransformStream<I, O> {
  readable: ReadableStream<O>;
  writable: WritableStream<I>;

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
