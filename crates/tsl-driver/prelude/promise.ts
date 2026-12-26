/**
 * Built-in {@link Promise} implementation and settled-result types
 * ({@link PromiseFulfilledResult}, {@link PromiseRejectedResult},
 * {@link PromiseSettledResult}), backed by the runtime microtask queue.
 *
 * @remarks
 * All promise reaction callbacks (`then`, `catch`, `finally`, and `onSettled`)
 * execute asynchronously as microtasks after the current synchronous turn
 * finishes, in FIFO registration order. The VM drains the microtask queue
 * automatically after module evaluation and after each timer or host callback.
 *
 * @example
 * ```ts
 * const p = Promise.resolve(21).then((x) => x * 2);
 * const value = await p; // 42
 * ```
 *
 * @module
 */

/** Callbacks of settled promises waiting to run (the microtask queue). */
let __microtasks: ((() => void) | null)[] = [];
let __microtaskHead: i32 = 0;
let __microtaskTail: i32 = 0;

function __queueMicrotask(f: () => void): void {
  const q = __microtasks;
  const tail = __microtaskTail;
  if (tail >= 0 && tail < q.length) {
    q[tail] = f;
  } else {
    q.push(f);
  }
  __microtaskTail = tail + 1;
}

/**
 * Runs queued callbacks (and those they queue) until none are left. The
 * VM calls it after loading the module; hosts call it through
 * `Vm::run_microtasks` after calling into TypeScript.
 */
export function __runMicrotasks(): void {
  while (__microtaskHead < __microtaskTail) {
    const q = __microtasks;
    const head = __microtaskHead;
    let f: (() => void) | null = null;
    if (head >= 0 && head < q.length) {
      f = q[head];
      q[head] = null;
    }
    const next = head + 1;
    if (next === __microtaskTail) {
      __microtaskHead = 0;
      __microtaskTail = 0;
      if (q.length > 256) {
        __microtasks = [];
      }
    } else {
      __microtaskHead = next;
    }
    if (f !== null) {
      f();
    }
  }
  // Promises rejected with no handler by the time no callback is left
  // (Node's unhandled rejections): the first one's reason thrown.
  if (__unhandled.length > 0) {
    const list = __unhandled;
    __unhandled = [];
    for (let i: i32 = 0; i >= 0 && i < list.length; i++) {
      if (!list[i].isHandled()) {
        throw list[i].settledReason()!;
      }
    }
  }
}

/** Promises rejected while they had no handler (they may get one later). */
let __unhandled: __AnyPromise[] = [];

/**
 * Represents the eventual completion (or failure) of an asynchronous operation
 * and its resulting value.
 *
 * In addition to the standard ECMAScript `Promise` API, ts-lite exposes
 * {@link fulfill}, {@link fail}, {@link onSettled}, {@link isSettled}, and
 * {@link unwrap} for direct settlement and host integration.
 *
 * @remarks
 * A `Promise` starts in the pending state and transitions at most once to
 * either fulfilled (with a value of type `T`) or rejected (with an
 * {@link Error}). Once settled, its state and outcome are immutable and any
 * subsequent calls to `resolve`/`reject` (or {@link fulfill}/{@link fail}) are
 * silently ignored.
 *
 * @template T - Type of the fulfilled value.
 *
 * @example
 * Creating and chaining a `Promise`:
 * ```ts
 * const p = new Promise<number>((resolve) => {
 *   resolve(21);
 * })
 *   .then((n) => n * 2)
 *   .catch(() => 0);
 * console.log(await p); // 42
 * ```
 */
/**
 * What every `Promise<T>` is, whatever its `T`: a promise reached through
 * `unknown` or `any` (its type argument not known statically) is followed
 * through this class (`Promise.resolve`, `await`).
 */
abstract class __AnyPromise {
  /** Calls `f` once this promise settles: with its value, or its reason
   * (`failed`). */
  abstract followSettled(f: (failed: boolean, value: unknown, reason: Error | undefined) => void): void;
  /** 0: pending, 1: fulfilled, 2: rejected. */
  abstract settledState(): i32;
  /** The fulfilled value (once fulfilled). */
  abstract settledValue(): unknown;
  /** The rejection reason (once rejected). */
  abstract settledReason(): Error | undefined;
  /** Whether a callback was ever registered for this promise. */
  abstract isHandled(): boolean;
}

class Promise<T> extends __AnyPromise {
  /** 0: pending, 1: fulfilled, 2: rejected. */
  private state: i32 = 0;
  /** The fulfilled value once settled (uninitialized while pending or rejected). */
  value!: T;
  private reason: Error | undefined = undefined;
  private reaction1: (() => void) | undefined = undefined;
  private reactions: (() => void)[] | undefined = undefined;
  private handled: boolean = false;
  /**
   * Creates a new `Promise`.
   *
   * If `executor` is provided, it runs synchronously with `resolve` and
   * `reject` callbacks; any synchronous error thrown by `executor` rejects the
   * promise. When omitted, the promise starts pending and can be settled later
   * via {@link fulfill} or {@link fail}.
   *
   * @param executor - Optional executor function receiving `resolve` and `reject` callbacks.
   *
   * @example
   * Standard executor form:
   * ```ts
   * const delayed = new Promise<string>((resolve, reject) => {
   *   setTimeout(() => resolve("ready"), 10);
   * });
   * console.log(await delayed); // "ready"
   * ```
   *
   * @example
   * Deferred settlement without an executor:
   * ```ts
   * const deferred = new Promise<number>();
   * deferred.fulfill(7);
   * console.log(await deferred); // 7
   * ```
   */
  constructor(executor?: (resolve: (value: T) => void, reject: (reason: Error) => void) => void) {
    super();
    if (executor !== undefined) {
      this.runExecutor(executor);
    }
  }
  private runExecutor(
    executor: (resolve: (value: T) => void, reject: (reason: Error) => void) => void,
  ): void {
    try {
      executor(
        (v: T): void => this.fulfill(v),
        (e: Error): void => this.fail(e),
      );
    } catch (e) {
      this.fail(e);
    }
  }
  /**
   * Transitions the promise to the fulfilled state with `value` if it is still
   * pending. Subsequent calls after settlement are ignored.
   *
   * Any registered settlement reactions are queued onto the microtask queue in
   * registration order.
   *
   * @param value - Value with which to fulfill the promise.
   *
   * @example
   * ```ts
   * const p = new Promise<string>();
   * p.fulfill("ok");
   * p.fulfill("ignored");
   * console.log(await p); // "ok"
   * ```
   */
  fulfill(value: T): void {
    if (this.state !== 0) {
      return;
    }
    this.value = value;
    this.state = 1;
    const r1 = this.reaction1;
    if (r1 !== undefined) {
      this.reaction1 = undefined;
      __queueMicrotask(r1);
      if (this.reactions !== undefined) {
        this.settleRest();
      }
    }
  }
  /**
   * Transitions the promise to the rejected state with `reason` if it is still
   * pending. Subsequent calls after settlement are ignored.
   *
   * Any registered settlement reactions are queued onto the microtask queue in
   * registration order.
   *
   * @param reason - Error describing why the promise was rejected.
   *
   * @example
   * ```ts
   * const p = new Promise<number>();
   * p.fail(new Error("aborted"));
   * const recovered = await p.catch(() => -1); // -1
   * ```
   */
  fail(reason: Error): void {
    if (this.state !== 0) {
      return;
    }
    this.reason = reason;
    this.state = 2;
    if (!this.handled) {
      __unhandled.push(this);
    }
    const r1 = this.reaction1;
    if (r1 !== undefined) {
      this.reaction1 = undefined;
      __queueMicrotask(r1);
      if (this.reactions !== undefined) {
        this.settleRest();
      }
    }
  }
  private settleRest(): void {
    const rs = this.reactions;
    if (rs !== undefined) {
      this.reactions = undefined;
      for (let i: i32 = 0; i >= 0 && i < rs.length; i++) {
        __queueMicrotask(rs[i]);
      }
    }
  }
  private pushReaction(f: () => void): void {
    const rs = this.reactions;
    if (rs === undefined) {
      this.reactions = [f];
    } else {
      rs.push(f);
    }
  }
  /**
   * Registers a callback to be queued as a microtask once the promise settles.
   * If the promise is already settled, `f` is queued immediately on the
   * microtask queue (never invoked synchronously).
   *
   * @param f - Reaction callback to invoke after settlement.
   */
  onSettled(f: () => void): void {
    this.handled = true;
    if (this.state !== 0) {
      __queueMicrotask(f);
    } else if (this.reaction1 === undefined) {
      this.reaction1 = f;
    } else {
      this.pushReaction(f);
    }
  }
  /**
   * Reports whether the promise has already been fulfilled or rejected.
   *
   * @returns `true` if settled; `false` if still pending.
   */
  followSettled(f: (failed: boolean, value: unknown, reason: Error | undefined) => void): void {
    this.onSettled((): void => {
      if (this.state === 2) {
        f(true, undefined, this.reason);
      } else {
        f(false, this.value, undefined);
      }
    });
  }
  settledState(): i32 {
    return this.state;
  }
  settledValue(): unknown {
    return this.value;
  }
  settledReason(): Error | undefined {
    return this.reason;
  }
  isHandled(): boolean {
    return this.handled;
  }
  isSettled(): boolean {
    return this.state !== 0;
  }
  /**
   * Returns the fulfilled value synchronously, or throws the rejection reason
   * if the promise was rejected.
   *
   * @remarks
   * Only call `unwrap()` after verifying {@link isSettled} is `true`. Calling
   * `unwrap()` on a pending promise returns the uninitialized backing slot.
   *
   * @returns The fulfilled value.
   * @throws {Error} The rejection reason if this promise is rejected.
   *
   * @example
   * ```ts
   * const p = Promise.resolve("ready");
   * if (p.isSettled()) {
   *   console.log(p.unwrap()); // "ready"
   * }
   * ```
   */
  unwrap(): T {
    if (this.state === 2) {
      throw this.reason!;
    }
    return this.value;
  }
  /**
   * Attaches a fulfillment callback and returns a new promise resolved with the
   * callback's return value.
   *
   * @remarks
   * `f` always runs asynchronously as a microtask, even if this promise is
   * already fulfilled. If this promise is rejected, the returned promise
   * rejects with the same reason without invoking `f`. If `f` throws, the
   * returned promise rejects with the thrown error. Returning another `Promise`
   * from `f` flattens the chain automatically.
   *
   * @template R - Type returned by the fulfillment handler.
   * @template E - Type returned by the rejection handler.
   * @param f - Callback invoked with the fulfilled value.
   * @param g - Callback invoked with the rejection error (without it, the
   * returned promise rejects with it).
   * @returns A new promise of the awaited value of `f`.
   *
   * @example
   * Chaining synchronous and asynchronous transformations:
   * ```ts
   * const result = await Promise.resolve(10)
   *   .then((x) => x + 5)
   *   .then((x) => Promise.resolve(x * 2));
   * console.log(result); // 30
   * ```
   */
  then<R, E = R>(f: (value: T) => R, g?: (reason: Error) => E): Promise<Awaited<R> | Awaited<E>> {
    const p = new Promise<Awaited<R> | Awaited<E>>();
    this.onSettled((): void => {
      try {
        if (this.state === 2) {
          if (g === undefined) {
            p.fail(this.reason!);
          } else {
            Promise.settle<Awaited<R> | Awaited<E>>(p, g(this.reason!));
          }
          return;
        }
        Promise.settle<Awaited<R> | Awaited<E>>(p, f(this.value));
      } catch (e) {
        p.fail(e);
      }
    });
    return p;
  }
  /** Settles `p` with `v`: once `v` settles if it is a promise. */
  private static settle<V>(p: Promise<V>, v: V | Promise<V>): void {
    if (v instanceof Promise) {
      if (__isType<Promise<V>>(v)) {
        const q = __sameType<Promise<V>>(v);
        q.onSettled((): void => {
          if (q.state === 2) {
            p.fail(q.reason!);
          } else {
            p.fulfill(q.value);
          }
        });
      } else {
        // (A `V` of `any` / `unknown`: a promise of any type argument.)
        Promise.anyPromise(v).followSettled(
          (failed: boolean, x: unknown, reason: Error | undefined): void => {
            if (failed) {
              p.fail(reason!);
            } else {
              p.fulfill(Promise.ofUnknown<V>(x));
            }
          },
        );
      }
    } else {
      p.fulfill(v);
    }
  }
  /**
   * Attaches a rejection handler and returns a new promise that recovers with
   * the handler's return value.
   *
   * @remarks
   * If this promise is fulfilled, the returned promise fulfills with the same
   * value without invoking `f`. If `f` itself throws, the returned promise
   * rejects with the newly thrown error.
   *
   * @param f - Callback invoked with the rejection error.
   * @returns A new promise resolved with either the original value or the
   * recovery value (once it settles, when it is a promise).
   *
   * @example
   * Providing a fallback value on failure:
   * ```ts
   * const value = await Promise.reject<number>(new Error("network down"))
   *   .catch((err) => {
   *     console.log("Recovering from:", err.message);
   *     return 0;
   *   });
   * console.log(value); // 0
   * ```
   */
  catch<R>(f: (reason: Error) => R): Promise<T | Awaited<R>> {
    const p = new Promise<T | Awaited<R>>();
    this.onSettled((): void => {
      if (this.state !== 2) {
        p.fulfill(this.value);
        return;
      }
      try {
        Promise.settle<T | Awaited<R>>(p, f(this.reason!));
      } catch (e) {
        p.fail(e);
      }
    });
    return p;
  }
  /**
   * Schedules a cleanup callback to run once the promise settles, regardless of
   * whether it fulfilled or rejected.
   *
   * @remarks
   * Unlike {@link then} and {@link catch}, `f` receives no arguments and its
   * return value is ignored: the returned promise preserves the original
   * fulfillment value or rejection reason, unless `f` throws, in which case the
   * returned promise rejects with the error thrown by `f`.
   *
   * @param f - Callback invoked upon settlement.
   * @returns A new `Promise<T>` mirroring this promise's settlement.
   *
   * @example
   * Releasing a loading flag whether a task succeeds or fails:
   * ```ts
   * let busy = true;
   * const value = await Promise.resolve("done").finally(() => {
   *   busy = false;
   * });
   * console.log(value, busy); // "done" false
   * ```
   */
  finally(f: () => void): Promise<T> {
    const p = new Promise<T>();
    this.onSettled((): void => {
      try {
        f();
      } catch (e) {
        p.fail(e);
        return;
      }
      if (this.state === 2) {
        p.fail(this.reason!);
      } else {
        p.fulfill(this.value);
      }
    });
    return p;
  }
  /**
   * Creates an already-fulfilled `Promise<void>`.
   *
   * @returns A fulfilled promise resolving to `undefined`.
   */
  static resolve(): Promise<void>;
  /**
   * Creates a `Promise` already fulfilled with `value`, or `value` itself
   * when it is a `Promise`.
   *
   * @template T - Type of the fulfilled value.
   * @param value - Value to wrap in a fulfilled promise, or a promise.
   * @returns A fulfilled `Promise<T>`, or `value` if it is a promise.
   *
   * @example
   * ```ts
   * const p = Promise.resolve("cached");
   * console.log(await p); // "cached"
   * ```
   */
  static resolve<T>(value: T | Promise<T>): Promise<T>;
  static resolve<T = undefined>(value?: T | Promise<T>): Promise<T> {
    const p = new Promise<T>();
    if (value instanceof Promise) {
      if (__isType<Promise<T>>(value)) {
        return __sameType<Promise<T>>(value);
      }
      // (A `value` of type `unknown` or `any`: a promise of another type
      // argument, followed through what every promise is.)
      // (Only for `T` `unknown` or `any`: otherwise `value` is a
      // `Promise<T>`.)
      const any = value as unknown as __AnyPromise;
      if (__isType<Promise<unknown>>(p)) {
        const q = __sameType<Promise<unknown>>(p);
        any.followSettled((failed: boolean, v: unknown, reason: Error | undefined): void => {
          if (failed) {
            q.fail(reason!);
          } else {
            q.fulfill(v);
          }
        });
      } else if (__isType<Promise<any>>(p)) {
        const q = __sameType<Promise<any>>(p);
        any.followSettled((failed: boolean, v: unknown, reason: Error | undefined): void => {
          if (failed) {
            q.fail(reason!);
          } else {
            q.fulfill(v as any);
          }
        });
      }
    } else if (value !== undefined) {
      p.fulfill(value);
    } else {
      p.state = 1;
    }
    return p;
  }
  /**
   * Creates a `Promise` already rejected with `reason`.
   *
   * @template T - Phantom fulfillment type of the rejected promise.
   * @param reason - Error describing why the promise is rejected.
   * @returns A rejected `Promise<T>`.
   *
   * @example
   * ```ts
   * const failed = Promise.reject<string>(new Error("invalid token"));
   * const msg = await failed.catch((e) => e.message);
   * console.log(msg); // "invalid token"
   * ```
   */
  static reject<T>(reason: Error): Promise<T> {
    const p = new Promise<T>();
    p.fail(reason);
    return p;
  }
  /**
   * Creates a pending promise together with the functions that settle it,
   * for settling it from outside an executor (ES2024).
   *
   * @typeParam T - Type of the fulfilled value.
   * @returns The promise and its `resolve` / `reject` functions.
   *
   * @example
   * ```ts
   * const { promise, resolve } = Promise.withResolvers<number>();
   * setTimeout(() => resolve(42), 10);
   * console.log(await promise); // 42
   * ```
   */
  static withResolvers<T>(): PromiseWithResolvers<T> {
    const p = new Promise<T>();
    return {
      promise: p,
      resolve: (value: T): void => p.fulfill(value),
      reject: (reason: Error): void => p.fail(reason),
    };
  }
  /** Fulfills with `null` when this promise fulfills; rejects like it (tuple combinators). */
  __settled(): Promise<null> {
    const p = new Promise<null>();
    this.onSettled((): void => {
      if (this.state === 2) {
        p.fail(this.reason!);
      } else {
        p.fulfill(null);
      }
    });
    return p;
  }
  /**
   * Returns a promise that fulfills with an array of all fulfilled values in
   * input order once every promise in `values` fulfills, or rejects immediately
   * with the first rejection reason.
   *
   * @remarks
   * - Results are always ordered to match `values`, regardless of which promises
   *   finish first.
   * - Fail-fast: as soon as any input promise rejects, the returned promise
   *   rejects with that error and subsequent settlements are ignored.
   * - Passing an empty array `[]` fulfills immediately with `[]`.
   *
   * @template T - Type of the input: an array, or a tuple (array literals
   *   are inferred as tuples), of promises and other values.
   * @param values - Promises (and other values, taken as fulfilled) to await.
   * @returns A promise resolving to the fulfilled values in input order: an
   *   array, or a tuple of the elements' awaited types.
   *
   * @example
   * Awaiting multiple concurrent operations:
   * ```ts
   * const values = await Promise.all([
   *   Promise.resolve(1),
   *   Promise.resolve(2),
   *   Promise.resolve(3),
   * ]);
   * console.log(values); // [1, 2, 3]
   * ```
   */
  static all<T extends readonly unknown[] | []>(
    values: T,
  ): Promise<{ -readonly [P in keyof T]: Awaited<T[P]> }> {
    const out = new Promise<{ -readonly [P in keyof T]: Awaited<T[P]> }>();
    let left = values.length;
    const done = (): void => {
      out.fulfill({ [P in keyof values]: Promise.awaitedValue(values[P]) });
    };
    if (left === 0) {
      done();
    }
    for (const v of values) {
      Promise.whenSettled(v, (reason: Error | undefined): void => {
        if (reason !== undefined) {
          out.fail(reason);
          return;
        }
        left--;
        if (left === 0) {
          done();
        }
      });
    }
    return out;
  }
  /**
   * Returns a promise that settles (fulfills or rejects) with the outcome of
   * the first promise in `values` to settle.
   *
   * @remarks
   * Both fulfillments and rejections can win the race. If `values` is empty, the
   * returned promise remains pending forever.
   *
   * @template T - Type of the input: an array or tuple of promises and
   *   other values.
   * @param values - Promises (and other values, taken as fulfilled) to race.
   * @returns A promise adopting the settlement of the first settled input promise.
   *
   * @example
   * Racing a task against a timeout:
   * ```ts
   * const fast = new Promise<string>((resolve) => setTimeout(() => resolve("fast"), 10));
   * const slow = new Promise<string>((resolve) => setTimeout(() => resolve("slow"), 50));
   * console.log(await Promise.race([fast, slow])); // "fast"
   * ```
   */
  static race<T extends readonly unknown[] | []>(values: T): Promise<Awaited<T[number]>> {
    const out = new Promise<Awaited<T[number]>>();
    for (const v of values) {
      Promise.whenSettled(v, (reason: Error | undefined): void => {
        if (reason !== undefined) {
          out.fail(reason);
        } else {
          out.fulfill(Promise.awaitedValue(v));
        }
      });
    }
    return out;
  }
  /**
   * Returns a promise that fulfills as soon as any promise in `values` fulfills,
   * or rejects with an {@link AggregateError} containing all rejection reasons
   * (in input order) if every promise rejects or `values` is empty.
   *
   * @remarks
   * Unlike {@link Promise.race}, rejections are ignored as long as at least one
   * input promise fulfills. If `values` is empty, the returned promise rejects
   * immediately with an {@link AggregateError} whose `errors` array is empty.
   *
   * @template T - Type of the input: an array or tuple of promises and
   *   other values.
   * @param values - Promises (and other values, taken as fulfilled) to await.
   * @returns A promise resolving to the first fulfilled value.
   *
   * @example
   * Taking the first successful result and handling total failure:
   * ```ts
   * const winner = await Promise.any([
   *   Promise.reject<string>(new Error("mirror-1 failed")),
   *   Promise.resolve("mirror-2 ok"),
   * ]);
   * console.log(winner); // "mirror-2 ok"
   * ```
   */
  static any<T extends readonly unknown[] | []>(values: T): Promise<Awaited<T[number]>> {
    const out = new Promise<Awaited<T[number]>>();
    const errors: (Error | undefined)[] = [];
    let left = values.length;
    const done = (): void => {
      const all: Error[] = [];
      for (const e of errors) {
        all.push(e!);
      }
      out.fail(new AggregateError(all, "All promises were rejected"));
    };
    if (left === 0) {
      done();
    }
    for (let i: i32 = 0; i < values.length; i++) {
      errors.push(undefined);
      const v = values[i];
      const idx = i;
      Promise.whenSettled(v, (reason: Error | undefined): void => {
        if (reason === undefined) {
          out.fulfill(Promise.awaitedValue(v));
          return;
        }
        errors[idx] = reason;
        left--;
        if (left === 0) {
          done();
        }
      });
    }
    return out;
  }
  /**
   * Calls `f` once `v` settles, with its rejection reason (or `undefined`).
   * A value that is not a promise settles in a microtask, as
   * `Promise.resolve(v)` does.
   */
  private static whenSettled<V>(v: V, f: (reason: Error | undefined) => void): void {
    if (v instanceof Promise) {
      Promise.anyPromise(v).followSettled(
        (failed: boolean, _x: unknown, reason: Error | undefined): void => {
          f(failed ? reason : undefined);
        },
      );
    } else {
      Promise.resolve(v).onSettled((): void => {
        f(undefined);
      });
    }
  }
  /** The value of `v` once it has fulfilled: its value if it is a promise. */
  private static awaitedValue<V>(v: V): Awaited<V> {
    // (A `V` of `unknown` / `any`: a promise of no known type argument.)
    const u: unknown = v;
    const a: any = v;
    if (__isType<V>(u)) {
      return Promise.dynamicAwaited<Awaited<V>>(u);
    } else if (__isType<V>(a)) {
      return Promise.dynamicAwaited<Awaited<V>>(u);
    } else {
      if (v instanceof Promise) {
        return v.value;
      }
      return v;
    }
  }
  /** The value of `u` (of type `unknown` / `any`) once fulfilled. */
  private static dynamicAwaited<A>(u: unknown): A {
    if (u instanceof Promise) {
      return Promise.ofUnknown<A>(Promise.anyPromise(u).settledValue());
    }
    return Promise.ofUnknown<A>(u);
  }
  /** `v` (a promise of any type argument) as what every promise is. */
  private static anyPromise(v: unknown): __AnyPromise {
    return v as __AnyPromise;
  }
  /** Promise `value` (of another type argument, one of them `unknown` or
   * `any`) as a `Promise<T>`: settled as `value` is, its value checked as a
   * `T` (the compiler's conversion of `Promise<any>` to `Promise<T>` and
   * back). */
  private static retype<T>(value: unknown): Promise<T> {
    const p = new Promise<T>();
    if (__isType<Promise<never>>(p)) {
      return p;
    }
    Promise.anyPromise(value).followSettled(
      (failed: boolean, x: unknown, reason: Error | undefined): void => {
        if (failed) {
          p.fail(reason!);
        } else {
          // (A value not a `T`: the promise rejected.)
          try {
            p.fulfill(x as T);
          } catch (e) {
            p.fail(e);
          }
        }
      },
    );
    return p;
  }
  /** `from` as a promise of another type of values: settled as `from` is, its
   * value converted (the compiler's conversion of what an overriding method
   * returns to what the overridden one does). */
  private static converted<F, T>(from: Promise<F>, convert: (value: F) => T): Promise<T> {
    const p = new Promise<T>();
    from.onSettled((): void => {
      if (from.state === 2) {
        p.fail(from.reason!);
        return;
      }
      try {
        p.fulfill(convert(from.value));
      } catch (e) {
        p.fail(e);
      }
    });
    return p;
  }
  /** `x` as `V` when `V` is `unknown` or `any` (a value of a promise whose
   * type argument is not known statically). */
  private static ofUnknown<V>(x: unknown): V {
    if (__isType<V>(x)) {
      return __sameType<V>(x);
    }
    const a = x as any;
    if (__isType<V>(a)) {
      return __sameType<V>(a);
    }
    throw new TypeError("a promise's value of a type not known statically");
  }
  /**
   * Returns a promise that always fulfills once every promise in `values` has
   * settled, resolving to an array of {@link PromiseSettledResult} objects in
   * input order describing each promise's outcome.
   *
   * @remarks
   * The returned promise never rejects. Each entry has `status: "fulfilled"`
   * with a `value` property, or `status: "rejected"` with a `reason` error.
   * Passing an empty array `[]` fulfills immediately with `[]`.
   *
   * Unlike TypeScript, a tuple input gives an array whose results have the
   * union of the element types, not a tuple of per-position results.
   *
   * @template T - Type of the input: an array or tuple of promises and
   *   other values.
   * @param values - Promises (and other values, taken as fulfilled) to observe.
   * @returns A promise resolving to the settled result of every input.
   *
   * @example
   * Collecting both successes and failures without short-circuiting:
   * ```ts
   * const outcomes = await Promise.allSettled([
   *   Promise.resolve(10),
   *   Promise.reject<number>(new Error("boom")),
   * ]);
   * for (const item of outcomes) {
   *   if (item.status === "fulfilled") {
   *     console.log("ok:", item.value);
   *   } else {
   *     console.log("err:", item.reason.message);
   *   }
   * }
   * ```
   */
  static allSettled<T extends readonly unknown[] | []>(
    values: T,
  ): Promise<{ -readonly [P in keyof T]: PromiseSettledResult<Awaited<T[P]>> }> {
    const out = new Promise<{ -readonly [P in keyof T]: PromiseSettledResult<Awaited<T[P]>> }>();
    let left = values.length;
    const done = (): void => {
      out.fulfill({ [P in keyof values]: Promise.settledResult(values[P]) });
    };
    if (left === 0) {
      done();
      return out;
    }
    for (const v of values) {
      Promise.whenSettled(v, (_reason: Error | undefined): void => {
        left--;
        if (left === 0) {
          done();
        }
      });
    }
    return out;
  }
  /** The outcome of `v` once it has settled. */
  private static settledResult<V>(v: V): PromiseSettledResult<Awaited<V>> {
    if (v instanceof Promise) {
      const a = Promise.anyPromise(v);
      if (a.settledState() === 2) {
        const rej: PromiseRejectedResult = { status: "rejected", reason: a.settledReason()! };
        return rej;
      }
    }
    const ok: PromiseFulfilledResult<Awaited<V>> = {
      status: "fulfilled",
      value: Promise.awaitedValue(v),
    };
    return ok;
  }
}

/**
 * Fulfilled outcome entry returned by {@link Promise.allSettled}.
 *
 * @template T - Type of the fulfilled value.
 */
interface PromiseFulfilledResult<T> {
  /** Discriminant indicating the promise fulfilled. */
  status: "fulfilled";
  /** The value with which the promise fulfilled. */
  value: T;
}

/**
 * Rejected outcome entry returned by {@link Promise.allSettled}.
 */
interface PromiseRejectedResult {
  /** Discriminant indicating the promise rejected. */
  status: "rejected";
  /** The error with which the promise rejected. */
  reason: Error;
}

/**
 * Discriminated union describing the settled outcome of an individual promise
 * in {@link Promise.allSettled}.
 *
 * @template T - Type of the fulfilled value.
 */
type PromiseSettledResult<T> = PromiseFulfilledResult<T> | PromiseRejectedResult;

/**
 * A value that can be awaited.
 *
 * @remarks
 * Only promises are awaited in ts-lite (see {@link Awaited}), so this is
 * `Promise<T>` rather than any object with a `then` method.
 *
 * @template T - The type of the value.
 */
type PromiseLike<T> = Promise<T>;

/**
 * The type a value of type `T` has after `await`: the fulfillment type of a
 * promise, recursively (`Awaited<Promise<Promise<number>>>` is `number`);
 * other types unchanged.
 *
 * @remarks
 * Only promises are awaited in ts-lite, so this matches `Promise<infer U>`
 * rather than any object with a `then` method.
 *
 * @template T - The type to unwrap.
 */
type Awaited<T> = T extends null | undefined
  ? T
  : T extends Promise<infer U>
    ? Awaited<U>
    : T;

/**
 * A promise with the functions that settle it, from
 * {@link Promise.withResolvers}.
 *
 * @template T - Type of the fulfilled value.
 */
interface PromiseWithResolvers<T> {
  /** The pending promise. */
  promise: Promise<T>;
  /** Fulfills `promise` with `value` (no effect once settled). */
  resolve: (value: T) => void;
  /** Rejects `promise` with `reason` (no effect once settled). */
  reject: (reason: Error) => void;
}
