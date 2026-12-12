/**
 * Built-in generic collection classes: {@link Map} and {@link Set}.
 *
 * Both collections preserve insertion order during iteration and compare keys
 * using the SameValueZero algorithm (where `NaN` equals `NaN` and `-0` equals
 * `+0`).
 *
 * @example
 * ```ts
 * const counts = new Map<string, number>([["a", 1]]);
 * counts.set("b", 2);
 * const tags = new Set<string>(["x", "y", "x"]);
 * ```
 *
 * @module
 */

function __sameKey<K>(a: K, b: K): boolean {
  return a === b || (a !== a && b !== b);
}

/**
 * An insertion-ordered collection of key-value pairs supporting arbitrary key
 * types compared with SameValueZero equality.
 *
 * @template K - Type of keys stored in the map.
 * @template V - Type of values stored in the map.
 *
 * @example
 * ```ts
 * const map = new Map<string, number>();
 * map.set("apples", 3).set("pears", 5);
 * console.log(map.get("apples")); // 3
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
   * @param entries - Optional initial `[key, value]` tuples inserted in order.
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
   * @param k - Key to insert or update.
   * @param v - Value to associate with `k`.
   * @returns This `Map` instance for method chaining.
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
   * @param k - Key to look up.
   * @returns The associated value, or `undefined` if absent.
   */
  get(k: K): V | undefined {
    const e = this.find(k);
    return e < 0 ? undefined : this.vs[e];
  }
  /**
   * Checks whether an entry with key `k` exists in the map.
   *
   * @param k - Key to test for membership.
   * @returns `true` if `k` is present; otherwise `false`.
   */
  has(k: K): boolean {
    return this.find(k) >= 0;
  }
  /**
   * Removes the entry for key `k` from the map.
   *
   * @param k - Key to remove.
   * @returns `true` if the key existed and was removed; `false` otherwise.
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
  /** Removes all entries from the map. */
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
   * @param f - Callback receiving `(value, key, map)` for each live entry.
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
 * @template T - Type of elements stored in the set.
 *
 * @example
 * ```ts
 * const set = new Set<number>([1, 2, 2, 3]);
 * console.log(set.size); // 3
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
   * @param x - Value to add.
   * @returns This `Set` instance for method chaining.
   */
  add(x: T): Set<T> {
    this.map.set(x, true);
    return this;
  }
  /**
   * Checks whether `x` is a member of the set.
   *
   * @param x - Value to test for membership.
   * @returns `true` if `x` is present; otherwise `false`.
   */
  has(x: T): boolean {
    return this.map.has(x);
  }
  /**
   * Removes `x` from the set.
   *
   * @param x - Value to remove.
   * @returns `true` if `x` was present and removed; `false` otherwise.
   */
  delete(x: T): boolean {
    return this.map.delete(x);
  }
  /** Removes all elements from the set. */
  clear(): void {
    this.map.clear();
  }
  /**
   * Invokes `f` once for each element in the set in insertion order.
   *
   * @param f - Callback receiving `(value, value, set)` for each element.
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
  private cell: any;

  /**
   * Creates a weak reference targeting `target`.
   *
   * @param target - Object to reference weakly. Throws a `TypeError` for
   *   primitives, `null`, or `undefined`.
   */
  constructor(target: T) {
    this.cell = __weakRefNew(target);
  }

  /**
   * Returns the referenced object if it has not yet been reclaimed by the
   * garbage collector, or `undefined` once collected.
   *
   * @returns The live target object or `undefined`.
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
 * @template K - Weak key object type.
 * @template V - Associated value type.
 *
 * @example
 * ```ts
 * const cache = new WeakMap<Node, string>();
 * cache.set(node, "metadata");
 * console.log(cache.get(node)); // "metadata"
 * ```
 */
class WeakMap<K, V> {
  private eps: any[] = [];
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
    const eps: any[] = [];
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
   * @param key - Object key (throws `TypeError` for primitives, `null`, or `undefined`).
   * @param value - Value to associate with `key`.
   * @returns This `WeakMap` instance.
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
 * @template T - Weak element object type.
 *
 * @example
 * ```ts
 * const seen = new WeakSet<Node>();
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
   * @param value - Object to add (throws `TypeError` for primitives, `null`, or `undefined`).
   * @returns This `WeakSet` instance.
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
