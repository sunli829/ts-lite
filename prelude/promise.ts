// Promises and the microtask queue (M6.1).

/** Callbacks of settled promises waiting to run (the microtask queue). */
let __microtasks: (() => void)[] = [];
let __microtaskNext: i32 = 0;

function __queueMicrotask(f: () => void): void {
  __microtasks.push(f);
}

/**
 * Runs queued callbacks (and those they queue) until none are left. The
 * VM calls it after loading the module; hosts call it through
 * `Vm::run_microtasks` after calling into TypeScript.
 */
export function __runMicrotasks(): void {
  while (__microtaskNext < __microtasks.length) {
    const f = __microtasks[__microtaskNext];
    __microtaskNext++;
    f();
  }
  __microtasks = [];
  __microtaskNext = 0;
}

/**
 * A value available later. Besides the standard API, `fulfill` / `fail`
 * settle a promise directly.
 */
class Promise<T> {
  /** 0: pending, 1: fulfilled, 2: rejected. */
  private state: i32 = 0;
  value!: T;
  private reason: Error | null = null;
  private reactions: (() => void)[] = [];
  constructor(executor?: (resolve: (value: T) => void, reject: (reason: Error) => void) => void) {
    if (executor) {
      try {
        executor(
          (v: T): void => this.fulfill(v),
          (e: Error): void => this.fail(e),
        );
      } catch (e) {
        this.fail(e);
      }
    }
  }
  /** Fulfills the promise (if it is still pending). */
  fulfill(value: T): void {
    if (this.state !== 0) {
      return;
    }
    this.value = value;
    this.state = 1;
    this.settle();
  }
  /** Rejects the promise (if it is still pending). */
  fail(reason: Error): void {
    if (this.state !== 0) {
      return;
    }
    this.reason = reason;
    this.state = 2;
    this.settle();
  }
  private settle(): void {
    for (const r of this.reactions) {
      __queueMicrotask(r);
    }
    this.reactions = [];
  }
  /** Runs `f` (as a microtask) once the promise is settled. */
  onSettled(f: () => void): void {
    if (this.state === 0) {
      this.reactions.push(f);
    } else {
      __queueMicrotask(f);
    }
  }
  isSettled(): boolean {
    return this.state !== 0;
  }
  /** The value; throws the reason if the promise was rejected. */
  unwrap(): T {
    if (this.state === 2) {
      throw this.reason!;
    }
    return this.value;
  }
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
  static resolve(): Promise<void>;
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
  /** Fulfills with all values (in order) or rejects with the first reason. */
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
  /** Settles like the first of `ps` to settle. */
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
  /** Fulfills with the first value; rejects with an `AggregateError` if all reject. */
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
  /** Fulfills, once all of `ps` have settled, with their outcomes. */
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

/** A fulfilled outcome of `Promise.allSettled`. */
interface PromiseFulfilledResult<T> {
  status: "fulfilled";
  value: T;
}

/** A rejected outcome of `Promise.allSettled`. */
interface PromiseRejectedResult {
  status: "rejected";
  reason: Error;
}

/** Discriminated union outcome of `Promise.allSettled`. */
type PromiseSettledResult<T> = PromiseFulfilledResult<T> | PromiseRejectedResult;
