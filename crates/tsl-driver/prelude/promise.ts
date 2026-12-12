/**
 * Built-in {@link Promise} implementation and settled-result types
 * ({@link PromiseFulfilledResult}, {@link PromiseRejectedResult},
 * {@link PromiseSettledResult}), backed by the runtime microtask queue.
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
}

/**
 * Represents the eventual completion (or failure) of an asynchronous operation
 * and its resulting value.
 *
 * In addition to the standard ECMAScript `Promise` API, ts-lite exposes
 * {@link fulfill}, {@link fail}, {@link onSettled}, {@link isSettled}, and
 * {@link unwrap} for direct settlement and host integration.
 *
 * @template T - Type of the fulfilled value.
 *
 * @example
 * ```ts
 * const p = new Promise<number>((resolve) => {
 *   resolve(42);
 * });
 * ```
 */
class Promise<T> {
  /** 0: pending, 1: fulfilled, 2: rejected. */
  private state: i32 = 0;
  /** The fulfilled value once settled (uninitialized while pending or rejected). */
  value!: T;
  private reason: Error | undefined = undefined;
  private reaction1: (() => void) | undefined = undefined;
  private reactions: (() => void)[] | undefined = undefined;
  /**
   * Creates a new `Promise`.
   *
   * If `executor` is provided, it runs synchronously with `resolve` and
   * `reject` callbacks; any synchronous error thrown by `executor` rejects the
   * promise. When omitted, the promise starts pending and can be settled via
   * {@link fulfill} or {@link fail}.
   *
   * @param executor - Optional executor function receiving `resolve` and `reject` callbacks.
   */
  constructor(executor?: (resolve: (value: T) => void, reject: (reason: Error) => void) => void) {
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
   * @param value - Value with which to fulfill the promise.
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
   * @param reason - Error describing why the promise was rejected.
   */
  fail(reason: Error): void {
    if (this.state !== 0) {
      return;
    }
    this.reason = reason;
    this.state = 2;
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
   * If the promise is already settled, `f` is queued immediately.
   *
   * @param f - Reaction callback to invoke after settlement.
   */
  onSettled(f: () => void): void {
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
  isSettled(): boolean {
    return this.state !== 0;
  }
  /**
   * Returns the fulfilled value synchronously, or throws the rejection reason
   * if the promise was rejected.
   *
   * @returns The fulfilled value.
   * @throws {Error} The rejection reason if this promise is rejected.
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
   * If this promise is rejected, the returned promise rejects with the same
   * reason without invoking `f`. If `f` throws, the returned promise rejects
   * with the thrown error.
   *
   * @template U - Type returned by the fulfillment handler.
   * @param f - Callback invoked with the fulfilled value.
   * @returns A new `Promise<U>` reflecting the outcome of `f`.
   */
  then<U>(f: (value: T) => U): Promise<U> {
    const p = new Promise<U>();
    this.onSettled((): void => {
      if (this.state === 2) {
        p.fail(this.reason!);
        return;
      }
      try {
        p.fulfill(f(this.value));
      } catch (e) {
        p.fail(e);
      }
    });
    return p;
  }
  __thenAsync<U>(f: (value: T) => Promise<U>): Promise<U> {
    const p = new Promise<U>();
    this.onSettled((): void => {
      if (this.state === 2) {
        p.fail(this.reason!);
        return;
      }
      try {
        const inner = f(this.value);
        inner.onSettled((): void => {
          if (inner.state === 2) {
            p.fail(inner.reason!);
          } else {
            p.fulfill(inner.value);
          }
        });
      } catch (e) {
        p.fail(e);
      }
    });
    return p;
  }
  /**
   * Attaches a rejection handler and returns a new promise that recovers with
   * the handler's return value.
   *
   * If this promise is fulfilled, the returned promise fulfills with the same
   * value without invoking `f`.
   *
   * @param f - Callback invoked with the rejection error.
   * @returns A new `Promise<T>` resolved with either the original value or the recovery value.
   */
  catch(f: (reason: Error) => T): Promise<T> {
    const p = new Promise<T>();
    this.onSettled((): void => {
      if (this.state !== 2) {
        p.fulfill(this.value);
        return;
      }
      try {
        p.fulfill(f(this.reason!));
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
   * The returned promise preserves the original fulfillment value or rejection
   * reason unless `f` throws, in which case it rejects with the thrown error.
   *
   * @param f - Callback invoked upon settlement.
   * @returns A new `Promise<T>` mirroring this promise's settlement.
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
   * Creates a `Promise` already fulfilled with `value`.
   *
   * @template T - Type of the fulfilled value.
   * @param value - Value to wrap in a fulfilled promise.
   * @returns A fulfilled `Promise<T>`.
   */
  static resolve<T>(value: T): Promise<T>;
  static resolve<T = undefined>(value?: T): Promise<T> {
    const p = new Promise<T>();
    if (value !== undefined) {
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
   */
  static reject<T>(reason: Error): Promise<T> {
    const p = new Promise<T>();
    p.fail(reason);
    return p;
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
   * input order once every promise in `ps` fulfills, or rejects immediately
   * with the first rejection reason.
   *
   * @template T - Fulfillment type of the input promises.
   * @param ps - Array of promises to await.
   * @returns A promise resolving to an array of all fulfilled values.
   */
  static all<T>(ps: Promise<T>[]): Promise<T[]> {
    const p = new Promise<T[]>();
    let left = ps.length;
    const done = (): void => {
      const values: T[] = [];
      for (const q of ps) {
        values.push(q.value);
      }
      p.fulfill(values);
    };
    if (left === 0) {
      done();
    }
    for (const q of ps) {
      q.onSettled((): void => {
        if (q.state === 2) {
          p.fail(q.reason!);
          return;
        }
        left--;
        if (left === 0) {
          done();
        }
      });
    }
    return p;
  }
  /**
   * Returns a promise that settles (fulfills or rejects) with the outcome of
   * the first promise in `ps` to settle.
   *
   * @template T - Fulfillment type of the input promises.
   * @param ps - Array of promises to race.
   * @returns A promise adopting the settlement of the first settled input promise.
   */
  static race<T>(ps: Promise<T>[]): Promise<T> {
    const p = new Promise<T>();
    for (const q of ps) {
      q.onSettled((): void => {
        if (q.state === 2) {
          p.fail(q.reason!);
        } else {
          p.fulfill(q.value);
        }
      });
    }
    return p;
  }
  /**
   * Returns a promise that fulfills as soon as any promise in `ps` fulfills,
   * or rejects with an {@link AggregateError} containing all rejection reasons
   * (in input order) if every promise rejects or `ps` is empty.
   *
   * @template T - Fulfillment type of the input promises.
   * @param ps - Array of promises to await.
   * @returns A promise resolving to the first fulfilled value.
   */
  static any<T>(ps: Promise<T>[]): Promise<T> {
    const p = new Promise<T>();
    let left = ps.length;
    const done = (): void => {
      const errors: Error[] = [];
      for (const q of ps) {
        errors.push(q.reason!);
      }
      p.fail(new AggregateError(errors, "All promises were rejected"));
    };
    if (left === 0) {
      done();
    }
    for (const q of ps) {
      q.onSettled((): void => {
        if (q.state !== 2) {
          p.fulfill(q.value);
          return;
        }
        left--;
        if (left === 0) {
          done();
        }
      });
    }
    return p;
  }
  /**
   * Returns a promise that always fulfills once every promise in `ps` has
   * settled, resolving to an array of {@link PromiseSettledResult} objects in
   * input order describing each promise's outcome.
   *
   * @template T - Fulfillment type of the input promises.
   * @param ps - Array of promises to observe.
   * @returns A promise resolving to the settled result of every input promise.
   */
  static allSettled<T>(ps: Promise<T>[]): Promise<PromiseSettledResult<T>[]> {
    const p = new Promise<PromiseSettledResult<T>[]>();
    const slots: (PromiseSettledResult<T> | null)[] = [];
    for (let i: i32 = 0; i < ps.length; i++) {
      slots.push(null);
    }
    let left = ps.length;
    if (left === 0) {
      p.fulfill([]);
      return p;
    }
    for (let i: i32 = 0; i < ps.length; i++) {
      const idx = i;
      const q = ps[i];
      q.onSettled((): void => {
        if (q.state === 2) {
          const rej: PromiseRejectedResult = { status: "rejected", reason: q.reason! };
          slots[idx] = rej;
        } else {
          const ok: PromiseFulfilledResult<T> = { status: "fulfilled", value: q.value };
          slots[idx] = ok;
        }
        left--;
        if (left === 0) {
          const results: PromiseSettledResult<T>[] = [];
          for (const r of slots) {
            results.push(r!);
          }
          p.fulfill(results);
        }
      });
    }
    return p;
  }
}

/**
 * Fulfills with the outcome of `p` once it settles (`allSettled` on tuples).
 * A function rather than a method: a method would instantiate
 * `Promise<PromiseSettledResult<T>>` for every `Promise<T>`, without end.
 */
function __promise_outcome<T>(p: Promise<T>): Promise<PromiseSettledResult<T>> {
  const out = new Promise<PromiseSettledResult<T>>();
  p.onSettled((): void => {
    try {
      const v = p.unwrap();
      const ok: PromiseFulfilledResult<T> = { status: "fulfilled", value: v };
      out.fulfill(ok);
    } catch (e) {
      const rej: PromiseRejectedResult = { status: "rejected", reason: e };
      out.fulfill(rej);
    }
  });
  return out;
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
