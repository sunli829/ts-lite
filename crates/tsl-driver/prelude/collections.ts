/**
 * Built-in generic collection classes: {@link Map}, {@link Set},
 * {@link WeakRef}, {@link WeakMap}, and {@link WeakSet}.
 *
 * {@link Map} and {@link Set} preserve insertion order during iteration and
 * compare keys using the SameValueZero algorithm (where `NaN` equals `NaN` and
 * `-0` equals `+0`). {@link WeakRef}, {@link WeakMap}, and {@link WeakSet} hold
 * weak references to heap objects without preventing garbage collection.
 *
 * @example
 * ```ts
 * const counts = new Map<string, number>([["a", 1]]);
 * counts.set("b", 2);
 * const tags = new Set<string>(["x", "y", "x"]);
 * console.log(counts.size, tags.size); // 2 2
 * ```
 *
 * @module
 */

declare module "native:hash" {
  /** The identity hash of an object (not `null` or `undefined`). */
  export function ref<T>(value: T): i32;
}

import {
  str as __hashStr,
  num as __hashNum,
  value as __hashValue,
  ref as __hashRef,
} from "native:hash";

/** Weak references and ephemerons (`WeakRef`, `WeakMap`, `WeakSet`). */
declare module "native:weak" {
  /** A weak reference cell to `target` (a `TypeError` for a primitive). */
  export function newRef(target: unknown): unknown;
  /** The target of a weak reference cell, `undefined` once collected. */
  export function deref<T>(cell: unknown): T | undefined;
  /** An ephemeron: `value` is kept while `key` is alive. */
  export function newEntry<V>(key: unknown, value: V | undefined): unknown;
  /** The key of an ephemeron, `undefined` once collected. */
  export function entryKey<K>(entry: unknown): K | undefined;
  /** The value of an ephemeron, `undefined` once its key is collected. */
  export function entryValue<V>(entry: unknown): V | undefined;
  /** Replaces the value of an ephemeron. */
  export function setEntryValue<V>(entry: unknown, value: V | undefined): void;
}

import {
  newRef as __weakRefNew,
  deref as __weakRefDeref,
  newEntry as __ephemeronNew,
  entryKey as __ephemeronKey,
  entryValue as __ephemeronVal,
  setEntryValue as __ephemeronSetVal,
} from "native:weak";

/**
 * The hash of a key: strings and numbers by value, objects by identity,
 * other values through their runtime representation. The type tests fold
 * away for a key type known when the collection is instantiated.
 */
function __hash<T>(k: T): i32 {
  if (typeof k === "string") {
    return __hashStr(k);
  }
  if (typeof k === "number") {
    return __hashNum(k);
  }
  if (typeof k === "boolean") {
    return __hashNum(k ? 1 : 0);
  }
  if ((typeof k === "object" || typeof k === "function") && k !== null) {
    return __hashRef(k);
  }
  return __hashValue(k);
}

function __sameKey<K>(a: K, b: K): boolean {
  return a === b || (a !== a && b !== b);
}

/**
 * An insertion-ordered collection of key-value pairs supporting arbitrary key
 * types compared with SameValueZero equality.
 *
 * @remarks
 * - **Equality**: Uses SameValueZero (`NaN` matches `NaN`, and `-0` matches
 *   `+0`). Object keys are compared by reference identity.
 * - **Ordering**: Iteration (`for...of`, {@link keys}, {@link values},
 *   {@link entries}, {@link forEach}) always visits live entries in original
 *   insertion order. Updating the value of an existing key preserves its
 *   position; deleting and re-inserting a key moves it to the end.
 *
 * @template K - Type of keys stored in the map.
 * @template V - Type of values stored in the map.
 *
 * @example
 * ```ts
 * const map = new Map<string, number>();
 * map.set("apples", 3).set("pears", 5);
 * console.log(map.get("apples")); // 3
 * for (const [fruit, qty] of map) {
 *   console.log(fruit, qty);
 * }
 * ```
 */
class Map<K, V> {
  private ks: K[] = [];
  private vs: V[] = [];
  private live: boolean[] = [];
  private count: i32 = 0;
  /** Entry index per slot; -1: empty, -2: deleted tombstone. */
  private slots: i32[] = [];
  private mask: i32 = -1;
  /**
   * Creates a new `Map`, optionally populated from an initial array of
   * `[key, value]` entries.
   *
   * If `entries` contains duplicate keys, later entries overwrite earlier
   * values while preserving the key's first insertion position.
   *
   * @param entries - Optional initial `[key, value]` tuples inserted in order.
   *
   * @example
   * ```ts
   * const ports = new Map<string, number>([
   *   ["http", 80],
   *   ["https", 443],
   * ]);
   * console.log(ports.size); // 2
   * ```
   */
  constructor(entries?: [K, V][]) {
    this.resetSlots(8);
    if (entries !== undefined) {
      for (const e of entries) {
        this.set(e[0], e[1]);
      }
    }
  }
  private resetSlots(capacity: i32): void {
    let n: i32 = 8;
    while (n < capacity * 2) {
      n *= 2;
    }
    const slots: i32[] = [];
    for (let i: i32 = 0; i < n; i++) {
      slots.push(-1);
    }
    this.slots = slots;
    this.mask = n - 1;
  }
  /**
   * The number of key-value entries currently in the map.
   *
   * @returns Entry count.
   */
  get size(): number {
    return this.count;
  }
  private find(k: K): i32 {
    const slots = this.slots;
    const mask = this.mask;
    const ks = this.ks;
    let h = __hash(k) & mask;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return -1;
      }
      if (e >= 0 && __sameKey(ks[e], k)) {
        return e;
      }
      h = (h + 1) & mask;
    }
  }
  private insertSlot(k: K, e: i32): void {
    const slots = this.slots;
    const mask = this.mask;
    let h = __hash(k) & mask;
    while (slots[h] >= 0) {
      h = (h + 1) & mask;
    }
    slots[h] = e;
  }
  /** Drops deleted entries and rebuilds the table. */
  private rebuild(): void {
    const oldKs = this.ks;
    const oldVs = this.vs;
    const oldLive = this.live;
    const ks: K[] = [];
    const vs: V[] = [];
    const live: boolean[] = [];
    for (let i: i32 = 0; i < oldKs.length; i++) {
      if (oldLive[i]) {
        ks.push(oldKs[i]);
        vs.push(oldVs[i]);
        live.push(true);
      }
    }
    this.ks = ks;
    this.vs = vs;
    this.live = live;
    this.resetSlots(ks.length + 1);
    for (let i: i32 = 0; i < ks.length; i++) {
      this.insertSlot(ks[i], i);
    }
  }
  /**
   * Inserts or updates the entry for key `k` with value `v`.
   *
   * @remarks
   * If `k` is already present (using SameValueZero equality), its value is
   * replaced in place without changing its iteration order. Otherwise, a new
   * entry is appended at the end.
   *
   * @param k - Key to insert or update.
   * @param v - Value to associate with `k`.
   * @returns This `Map` instance for method chaining.
   *
   * @example
   * ```ts
   * const scores = new Map<string, number>();
   * scores.set("alice", 10).set("bob", 20).set("alice", 15);
   * console.log(scores.get("alice")); // 15
   * ```
   */
  set(k: K, v: V): Map<K, V> {
    const slots = this.slots;
    const mask = this.mask;
    const ks = this.ks;
    let h = __hash(k) & mask;
    let firstDel: i32 = -1;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        break;
      }
      if (e >= 0) {
        if (__sameKey(ks[e], k)) {
          this.vs[e] = v;
          return this;
        }
      } else if (firstDel < 0) {
        firstDel = h;
      }
      h = (h + 1) & mask;
    }
    // Keep the table at most half full (deleted entries included).
    if ((ks.length + 1) * 2 > slots.length) {
      this.rebuild();
      const idx = this.ks.length;
      this.ks.push(k);
      this.vs.push(v);
      this.live.push(true);
      this.insertSlot(k, idx);
      this.count++;
      return this;
    }
    const idx = ks.length;
    ks.push(k);
    this.vs.push(v);
    this.live.push(true);
    slots[firstDel >= 0 ? firstDel : h] = idx;
    this.count++;
    return this;
  }
  /**
   * Returns the value associated with key `k`, or `undefined` if `k` is not in
   * the map.
   *
   * @remarks
   * If `V` itself allows `undefined`, use {@link has} to distinguish between a
   * missing key and a key explicitly mapped to `undefined`.
   *
   * @param k - Key to look up.
   * @returns The associated value, or `undefined` if absent.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["x", 42]]);
   * console.log(m.get("x")); // 42
   * console.log(m.get("y")); // undefined
   * ```
   */
  get(k: K): V | undefined {
    const e = this.find(k);
    return e < 0 ? undefined : this.vs[e];
  }
  /**
   * Checks whether an entry with key `k` exists in the map using SameValueZero
   * equality.
   *
   * @param k - Key to test for membership.
   * @returns `true` if `k` is present; otherwise `false`.
   *
   * @example
   * ```ts
   * const m = new Map<number, string>([[NaN, "not a number"]]);
   * console.log(m.has(NaN)); // true
   * ```
   */
  has(k: K): boolean {
    return this.find(k) >= 0;
  }
  /**
   * Removes the entry for key `k` from the map.
   *
   * @param k - Key to remove.
   * @returns `true` if the key existed and was removed; `false` otherwise.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["a", 1]]);
   * console.log(m.delete("a")); // true
   * console.log(m.delete("a")); // false
   * ```
   */
  delete(k: K): boolean {
    const slots = this.slots;
    const mask = this.mask;
    const ks = this.ks;
    let h = __hash(k) & mask;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return false;
      }
      if (e >= 0 && __sameKey(ks[e], k)) {
        slots[h] = -2;
        this.live[e] = false;
        this.count--;
        return true;
      }
      h = (h + 1) & mask;
    }
  }
  /**
   * Removes all entries from the map and resets {@link size} to `0`.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["a", 1], ["b", 2]]);
   * m.clear();
   * console.log(m.size); // 0
   * ```
   */
  clear(): void {
    this.ks = [];
    this.vs = [];
    this.live = [];
    this.count = 0;
    this.resetSlots(8);
  }
  /**
   * Invokes `f` once for each entry in the map in insertion order.
   *
   * @remarks
   * Note the ECMAScript callback parameter order: `(value, key, map)`, with
   * the value first and the key second.
   *
   * @param f - Callback receiving `(value, key, map)` for each live entry.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["a", 1], ["b", 2]]);
   * m.forEach((value, key) => {
   *   console.log(key + "=" + value);
   * });
   * ```
   */
  forEach(f: (v: V, k: K, m: Map<K, V>) => void): void {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        f(this.vs[i], this.ks[i], this);
      }
    }
  }
  /**
   * Returns a generator yielding every key in the map in insertion order.
   *
   * @returns Generator of map keys.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["first", 1], ["second", 2]]);
   * for (const k of m.keys()) {
   *   console.log(k);
   * }
   * ```
   */
  *keys(): Generator<K> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        yield this.ks[i];
      }
    }
  }
  /**
   * Returns a generator yielding every value in the map in insertion order.
   *
   * @returns Generator of map values.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["a", 10], ["b", 20]]);
   * let sum = 0;
   * for (const v of m.values()) {
   *   sum += v;
   * }
   * console.log(sum); // 30
   * ```
   */
  *values(): Generator<V> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        yield this.vs[i];
      }
    }
  }
  /**
   * Returns a generator yielding `[key, value]` tuples in insertion order.
   *
   * @returns Generator of `[key, value]` entry tuples.
   *
   * @example
   * ```ts
   * const m = new Map<string, number>([["x", 1], ["y", 2]]);
   * for (const [k, v] of m.entries()) {
   *   console.log(k, v);
   * }
   * ```
   */
  *entries(): Generator<[K, V]> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        const e: [K, V] = [this.ks[i], this.vs[i]];
        yield e;
      }
    }
  }
  /**
   * Default iterator for `Map`, yielding `[key, value]` tuples in insertion
   * order (equivalent to {@link entries}).
   *
   * @returns Generator of `[key, value]` entry tuples.
   */
  *[Symbol.iterator](): Generator<[K, V]> {
    yield* this.entries();
  }
}

/**
 * An insertion-ordered collection of unique values compared with SameValueZero
 * equality.
 *
 * @remarks
 * Duplicate elements are ignored on insertion without changing the existing
 * element's position. Deleting and re-adding a value places it at the end of
 * iteration order. `NaN` is considered equal to `NaN`, and `-0` equals `+0`.
 *
 * @template T - Type of elements stored in the set.
 *
 * @example
 * Deduplicating values while preserving first-seen order:
 * ```ts
 * const set = new Set<number>([1, 2, 2, 3]);
 * console.log(set.size); // 3
 * for (const n of set) {
 *   console.log(n); // 1, 2, 3
 * }
 * ```
 */
class Set<T> {
  private map: Map<T, boolean> = new Map<T, boolean>();
  /**
   * Creates a new `Set`, optionally populated from an initial array of items.
   *
   * @param items - Optional initial elements added in order (duplicates ignored).
   */
  constructor(items?: T[]) {
    if (items !== undefined) {
      for (const x of items) {
        this.map.set(x, true);
      }
    }
  }
  /**
   * The number of unique values currently in the set.
   *
   * @returns Element count.
   */
  get size(): number {
    return this.map.size;
  }
  /**
   * Adds `x` to the set if it is not already present.
   *
   * If `x` is already a member (by SameValueZero equality), the set is
   * unchanged and the existing iteration position is preserved.
   *
   * @param x - Value to add.
   * @returns This `Set` instance for method chaining.
   *
   * @example
   * ```ts
   * const tags = new Set<string>();
   * tags.add("ts").add("wasm").add("ts");
   * console.log(tags.size); // 2
   * ```
   */
  add(x: T): Set<T> {
    this.map.set(x, true);
    return this;
  }
  /**
   * Checks whether `x` is a member of the set using SameValueZero equality.
   *
   * @param x - Value to test for membership.
   * @returns `true` if `x` is present; otherwise `false`.
   *
   * @example
   * ```ts
   * const s = new Set<string>(["read", "write"]);
   * console.log(s.has("read"));  // true
   * console.log(s.has("admin")); // false
   * ```
   */
  has(x: T): boolean {
    return this.map.has(x);
  }
  /**
   * Removes `x` from the set.
   *
   * @param x - Value to remove.
   * @returns `true` if `x` was present and removed; `false` otherwise.
   *
   * @example
   * ```ts
   * const s = new Set<number>([1, 2]);
   * console.log(s.delete(1)); // true
   * console.log(s.delete(1)); // false
   * ```
   */
  delete(x: T): boolean {
    return this.map.delete(x);
  }
  /**
   * Removes all elements from the set and resets {@link size} to `0`.
   */
  clear(): void {
    this.map.clear();
  }
  /**
   * Invokes `f` once for each element in the set in insertion order.
   *
   * For compatibility with {@link Map.forEach}, the element is passed as both
   * the first and second arguments to `f`.
   *
   * @param f - Callback receiving `(value, value, set)` for each element.
   *
   * @example
   * ```ts
   * const s = new Set<string>(["a", "b"]);
   * s.forEach((item) => console.log(item));
   * ```
   */
  forEach(f: (x: T, y: T, s: Set<T>) => void): void {
    for (const x of this.map.keys()) {
      f(x, x, this);
    }
  }
  /**
   * Returns a generator yielding every element in the set in insertion order.
   *
   * @returns Generator of set elements.
   */
  values(): Generator<T> {
    return this.map.keys();
  }
  /**
   * Alias for {@link values}, yielding every element in the set in insertion
   * order.
   *
   * @returns Generator of set elements.
   */
  keys(): Generator<T> {
    return this.map.keys();
  }
  /**
   * Returns a generator yielding `[value, value]` for every element in the
   * set in insertion order (the same shape as `Map.prototype.entries`).
   *
   * @returns Generator of `[value, value]` pairs.
   */
  *entries(): Generator<[T, T]> {
    for (const x of this.map.keys()) {
      yield [x, x];
    }
  }
  /**
   * Default iterator for `Set`, yielding every element in insertion order.
   *
   * @returns Generator of set elements.
   */
  *[Symbol.iterator](): Generator<T> {
    yield* this.map.keys();
  }
}

/**
 * Holds a weak reference to a heap object without preventing it from being
 * garbage-collected.
 *
 * @template T - Target object type.
 *
 * @example
 * ```ts
 * let obj: Node | null = new Node(1);
 * const ref = new WeakRef(obj);
 * console.log(ref.deref() !== undefined); // true
 * ```
 */
class WeakRef<T> {
  private cell: unknown;

  /**
   * Creates a weak reference targeting `target`.
   *
   * @param target - Heap object to reference weakly.
   * @throws {TypeError} If `target` is a primitive value, `null`, or `undefined`.
   */
  constructor(target: T) {
    this.cell = __weakRefNew(target);
  }

  /**
   * Returns the referenced object if it has not yet been reclaimed by the
   * garbage collector, or `undefined` once collected.
   *
   * @remarks
   * Always check for `undefined` before using the returned reference, and avoid
   * relying on exact garbage collection timing for program correctness.
   *
   * @returns The live target object or `undefined`.
   *
   * @example
   * ```ts
   * class Entry { constructor(public name: string) {} }
   * const ref = new WeakRef(new Entry("cached"));
   * const current = ref.deref();
   * if (current !== undefined) {
   *   console.log(current.name);
   * }
   * ```
   */
  deref(): T | undefined {
    return __weakRefDeref<T>(this.cell);
  }
}

/**
 * A collection of key-value pairs where keys are held weakly as ephemerons:
 * once a key is no longer strongly reachable elsewhere, both the key and its
 * associated value become eligible for garbage collection.
 *
 * @remarks
 * Because keys may be reclaimed unpredictably by garbage collection, `WeakMap`
 * is intentionally not iterable and does not expose `size` or `clear()`. Keys
 * must be heap objects compared by reference identity; primitives, `null`, and
 * `undefined` are rejected with a {@link TypeError}.
 *
 * @template K - Weak key object type.
 * @template V - Associated value type.
 *
 * @example
 * Attaching private metadata to objects without leaking memory:
 * ```ts
 * class Node { constructor(public id: number) {} }
 * const cache = new WeakMap<Node, string>();
 * const node = new Node(1);
 * cache.set(node, "metadata");
 * console.log(cache.get(node)); // "metadata"
 * ```
 */
class WeakMap<K, V> {
  private eps: unknown[] = [];
  private hashes: i32[] = [];
  private live: boolean[] = [];
  private count: i32 = 0;
  /** Entry index per slot; -1: empty, -2: deleted tombstone. */
  private slots: i32[] = [];
  private mask: i32 = -1;

  /**
   * Creates a new `WeakMap`, optionally populated from `[key, value]` entries.
   *
   * @param entries - Optional initial `[key, value]` tuples.
   * @throws {TypeError} If any key in `entries` is a primitive, `null`, or `undefined`.
   */
  constructor(entries?: [K, V][]) {
    this.resetSlots(8);
    if (entries !== undefined) {
      for (const e of entries) {
        this.set(e[0], e[1]);
      }
    }
  }

  private resetSlots(capacity: i32): void {
    let n: i32 = 8;
    while (n < capacity * 2) {
      n *= 2;
    }
    const slots: i32[] = [];
    __arrayReserve(slots, n);
    for (let i: i32 = 0; i < n; i++) {
      slots.push(-1);
    }
    this.slots = slots;
    this.mask = n - 1;
  }

  private find(k: K): i32 {
    const slots = this.slots;
    const mask = this.mask;
    const eps = this.eps;
    const live = this.live;
    let h = __hash(k) & mask;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return -1;
      }
      if (e >= 0 && live[e]) {
        const ek = __ephemeronKey<K>(eps[e]);
        if (ek !== undefined && ek === k) {
          return e;
        }
      }
      h = (h + 1) & mask;
    }
  }

  private insertSlot(hash: i32, e: i32): void {
    const slots = this.slots;
    const mask = this.mask;
    let h = hash & mask;
    while (slots[h] >= 0) {
      h = (h + 1) & mask;
    }
    slots[h] = e;
  }

  /** Drops deleted and GC-reclaimed entries and rebuilds the hash table. */
  private rebuild(): void {
    const oldEps = this.eps;
    const oldHashes = this.hashes;
    const oldLive = this.live;
    const eps: unknown[] = [];
    const hashes: i32[] = [];
    const live: boolean[] = [];
    for (let i: i32 = 0; i < oldEps.length; i++) {
      if (oldLive[i] && __ephemeronKey<K>(oldEps[i]) !== undefined) {
        eps.push(oldEps[i]);
        hashes.push(oldHashes[i]);
        live.push(true);
      }
    }
    this.eps = eps;
    this.hashes = hashes;
    this.live = live;
    this.count = eps.length;
    this.resetSlots(eps.length + 1);
    for (let i: i32 = 0; i < eps.length; i++) {
      this.insertSlot(hashes[i], i);
    }
  }

  /**
   * Associates `value` with weak key `key` and returns `this`.
   *
   * @param key - Heap object key.
   * @param value - Value to associate with `key`.
   * @returns This `WeakMap` instance for method chaining.
   * @throws {TypeError} If `key` is a primitive value, `null`, or `undefined`.
   *
   * @example
   * ```ts
   * class User { constructor(public name: string) {} }
   * const roles = new WeakMap<User, string>();
   * const u = new User("Ada");
   * roles.set(u, "admin");
   * console.log(roles.get(u)); // "admin"
   * ```
   */
  set(key: K, value: V): WeakMap<K, V> {
    const boxedVal: V | undefined = value;
    const e = this.find(key);
    if (e >= 0) {
      __ephemeronSetVal(this.eps[e], boxedVal);
      return this;
    }
    const ep = __ephemeronNew(key, boxedVal);
    if ((this.eps.length + 1) * 2 >= this.slots.length) {
      this.rebuild();
    }
    const idx = this.eps.length;
    const hash = __hash(key);
    this.eps.push(ep);
    this.hashes.push(hash);
    this.live.push(true);
    this.count++;
    this.insertSlot(hash, idx);
    return this;
  }

  /**
   * Returns the value associated with `key`, or `undefined` if absent.
   *
   * @param key - Object key to look up.
   * @returns Associated value or `undefined`.
   */
  get(key: K): V | undefined {
    const e = this.find(key);
    if (e < 0) {
      return undefined;
    }
    return __ephemeronVal<V>(this.eps[e]);
  }

  /**
   * Checks whether `key` is currently present in the map.
   *
   * @param key - Object key to test.
   * @returns `true` if `key` is present; otherwise `false`.
   */
  has(key: K): boolean {
    return this.find(key) >= 0;
  }

  /**
   * Removes `key` and its associated value from the map.
   *
   * @param key - Object key to remove.
   * @returns `true` if `key` was present and removed; otherwise `false`.
   */
  delete(key: K): boolean {
    const slots = this.slots;
    const mask = this.mask;
    const eps = this.eps;
    const live = this.live;
    let h = __hash(key) & mask;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return false;
      }
      if (e >= 0 && live[e]) {
        const ek = __ephemeronKey<K>(eps[e]);
        if (ek !== undefined && ek === key) {
          live[e] = false;
          slots[h] = -2;
          this.count--;
          return true;
        }
      }
      h = (h + 1) & mask;
    }
  }
}

/**
 * A collection of weakly held object values: membership does not prevent an
 * object from being garbage-collected.
 *
 * @remarks
 * Because members may be collected at any time, `WeakSet` is not iterable and
 * does not expose `size` or `clear()`. Elements must be heap objects compared
 * by reference identity; primitives, `null`, and `undefined` throw a
 * {@link TypeError}.
 *
 * @template T - Weak element object type.
 *
 * @example
 * Tracking visited objects during graph traversal without retaining them:
 * ```ts
 * class Node { constructor(public id: number) {} }
 * const seen = new WeakSet<Node>();
 * const node = new Node(1);
 * seen.add(node);
 * console.log(seen.has(node)); // true
 * ```
 */
class WeakSet<T> {
  private map: WeakMap<T, boolean> = new WeakMap<T, boolean>();

  /**
   * Creates a new `WeakSet`, optionally populated from an initial array of
   * objects.
   *
   * @param values - Optional initial elements.
   * @throws {TypeError} If any element in `values` is a primitive, `null`, or `undefined`.
   */
  constructor(values?: T[]) {
    if (values !== undefined) {
      for (const v of values) {
        this.map.set(v, true);
      }
    }
  }

  /**
   * Adds `value` to the set and returns `this`.
   *
   * @param value - Heap object to add.
   * @returns This `WeakSet` instance for method chaining.
   * @throws {TypeError} If `value` is a primitive value, `null`, or `undefined`.
   *
   * @example
   * ```ts
   * class Session {}
   * const active = new WeakSet<Session>();
   * const s = new Session();
   * active.add(s);
   * console.log(active.has(s)); // true
   * ```
   */
  add(value: T): WeakSet<T> {
    this.map.set(value, true);
    return this;
  }

  /**
   * Checks whether `value` is currently in the set.
   *
   * @param value - Object to test.
   * @returns `true` if present; otherwise `false`.
   */
  has(value: T): boolean {
    return this.map.has(value);
  }

  /**
   * Removes `value` from the set.
   *
   * @param value - Object to remove.
   * @returns `true` if `value` was present and removed; otherwise `false`.
   */
  delete(value: T): boolean {
    return this.map.delete(value);
  }
}

/**
 * The reading side of a {@link Map}: what a function that only looks a map
 * up declares. Every `Map` is a `ReadonlyMap` (structurally).
 *
 * @example
 * ```ts
 * function total(prices: ReadonlyMap<string, number>): number {
 *   let sum = 0;
 *   for (const [, p] of prices) sum += p;
 *   return sum;
 * }
 * console.log(total(new Map([["a", 1], ["b", 2]]))); // 3
 * ```
 */
interface ReadonlyMap<K, V> {
  readonly size: number;
  get(key: K): V | undefined;
  has(key: K): boolean;
  forEach(f: (value: V, key: K, map: Map<K, V>) => void): void;
  keys(): Generator<K>;
  values(): Generator<V>;
  entries(): Generator<[K, V]>;
  [Symbol.iterator](): Generator<[K, V]>;
}

/**
 * The reading side of a {@link Set}: what a function that only tests
 * membership declares. Every `Set` is a `ReadonlySet` (structurally).
 *
 * @example
 * ```ts
 * function allowed(tags: ReadonlySet<string>, t: string): boolean {
 *   return tags.has(t);
 * }
 * console.log(allowed(new Set(["a"]), "a")); // true
 * ```
 */
interface ReadonlySet<T> {
  readonly size: number;
  has(value: T): boolean;
  forEach(f: (value: T, value2: T, set: Set<T>) => void): void;
  keys(): Generator<T>;
  values(): Generator<T>;
  entries(): Generator<[T, T]>;
  [Symbol.iterator](): Generator<T>;
}
