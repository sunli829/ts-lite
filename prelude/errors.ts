// Built-in error classes (design doc 8.1). This file is compiled together
// with every module. The VM creates `RangeError` / `TypeError` objects for
// runtime errors and fills in `stack` when an error is thrown.

class Error {
  name: string = "Error";
  message: string;
  stack: string = "";
  constructor(message?: string) {
    this.message = message ?? "";
  }
}

class TypeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "TypeError";
  }
}

/** The result of `Generator.next()`. */
interface IteratorResult<T> {
  value: T;
  done: boolean;
}

/**
 * A running generator function (design doc, M7.9): `step` runs it to the
 * next `yield` (storing the value) and returns false when it has finished.
 */
class Generator<T> {
  value!: T;
  done: boolean = false;
  constructor(private step: (g: Generator<T>) => boolean) {}
  /** Runs to the next value; false once finished. */
  advance(): boolean {
    if (this.done) {
      return false;
    }
    if (this.step(this)) {
      return true;
    }
    this.done = true;
    return false;
  }
  next(): IteratorResult<T> {
    const more = this.advance();
    return { value: this.value, done: !more };
  }
}

// ----- Promises (M6.1) -----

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
  static resolve<T>(value: T): Promise<T> {
    const p = new Promise<T>();
    p.fulfill(value);
    return p;
  }
  static reject<T>(reason: Error): Promise<T> {
    const p = new Promise<T>();
    p.fail(reason);
    return p;
  }
}

class RangeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}
