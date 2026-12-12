// Iterators, sync generators (`Generator`), and async generators (`AsyncGenerator`).

/** The yielded result of an iterator's `next()`. */
interface IteratorYieldResult<T> {
  value: T;
  done: false;
}

/** The final result of an iterator's `next()`. */
interface IteratorReturnResult<TReturn> {
  value: TReturn;
  done: true;
}

/** The result of `Generator.next()` / `AsyncGenerator.next()`. */
type IteratorResult<T, TReturn = undefined> =
  | IteratorYieldResult<T>
  | IteratorReturnResult<TReturn>;

/**
 * A running generator function (design doc, M7.9 / C7c): `step` runs it to
 * the next `yield` (storing the value) and returns false when it has
 * finished (storing the return value in `ret`).
 */
class Generator<T, TReturn = void, TNext = undefined> {
  value!: T;
  ret!: TReturn;
  sent: TNext | undefined = undefined;
  done: boolean = false;
  mode: i32 = 0;
  thrown: Error | null = null;
  private started: boolean = false;
  constructor(private step: (g: Generator<T, TReturn, TNext>) => boolean) {}
  /** Runs to the next value; false once finished. */
  advance(): boolean {
    if (this.done) {
      return false;
    }
    this.started = true;
    try {
      if (this.step(this)) {
        return true;
      }
    } catch (e) {
      this.done = true;
      throw e;
    }
    this.done = true;
    return false;
  }
  next(v?: TNext): IteratorResult<T, TReturn> {
    if (this.done) {
      return { value: this.ret, done: true };
    }
    this.mode = 0;
    this.sent = v;
    if (this.advance()) {
      return { value: this.value, done: false };
    }
    return { value: this.ret, done: true };
  }
  return(v?: TReturn): IteratorResult<T, TReturn> {
    if (v !== undefined) {
      this.ret = v;
    }
    if (this.done || !this.started) {
      this.done = true;
      return { value: this.ret, done: true };
    }
    this.mode = 1;
    if (this.advance()) {
      return { value: this.value, done: false };
    }
    return { value: this.ret, done: true };
  }
  throw(e: Error): IteratorResult<T, TReturn> {
    if (this.done || !this.started) {
      this.done = true;
      throw e;
    }
    this.mode = 2;
    this.thrown = e;
    if (this.advance()) {
      return { value: this.value, done: false };
    }
    return { value: this.ret, done: true };
  }
  __close(): void {
    if (this.done || !this.started) {
      this.done = true;
      return;
    }
    this.mode = 3;
    this.advance();
  }
  [Symbol.iterator](): Generator<T, TReturn, TNext> {
    return this;
  }
}

/** A queued `next(v)` call on an `AsyncGenerator`. */
class __AsyncGenReq<T, TReturn, TNext> {
  constructor(
    public promise: Promise<IteratorResult<T, TReturn>>,
    public sent: TNext | undefined,
  ) {}
}

/**
 * A running `async function*` generator (C7c): queues `next(v)` requests
 * and settles each promise on `yield`, `return`, or an uncaught error.
 */
class AsyncGenerator<T, TReturn = void, TNext = undefined> {
  sent: TNext | undefined = undefined;
  private ret!: TReturn;
  private done: boolean = false;
  private running: boolean = false;
  private current: Promise<IteratorResult<T, TReturn>> | null = null;
  private queue: __AsyncGenReq<T, TReturn, TNext>[] = [];
  private qHead: i32 = 0;
  private step!: () => void;
  constructor() {}
  __init(step: () => void): void {
    this.step = step;
  }
  next(v?: TNext): Promise<IteratorResult<T, TReturn>> {
    const p = new Promise<IteratorResult<T, TReturn>>();
    if (this.done && !this.running) {
      p.fulfill({ value: this.ret, done: true });
      return p;
    }
    this.queue.push(new __AsyncGenReq<T, TReturn, TNext>(p, v));
    if (!this.running) {
      this.pump();
    }
    return p;
  }
  private pump(): void {
    if (this.qHead >= this.queue.length) {
      this.queue = [];
      this.qHead = 0;
      this.running = false;
      this.current = null;
      return;
    }
    const req = this.queue[this.qHead];
    this.qHead++;
    if (this.done) {
      req.promise.fulfill({ value: this.ret, done: true });
      this.pump();
      return;
    }
    this.running = true;
    this.current = req.promise;
    this.sent = req.sent;
    this.step();
  }
  __yield(v: T): void {
    const p = this.current!;
    this.current = null;
    p.fulfill({ value: v, done: false });
    __queueMicrotask((): void => this.pump());
  }
  __return(v: TReturn): void {
    this.done = true;
    this.ret = v;
    const p = this.current!;
    this.current = null;
    p.fulfill({ value: v, done: true });
    __queueMicrotask((): void => this.pump());
  }
  __fail(e: Error): void {
    this.done = true;
    const p = this.current!;
    this.current = null;
    p.fail(e);
    __queueMicrotask((): void => this.pump());
  }
  [Symbol.asyncIterator](): AsyncGenerator<T, TReturn, TNext> {
    return this;
  }
}
