/**
 * Built-in iterator result types ({@link IteratorYieldResult},
 * {@link IteratorReturnResult}, {@link IteratorResult}), synchronous
 * {@link Generator}, and asynchronous {@link AsyncGenerator}.
 *
 * @example
 * ```ts
 * function* range(n: number): Generator<number> {
 *   for (let i = 0; i < n; i++) {
 *     yield i;
 *   }
 * }
 * for (const x of range(3)) {
 *   console.log(x);
 * }
 * ```
 *
 * @module
 */

/**
 * Result produced by an iterator's `next()` method when yielding a value.
 *
 * @template T - Type of the yielded value.
 */
interface IteratorYieldResult<T> {
  /** The yielded value. */
  value: T;
  /** `false` while the iterator has not yet completed. */
  done: false;
}

/**
 * Result produced by an iterator's `next()` or `return()` method once
 * iteration has completed.
 *
 * @template TReturn - Type of the final return value.
 */
interface IteratorReturnResult<TReturn> {
  /** The final return value of the completed iterator. */
  value: TReturn;
  /** `true` indicating the iterator has finished. */
  done: true;
}

/**
 * Discriminated union returned by {@link Generator.next} and
 * {@link AsyncGenerator.next}.
 *
 * @template T - Type of yielded values.
 * @template TReturn - Type of the final return value (defaults to `undefined`).
 */
type IteratorResult<T, TReturn = undefined> =
  | IteratorYieldResult<T>
  | IteratorReturnResult<TReturn>;

/**
 * A synchronous generator object returned by calling a `function*` generator
 * function.
 *
 * Implements the iterable and iterator protocols (`next`, `return`, `throw`,
 * and `[Symbol.iterator]`), allowing consumption via `for...of` loops or
 * manual stepping.
 *
 * @template T - Type of values yielded by the generator.
 * @template TReturn - Type of the value returned when the generator finishes (defaults to `void`).
 * @template TNext - Type of values sent into the generator via {@link next} (defaults to `undefined`).
 */
class Generator<T, TReturn = void, TNext = undefined> {
  /** Most recently yielded value. */
  value!: T;
  /** Final return value once the generator has completed. */
  ret!: TReturn;
  /** Value passed into the generator by the most recent {@link next} call. */
  sent: TNext | undefined = undefined;
  /** `true` once the generator has finished executing or been closed. */
  done: boolean = false;
  /** Resume mode used by the compiled generator state machine (`0`: next, `1`: return, `2`: throw, `3`: close). */
  mode: i32 = 0;
  /** Error injected by {@link throw} to be raised at the current suspension point. */
  thrown: Error | null = null;
  private started: boolean = false;
  /**
   * Creates a new `Generator` backed by a compiled step function.
   *
   * @param step - State-machine step function that advances to the next `yield` and returns `true`, or stores the return value and returns `false`.
   */
  constructor(private step: (g: Generator<T, TReturn, TNext>) => boolean) {}
  /**
   * Advances the generator state machine to the next `yield` point.
   *
   * @returns `true` if a new value was yielded into {@link value}; `false` if the generator has finished.
   */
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
  /**
   * Resumes execution of the generator until the next `yield` or completion.
   *
   * @param v - Optional value delivered as the result of the suspended `yield` expression.
   * @returns An {@link IteratorResult} containing the yielded or returned value and `done` flag.
   */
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
  /**
   * Requests early completion of the generator with the given return value,
   * running any enclosing `finally` blocks.
   *
   * @param v - Optional return value to complete the generator with.
   * @returns An {@link IteratorResult} (typically `{ value: v, done: true }`, unless a `finally` block yields).
   */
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
  /**
   * Injects an error at the generator's current suspension point.
   *
   * If the generator has not started or has already finished, `e` is thrown
   * immediately.
   *
   * @param e - Error to throw inside the generator.
   * @returns An {@link IteratorResult} if the error is caught inside the generator.
   * @throws {Error} Re-throws `e` (or a new error) if uncaught by the generator.
   */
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
  /**
   * Returns this generator itself so it can be iterated directly with `for...of`.
   *
   * @returns This `Generator` instance.
   */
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
 * An asynchronous generator object returned by calling an `async function*`
 * generator function.
 *
 * Queues concurrent {@link next} requests and settles each returned promise on
 * `yield`, `return`, or an uncaught error. Implements `[Symbol.asyncIterator]`
 * for use with `for await...of` loops.
 *
 * @template T - Type of values yielded by the async generator.
 * @template TReturn - Type of the value returned when the async generator finishes (defaults to `void`).
 * @template TNext - Type of values sent into the async generator via {@link next} (defaults to `undefined`).
 */
class AsyncGenerator<T, TReturn = void, TNext = undefined> {
  /** Value passed into the generator by the active {@link next} request. */
  sent: TNext | undefined = undefined;
  private ret!: TReturn;
  private done: boolean = false;
  private running: boolean = false;
  private current: Promise<IteratorResult<T, TReturn>> | null = null;
  private queue: __AsyncGenReq<T, TReturn, TNext>[] = [];
  private qHead: i32 = 0;
  private step!: () => void;
  /** Creates a new `AsyncGenerator` instance. */
  constructor() {}
  __init(step: () => void): void {
    this.step = step;
  }
  /**
   * Queues a step to resume the async generator until the next `yield`,
   * completion, or uncaught error.
   *
   * @param v - Optional value delivered as the result of the suspended `yield` expression.
   * @returns A `Promise` resolving to the next {@link IteratorResult}, or rejecting if the generator throws.
   */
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
  /**
   * Returns this async generator itself so it can be consumed directly with
   * `for await...of`.
   *
   * @returns This `AsyncGenerator` instance.
   */
  [Symbol.asyncIterator](): AsyncGenerator<T, TReturn, TNext> {
    return this;
  }
}
