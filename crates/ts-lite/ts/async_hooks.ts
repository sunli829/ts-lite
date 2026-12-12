/**
 * Scoped context propagation primitives for `async_hooks`.
 *
 * Provides a strongly-typed {@link AsyncLocalStorage} container for carrying
 * contextual values through nested synchronous execution scopes without
 * threading parameters manually.
 *
 * @example
 * ```ts
 * import { AsyncLocalStorage } from "async_hooks";
 *
 * const requestId = new AsyncLocalStorage<string>();
 * const result = requestId.run("req-123", () => requestId.getStore());
 * // result === "req-123"
 * ```
 *
 * @module
 */

/**
 * Stores a contextual value of type `T` scoped to execution contexts entered
 * via {@link AsyncLocalStorage.run} or {@link AsyncLocalStorage.enterWith}.
 *
 * @template T - The type of the stored context value.
 *
 * @example
 * ```ts
 * import { AsyncLocalStorage } from "async_hooks";
 *
 * const als = new AsyncLocalStorage<number>();
 * als.run(42, () => {
 *   const current = als.getStore(); // 42
 *   als.exit(() => {
 *     const outside = als.getStore(); // undefined
 *   });
 * });
 * ```
 */
export class AsyncLocalStorage<T> {
  _hasStore: boolean = false;
  _store: T | undefined = undefined;
  _enabled: boolean = true;

  /**
   * Returns the current store value, or `undefined` if called outside an active
   * store context or after {@link AsyncLocalStorage.disable} has been invoked.
   *
   * @returns The active store value, or `undefined` when no store is active.
   * @example
   * ```ts
   * import { AsyncLocalStorage } from "async_hooks";
   *
   * const als = new AsyncLocalStorage<{ userId: string }>();
   * console.log(als.getStore()); // undefined
   * als.run({ userId: "u-1" }, () => {
   *   console.log(als.getStore()?.userId); // "u-1"
   * });
   * ```
   */
  getStore(): T | undefined {
    if (!this._enabled || !this._hasStore) {
      return undefined;
    }
    return this._store;
  }

  /**
   * Transitions the current execution context into `store` and re-enables the
   * instance if it was previously disabled via {@link AsyncLocalStorage.disable}.
   *
   * Unlike {@link AsyncLocalStorage.run}, the store is not automatically restored
   * when the calling function returns; it remains active until overwritten by
   * another `enterWith`/`run` call, temporarily cleared by {@link AsyncLocalStorage.exit},
   * or disabled.
   *
   * @param store - The store value to associate with the current context.
   * @example
   * ```ts
   * import { AsyncLocalStorage } from "async_hooks";
   *
   * const als = new AsyncLocalStorage<string>();
   * als.enterWith("trace-abc");
   * console.log(als.getStore()); // "trace-abc"
   * als.disable();
   * console.log(als.getStore()); // undefined
   * ```
   */
  enterWith(store: T): void {
    this._enabled = true;
    this._hasStore = true;
    this._store = store;
  }

  /**
   * Runs `callback` synchronously with `store` as the active context value,
   * automatically restoring the previous store and enabled state once `callback`
   * returns or throws.
   *
   * Supports arbitrary nesting: inner `run()` calls shadow outer stores and
   * restore the outer store upon completion. Calling `run()` also temporarily
   * re-enables a disabled instance for the duration of `callback`.
   *
   * @template R - Return type of `callback`.
   * @param store - The store value to make active during `callback`.
   * @param callback - Synchronous function to execute within the store context.
   * @returns The value returned by `callback`.
   * @example
   * ```ts
   * import { AsyncLocalStorage } from "async_hooks";
   *
   * const als = new AsyncLocalStorage<string>();
   * const out = als.run("outer", () => {
   *   const inner = als.run("inner", () => als.getStore()); // "inner"
   *   return `${als.getStore()}:${inner}`;
   * });
   * // out === "outer:inner"
   * ```
   */
  run<R>(store: T, callback: () => R): R {
    const prevEnabled = this._enabled;
    const prevHas = this._hasStore;
    const prevStore = this._store;
    this._enabled = true;
    this._hasStore = true;
    this._store = store;
    try {
      return callback();
    } finally {
      this._enabled = prevEnabled;
      this._hasStore = prevHas;
      this._store = prevStore;
    }
  }

  /**
   * Runs `callback` synchronously outside of the current store context so that
   * {@link AsyncLocalStorage.getStore} returns `undefined`, restoring the
   * previous store once `callback` returns or throws.
   *
   * Useful when invoking code (such as background logging or shared caches)
   * that should not inherit the caller's ambient context.
   *
   * @template R - Return type of `callback`.
   * @param callback - Synchronous function to execute without an active store.
   * @returns The value returned by `callback`.
   * @example
   * ```ts
   * import { AsyncLocalStorage } from "async_hooks";
   *
   * const als = new AsyncLocalStorage<string>();
   * als.run("req-42", () => {
   *   const inside = als.getStore(); // "req-42"
   *   const outside = als.exit(() => als.getStore()); // undefined
   *   const restored = als.getStore(); // "req-42"
   * });
   * ```
   */
  exit<R>(callback: () => R): R {
    const prevHas = this._hasStore;
    const prevStore = this._store;
    this._hasStore = false;
    this._store = undefined;
    try {
      return callback();
    } finally {
      this._hasStore = prevHas;
      this._store = prevStore;
    }
  }

  /**
   * Disables this instance and clears any active store so subsequent
   * {@link AsyncLocalStorage.getStore} calls return `undefined` until
   * re-entered via {@link AsyncLocalStorage.run} or {@link AsyncLocalStorage.enterWith}.
   *
   * @example
   * ```ts
   * import { AsyncLocalStorage } from "async_hooks";
   *
   * const als = new AsyncLocalStorage<number>();
   * als.enterWith(7);
   * als.disable();
   * console.log(als.getStore()); // undefined
   * ```
   */
  disable(): void {
    this._enabled = false;
    this._hasStore = false;
    this._store = undefined;
  }
}
