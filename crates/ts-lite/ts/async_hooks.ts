/**
 * Scoped context propagation primitives for `tsl:async_hooks`.
 *
 * Provides a strongly-typed {@link AsyncLocalStorage} container for carrying
 * contextual values through nested synchronous execution scopes without
 * threading parameters manually.
 *
 * @example
 * ```ts
 * import { AsyncLocalStorage } from "tsl:async_hooks";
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
 * import { AsyncLocalStorage } from "tsl:async_hooks";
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
   * Returns the current store value, or `undefined` if outside an active store
   * context or after {@link AsyncLocalStorage.disable} has been called.
   *
   * @returns The active store value, or `undefined`.
   */
  getStore(): T | undefined {
    if (!this._enabled || !this._hasStore) {
      return undefined;
    }
    return this._store;
  }

  /**
   * Transitions the current execution context into `store` and re-enables the
   * instance if it was previously disabled.
   *
   * Unlike {@link AsyncLocalStorage.run}, the store remains active until
   * overwritten, exited, or disabled.
   *
   * @param store - The store value to associate with the current context.
   */
  enterWith(store: T): void {
    this._enabled = true;
    this._hasStore = true;
    this._store = store;
  }

  /**
   * Runs `callback` synchronously with `store` as the active context value,
   * restoring the previous store and enabled state once `callback` returns or
   * throws.
   *
   * @template R - Return type of `callback`.
   * @param store - The store value to make active during `callback`.
   * @param callback - Function to execute within the store context.
   * @returns The value returned by `callback`.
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
   * Runs `callback` synchronously outside of the current store context (so
   * {@link AsyncLocalStorage.getStore} returns `undefined`), restoring the
   * previous store once `callback` returns or throws.
   *
   * @template R - Return type of `callback`.
   * @param callback - Function to execute without an active store.
   * @returns The value returned by `callback`.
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
   */
  disable(): void {
    this._enabled = false;
    this._hasStore = false;
    this._store = undefined;
  }
}
