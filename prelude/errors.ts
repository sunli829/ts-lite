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

/** `Number(x)` of a value whose kind is known only at run time. */
function __toNumber(x: unknown): number {
  if (typeof x === "number") {
    return x;
  }
  if (typeof x === "string") {
    return Number(x);
  }
  if (typeof x === "boolean") {
    return x ? 1 : 0;
  }
  if (x === null) {
    return 0;
  }
  return NaN;
}

// ----- Timers (C6a) -----
//
// The host's event loop (tokio timers, `ts-lite` crate) calls the callback
// given to `__timerStart`; each timer callback is followed by the
// microtasks it queues.

let __timerId: number = 0;

/** As in Node, delays below 1 ms (and `NaN`) are 1 ms. */
function __timerDelay(ms: number | undefined): number {
  return ms === undefined || !(ms >= 1) ? 1 : ms;
}

function setTimeout(f: () => void, ms?: number): number {
  __timerId++;
  __timerStart(__timerDelay(ms), __timerId, (_: undefined): void => f());
  return __timerId;
}

function setInterval(f: () => void, ms?: number): number {
  __timerId++;
  const id = __timerId;
  const d = __timerDelay(ms);
  function tick(_: undefined): void {
    __timerStart(d, id, tick);
    f();
  }
  __timerStart(d, id, tick);
  return id;
}

function clearTimeout(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
}

function clearInterval(id?: number): void {
  if (id !== undefined) {
    __timerCancel(id);
  }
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
    const results: PromiseSettledResult<T>[] = [];
    let left = ps.length;
    for (const q of ps) {
      const r = new PromiseSettledResult<T>();
      results.push(r);
      q.onSettled((): void => {
        if (q.state === 2) {
          r.status = "rejected";
          r.reason = q.reason;
        } else {
          r.status = "fulfilled";
          r.value = q.value;
        }
        left--;
        if (left === 0) {
          p.fulfill(results);
        }
      });
    }
    if (left === 0) {
      p.fulfill(results);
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
    const r = new PromiseSettledResult<T>();
    try {
      r.value = p.unwrap();
      r.status = "fulfilled";
    } catch (e) {
      r.status = "rejected";
      r.reason = e;
    }
    out.fulfill(r);
  });
  return out;
}

/** An outcome of `Promise.allSettled`: `value` is set when `status` is "fulfilled". */
class PromiseSettledResult<T> {
  status: string = "pending";
  value!: T;
  reason: Error | null = null;
  constructor() {}
}

class AggregateError extends Error {
  errors: Error[];
  constructor(errors: Error[], message?: string) {
    super(message);
    this.name = "AggregateError";
    this.errors = errors;
  }
}

class RangeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}

class SyntaxError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "SyntaxError";
  }
}

class ReferenceError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "ReferenceError";
  }
}

class EvalError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "EvalError";
  }
}

class URIError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "URIError";
  }
}

// `JSON`: `parse<T>` parses straight into `T` (inferred from the expected
// type when not written; `any` without one, as in TypeScript).
class JSON {
  static parse<T = any>(text: string): T {
    return __jsonParse<T>(text);
  }
  // Generic so that an object literal argument keeps its own type.
  static stringify<T>(value: T, replacer?: null, space?: number | string): string {
    return __jsonStringify(value, space);
  }
}
