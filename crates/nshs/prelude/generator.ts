/**
 * Built-in iterator result types ({@link IteratorYieldResult},
 * {@link IteratorReturnResult}, {@link IteratorResult}), synchronous
 * {@link Generator}, and asynchronous {@link AsyncGenerator}.
 *
 * @remarks
 * Synchronous `function*` functions return a {@link Generator}, which is lazy:
 * the body does not start executing until the first call to
 * {@link Generator.next} (or entry into a `for...of` loop). Asynchronous
 * `async function*` functions return an {@link AsyncGenerator}, which queues
 * concurrent {@link AsyncGenerator.next} calls in FIFO order and integrates
 * with `for await...of`.
 *
 * @example
 * ```ts
 * function* range(n: number): Generator<number> {
 *   for (let i = 0; i < n; i++) {
 *     yield i;
 *   }
 * }
 * for (const x of range(3)) {
 *   console.log(x); // 0, 1, 2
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
 * Discriminated union returned by {@link Generator.next},
 * {@link Generator.return}, {@link Generator.throw}, and
 * {@link AsyncGenerator.next}.
 *
 * Narrow on the `done` property to distinguish yielded values (`done === false`)
 * from the final return value (`done === true`).
 *
 * @template T - Type of yielded values.
 * @template TReturn - Type of the final return value (defaults to `undefined`).
 *
 * @example
 * ```ts
 * function inspect(res: IteratorResult<number, string>): string {
 *   if (res.done) {
 *     return "returned: " + res.value;
 *   }
 *   return "yielded: " + res.value;
 * }
 * ```
 */
type IteratorResult<T, TReturn = undefined> =
  | IteratorYieldResult<T>
  | IteratorReturnResult<TReturn>;

/**
 * Something that can be iterated with `for...of` / spread: arrays, strings,
 * tuples, `Map`, `Set`, generators and classes with `[Symbol.iterator]`.
 *
 * @remarks
 * Use it as a constraint of a generic function (`<I extends Iterable<T>>`):
 * each call is compiled for the actual iterable type, without a run-time
 * interface. `I extends Iterable<infer T> ? T : never` gives the element
 * type.
 *
 * @template T - The element type.
 */
interface Iterable<T> {
  [Symbol.iterator](): Generator<T>;
}

/**
 * An object that produces values with `next()`: generators, and classes
 * with a `next()` method returning an {@link IteratorResult}.
 *
 * @remarks
 * A class may declare `next()` without the parameter (as in TypeScript).
 * The defaults of `TReturn` and `TNext` are those of {@link Generator}
 * (TypeScript uses `any`, which nshs does not have).
 *
 * @template T - Type of the produced values.
 * @template TReturn - Type of the final return value.
 * @template TNext - Type of the value `next()` accepts.
 *
 * @example
 * ```ts
 * class Countdown implements Iterator<number> {
 *   constructor(private n: number) {}
 *   next(): IteratorResult<number, void> {
 *     return this.n > 0 ? { value: this.n--, done: false } : { value: undefined, done: true };
 *   }
 * }
 * const it: Iterator<number> = new Countdown(2);
 * console.log(it.next().value, it.next().value); // 2 1
 * ```
 */
interface Iterator<T, TReturn = any, TNext = undefined> {
  next(v?: TNext): IteratorResult<T, TReturn>;
  return?(v?: TReturn): IteratorResult<T, TReturn>;
  throw?(e: Error): IteratorResult<T, TReturn>;
}

/** The iterators of arrays, collections and strings. */
type ArrayIterator<T> = Generator<T>;
type MapIterator<T> = Generator<T>;
type SetIterator<T> = Generator<T>;
type StringIterator<T> = Generator<T>;
type RegExpStringIterator<T> = Generator<T>;

/**
 * An {@link Iterator} that is also {@link Iterable} (returns itself or a
 * generator from `[Symbol.iterator]()`), such as every generator.
 *
 * @template T - Type of the produced values.
 * @template TReturn - Type of the final return value.
 * @template TNext - Type of the value `next()` accepts.
 */
interface IterableIterator<T, TReturn = void, TNext = undefined> {
  next(v?: TNext): IteratorResult<T, TReturn>;
  return?(v?: TReturn): IteratorResult<T, TReturn>;
  throw?(e: Error): IteratorResult<T, TReturn>;
  [Symbol.iterator](): Generator<T, TReturn, TNext>;
}

/**
 * Something that can be iterated with `for await...of`: async generators
 * and classes with `[Symbol.asyncIterator]`.
 *
 * @remarks
 * Use it as a constraint of a generic function, like {@link Iterable}.
 *
 * @template T - The element type.
 */
interface AsyncIterable<T> {
  [Symbol.asyncIterator](): AsyncGenerator<T>;
}

/**
 * An object that produces values asynchronously with `next()`: async
 * generators, and classes with a `next()` returning a promise of an
 * {@link IteratorResult}.
 *
 * @template T - Type of the produced values.
 * @template TReturn - Type of the final return value.
 * @template TNext - Type of the value `next()` accepts.
 */
interface AsyncIterator<T, TReturn = void, TNext = undefined> {
  next(v?: TNext): Promise<IteratorResult<T, TReturn>>;
  return?(v?: TReturn): Promise<IteratorResult<T, TReturn>>;
  throw?(e: Error): Promise<IteratorResult<T, TReturn>>;
}

/**
 * An {@link AsyncIterator} that is also {@link AsyncIterable}, such as every
 * async generator.
 *
 * @template T - Type of the produced values.
 * @template TReturn - Type of the final return value.
 * @template TNext - Type of the value `next()` accepts.
 */
interface AsyncIterableIterator<T, TReturn = void, TNext = undefined> {
  next(v?: TNext): Promise<IteratorResult<T, TReturn>>;
  return?(v?: TReturn): Promise<IteratorResult<T, TReturn>>;
  throw?(e: Error): Promise<IteratorResult<T, TReturn>>;
  [Symbol.asyncIterator](): AsyncGenerator<T, TReturn, TNext>;
}

/** The array {@link __allOf} wants all the values in, for a step of
 * an iterator of the library with the mode 4: it may push them there and end
 * instead of giving the next one. */
let __wanted: unknown = null;

/**
 * A synchronous generator object returned by calling a `function*` generator
 * function.
 *
 * Implements the iterable and iterator protocols (`next`, `return`, `throw`,
 * and `[Symbol.iterator]`), allowing consumption via `for...of` loops or
 * manual stepping.
 *
 * @remarks
 * Execution is suspended initially; calling {@link next} for the first time
 * runs up to the first `yield` (any argument passed to the very first `next()`
 * is ignored because no `yield` expression is suspended yet). Once a generator
 * completes or throws an uncaught error, {@link done} becomes `true` and
 * subsequent calls to {@link next} return `{ value: undefined, done: true }`
 * without re-entering the body.
 *
 * @template T - Type of values yielded by the generator.
 * @template TReturn - Type of the value returned when the generator finishes (defaults to `void`).
 * @template TNext - Type of values sent into the generator via {@link next} (defaults to `undefined`).
 *
 * @example
 * Two-way communication with a generator via `next(value)`:
 * ```ts
 * function* accumulator(): Generator<number, number, number> {
 *   let total = 0;
 *   while (total < 10) {
 *     const delta = yield total;
 *     total += delta;
 *   }
 *   return total;
 * }
 * const g = accumulator();
 * console.log(g.next());   // { value: 0, done: false }
 * console.log(g.next(4));  // { value: 4, done: false }
 * console.log(g.next(7));  // { value: 11, done: true }
 * ```
 */
class Generator<T, TReturn = void, TNext = undefined> {
  /** Most recently yielded value. */
  value!: T;
  /** Final return value once the generator has completed. */
  ret!: TReturn;
  /** Never assigned: `undefined`, the value of the results after the one
   * that completes the generator (as in JavaScript). */
  private readonly none!: TReturn;
  /** Value passed into the generator by the most recent {@link next} call. */
  sent: TNext | undefined = undefined;
  /** `true` once the generator has finished executing or been closed. */
  done: boolean = false;
  /** Resume mode used by the compiled generator state machine (`0`: next, `1`: return, `2`: throw, `3`: close, `4`: all at once, see {@link __allOf}). */
  mode: i32 = 0;
  /** Error injected by {@link throw} to be raised at the current suspension point. */
  thrown: Error | null = null;
  /** Whether it was resumed before. */
  started: boolean = false;
  /**
   * Creates a new `Generator` backed by a compiled step function.
   *
   * @param step - State-machine step function that advances to the next `yield` and returns `true`, or stores the return value and returns `false`.
   * @param kind - What it is when it is the iterator of an array, a string or a collection (`Array Iterator`), which has no `return()` in JavaScript: a `break` or a pattern leaves it as it is, to go on from.
   */
  constructor(
    private step: (g: Generator<T, TReturn, TNext>) => boolean,
    public kind: string = "",
  ) {}
  get [Symbol.toStringTag](): string {
    return this.kind === "" ? "Generator" : this.kind;
  }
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
   * @remarks
   * On the first invocation, execution begins at the top of the generator body
   * and `v` is ignored. On subsequent invocations, `v` becomes the result of
   * the paused `yield` expression. If the generator has already finished,
   * returns `{ value: undefined, done: true }` without resuming.
   *
   * @param v - Optional value delivered as the result of the suspended `yield` expression.
   * @returns An {@link IteratorResult} containing the yielded or returned value and `done` flag.
   *
   * @example
   * ```ts
   * function* letters(): Generator<string, string> {
   *   yield "a";
   *   yield "b";
   *   return "done";
   * }
   * const g = letters();
   * console.log(g.next()); // { value: "a", done: false }
   * console.log(g.next()); // { value: "b", done: false }
   * console.log(g.next()); // { value: "done", done: true }
   * ```
   */
  next(v?: TNext): IteratorResult<T, TReturn> {
    if (this.done) {
      return { value: this.none, done: true };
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
   * @remarks
   * If the generator has not started yet or is already finished, it is marked
   * {@link done} immediately and `{ value: v, done: true }` is returned
   * without entering the body. If an active `finally` block itself executes a
   * `yield`, `return()` returns `{ value, done: false }` and the generator
   * stays open until the `finally` block completes.
   *
   * @param v - Optional return value to complete the generator with.
   * @returns An {@link IteratorResult} (typically `{ value: v, done: true }`, unless a `finally` block yields).
   *
   * @example
   * ```ts
   * function* count(): Generator<number, number> {
   *   try {
   *     yield 1;
   *     yield 2;
   *     return 3;
   *   } finally {
   *     console.log("cleanup");
   *   }
   * }
   * const g = count();
   * console.log(g.next());     // { value: 1, done: false }
   * console.log(g.return(99)); // logs "cleanup", returns { value: 99, done: true }
   * ```
   */
  return(v?: TReturn): IteratorResult<T, TReturn> {
    this.ret = v!;
    if (this.kind !== "") {
      return { value: this.ret, done: true };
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
   * @remarks
   * If the generator has not yet started or has already completed, it is marked
   * {@link done} and `e` is thrown immediately to the caller. Otherwise, the
   * suspended `yield` expression throws `e`; if a `try...catch` block inside
   * the generator catches it, execution continues normally and `throw()`
   * returns the next {@link IteratorResult}.
   *
   * @param e - Error to throw inside the generator.
   * @returns An {@link IteratorResult} if the error is caught inside the generator.
   * @throws {Error} Re-throws `e` (or a new error) if uncaught by the generator.
   *
   * @example
   * ```ts
   * function* resilient(): Generator<string> {
   *   try {
   *     yield "ready";
   *   } catch (err) {
   *     yield "recovered: " + err.message;
   *   }
   * }
   * const g = resilient();
   * console.log(g.next());                       // { value: "ready", done: false }
   * console.log(g.throw(new Error("boom")));     // { value: "recovered: boom", done: false }
   * ```
   */
  throw(e: any): IteratorResult<T, TReturn> {
    if (this.done || !this.started || this.kind !== "") {
      this.done = true;
      throw e;
    }
    this.mode = 2;
    this.thrown = __thrown(e);
    if (this.advance()) {
      return { value: this.value, done: false };
    }
    return { value: this.ret, done: true };
  }
  __close(): void {
    if (this.kind !== "") {
      return;
    }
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

/** Pushes all the values of `g` there are to `out`: `[...g]`. (Not a method,
 * which each kind of generator would have, used or not.) */
function __allOf<T, R, N>(g: Generator<T, R, N>, out: T[]): void {
  if (!g.started && g.kind !== "") {
    __wanted = out;
    g.mode = 4;
    const more = g.advance();
    g.mode = 0;
    __wanted = null;
    if (!more) {
      return;
    }
    out.push(g.value);
  }
  while (g.advance()) {
    out.push(g.value);
  }
}

/** A queued `next(v)` call on an `AsyncGenerator`. */
class __AsyncGenReq<T, TReturn, TNext> {
  promise: Promise<IteratorResult<T, TReturn>> = new Promise<IteratorResult<T, TReturn>>();
  /** `mode` as the generator's; `ret` for a `return`, `thrown` a `throw`. */
  constructor(
    public mode: i32,
    public sent: TNext | undefined,
    public ret: TReturn,
    public thrown: Error | null,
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
 * @remarks
 * Multiple calls to {@link next} before the previous step settles are placed in
 * an internal FIFO queue and processed sequentially, ensuring that the
 * generator body never runs re-entrantly. Once the generator returns or throws
 * an uncaught error, any remaining queued and future {@link next} calls resolve
 * immediately with `{ value: ret, done: true }`.
 *
 * @template T - Type of values yielded by the async generator.
 * @template TReturn - Type of the value returned when the async generator finishes (defaults to `void`).
 * @template TNext - Type of values sent into the async generator via {@link next} (defaults to `undefined`).
 *
 * @example
 * Consuming an `async function*` with `for await...of`:
 * ```ts
 * async function* streamPages(): AsyncGenerator<string> {
 *   yield await Promise.resolve("page-1");
 *   yield await Promise.resolve("page-2");
 * }
 *
 * for await (const page of streamPages()) {
 *   console.log(page);
 * }
 * ```
 */
class AsyncGenerator<T, TReturn = void, TNext = undefined> {
  /** Value passed into the generator by the active {@link next} request. */
  sent: TNext | undefined = undefined;
  /** The value of the `return` that ends the generator. */
  ret!: TReturn;
  /** Never assigned: `undefined`, the value of the results after the one
   * that completes the generator (as in JavaScript). */
  private readonly none!: TReturn;
  /** How a `yield` resumes: 0 by `next`, 1 by `return`, 2 by `throw`. */
  mode: i32 = 0;
  /** What a `throw` resumes a `yield` with. */
  thrown: Error | null = null;
  private started: boolean = false;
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
   * @remarks
   * Calls made while an earlier step is still awaiting an asynchronous
   * operation are queued in FIFO order and drained sequentially on the
   * microtask queue. If the generator has already finished and no step is in
   * flight, returns an already-fulfilled promise resolving to
   * `{ value: ret, done: true }`.
   *
   * @param v - Optional value delivered as the result of the suspended `yield` expression.
   * @returns A `Promise` resolving to the next {@link IteratorResult}, or rejecting if the generator throws.
   *
   * @example
   * Stepping through an `AsyncGenerator` manually:
   * ```ts
   * async function* ticker(): AsyncGenerator<number, string> {
   *   yield await Promise.resolve(1);
   *   yield await Promise.resolve(2);
   *   return "finished";
   * }
   * const ag = ticker();
   * console.log(await ag.next()); // { value: 1, done: false }
   * console.log(await ag.next()); // { value: 2, done: false }
   * console.log(await ag.next()); // { value: "finished", done: true }
   * ```
   */
  next(v?: TNext): Promise<IteratorResult<T, TReturn>> {
    if (this.done && !this.running) {
      const p = new Promise<IteratorResult<T, TReturn>>();
      p.fulfill({ value: this.none, done: true });
      return p;
    }
    return this.ask(new __AsyncGenReq<T, TReturn, TNext>(0, v, this.none, null));
  }
  /**
   * Ends the generator as if the suspended `yield` were `return v`, running
   * any enclosing `finally` blocks. (`for await...of` calls it when its loop
   * is left early.)
   *
   * @param v - The generator's return value.
   * @returns A `Promise` of `{ value: v, done: true }`, or of what a
   *   `finally` block yields.
   */
  return(v?: TReturn): Promise<IteratorResult<T, TReturn>> {
    return this.ask(new __AsyncGenReq<T, TReturn, TNext>(1, undefined, v!, null));
  }
  /**
   * Throws `e` from the suspended `yield`.
   *
   * @param e - The error to throw.
   * @returns A `Promise` of the next {@link IteratorResult}, rejected when
   *   the generator does not catch `e`.
   */
  throw(e: any): Promise<IteratorResult<T, TReturn>> {
    return this.ask(new __AsyncGenReq<T, TReturn, TNext>(2, undefined, this.none, __thrown(e)));
  }
  private ask(req: __AsyncGenReq<T, TReturn, TNext>): Promise<IteratorResult<T, TReturn>> {
    this.queue.push(req);
    if (!this.running) {
      this.pump();
    }
    return req.promise;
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
    if (req.mode !== 0 && !this.started) {
      this.done = true;
    }
    if (this.done) {
      if (req.mode === 2) {
        req.promise.fail(req.thrown!);
      } else {
        req.promise.fulfill({ value: req.ret, done: true });
      }
      this.pump();
      return;
    }
    this.started = true;
    this.running = true;
    this.mode = req.mode;
    this.ret = req.ret;
    this.thrown = req.thrown;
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

/** The values of `xs`, one member of a union a `for...of` iterates, as those
 * of all its members (`U`, which includes `T`). */
function* __valuesOf<T, U>(xs: Iterable<T>): Generator<U> {
  for (const x of xs) yield x;
}

/** A generator of the values of `it`, an iterator written by hand, for an
 * {@link Iterable}. */
function* __iterated<T>(it: Iterator<T>): Generator<T> {
  let open = false;
  try {
    for (;;) {
      const r = it.next();
      if (r.done) return;
      open = true;
      yield r.value;
      open = false;
    }
  } finally {
    if (open) it.return?.();
  }
}

/** As {@link __iterated}, of an iterator whose results have another type. */
function* __iteratedByName<T>(it: any): Generator<T> {
  let open = false;
  try {
    for (;;) {
      const r = it.next();
      if (r.done) return;
      open = true;
      yield r.value as T;
      open = false;
    }
  } finally {
    if (open && it.return !== undefined) it.return();
  }
}

/** As {@link __iterated}, for an {@link AsyncIterable}. */
async function* __asyncIterated<T>(it: AsyncIterator<T>): AsyncGenerator<T> {
  let open = false;
  try {
    for (;;) {
      const r = await it.next();
      if (r.done) return;
      open = true;
      yield r.value;
      open = false;
    }
  } finally {
    if (open) await it.return?.();
  }
}

/** As {@link __asyncIterated}, of an iterator whose results have another
 * type. */
async function* __asyncIteratedByName<T>(it: any): AsyncGenerator<T> {
  let open = false;
  try {
    for (;;) {
      const r = await it.next();
      if (r.done) return;
      open = true;
      yield r.value as T;
      open = false;
    }
  } finally {
    if (open && it.return !== undefined) await it.return();
  }
}

/** As {@link __valuesOf}, for an async member of what a `for await...of`
 * iterates. */
async function* __asyncValuesOf<T, U>(xs: AsyncIterable<T>): AsyncGenerator<U> {
  for await (const x of xs) yield x;
}

/** As {@link __asyncValuesOf}, for a sync member: its values awaited. */
async function* __awaitedValuesOf<T, U>(xs: Iterable<T>): AsyncGenerator<U> {
  for (const x of xs) yield await x;
}
