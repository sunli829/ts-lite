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
  /** Whether the interpreter runs this, where one call of the runtime is
   * faster than a loop. (In native code it is the other way round.) */
  export function interpreted(): boolean;
  /** The entry of `key` in `keys`, or `-1 - slot`, the slot a new one goes
   * to (-1 without slots). */
  export function find<K>(slots: i32[], keys: K[], live: boolean[], key: unknown): i32;
  export function findNum<K>(slots: i32[], keys: K[], live: boolean[], key: number): i32;
  /** As `find`, of the ephemerons of a `WeakMap`. */
  export function findWeak(slots: i32[], keys: unknown[], live: boolean[], key: unknown): i32;
  /** Adds the `items` from `from` on that are no keys yet, until there are
   * too few slots for one more or one has to be added by `set`; the first
   * one left. */
  export function addAll<K>(slots: i32[], keys: K[], live: boolean[], items: K[], from: i32): i32;
  /** Makes `slots`, a new array, the table of `keys`, with `n` slots. */
  export function fill<K>(slots: i32[], keys: K[], n: i32): void;
}

import {
  str as __hashStr,
  num as __hashNum,
  value as __hashValue,
  ref as __hashRef,
  find as __hashFind,
  findNum as __hashFindNum,
  findWeak as __hashFindWeak,
  addAll as __hashAddAll,
  fill as __hashFill,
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
  if (typeof k === "object" && k !== null) {
    return __hashRef(k);
  }
  return __hashValue(k);
}

function __sameKey<K>(a: K, b: K): boolean {
  return a === b || (a !== a && b !== b) || (typeof a === "number" && typeof b === "number" && isNaN(a) && isNaN(b));
}

/** The entries from which on a `Map` has slots. */
const __FEW: i32 = 9;

/** How a `Map`'s entries moved, for the iterations under way: those begun
 * before each time its deleted entries were dropped. */
class __MapMoves {
  /** The places left out, ascending (`null`: all). */
  removed: i32[] | null = null;
  /** The moves after these, once there are. */
  next: __MapMoves | null = null;

  /** Where the entries from place `i` on are after all the moves. */
  now(i: i32): i32 {
    let at = i;
    let moves: __MapMoves = this;
    while (moves.next !== null) {
      const removed = moves.removed;
      if (removed === null) {
        at = 0;
      } else {
        let before: i32 = 0;
        while (before < removed.length && removed[before] < at) {
          before++;
        }
        at -= before;
      }
      moves = moves.next;
    }
    return at;
  }
}

/** What a map keeps of the key `k`: `0` for `-0`. */
function __asKey<K>(k: K): K {
  return typeof k === "number" && k === 0 ? (0 as any as K) : k;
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
  /** The `items` by the key `keySelector` gives for each. */
  static groupBy<K, T>(items: Iterable<T>, keySelector: (item: T, index: number) => K): Map<K, T[]> {
    const out = new Map<K, T[]>();
    let i = 0;
    for (const x of items) {
      const key = keySelector(x, i++);
      const group = out.get(key);
      if (group === undefined) {
        out.set(key, [x]);
      } else {
        group.push(x);
      }
    }
    return out;
  }

  private ks: K[] = [];
  private vs: V[] = [];
  private live: boolean[] = [];
  private count: i32 = 0;
  /** Entry index per slot; -1: empty, -2: deleted tombstone. None until
   * there are more than a few entries, which are looked through instead. */
  private slots: i32[] = [];
  /** -1: without slots. */
  private mask: i32 = -1;
  /** The moves to come of the entries; `null` while nothing iterates. */
  private moves: __MapMoves | null = null;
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
    if (entries !== undefined) {
      for (const e of entries) {
        this.set(e[0], e[1]);
      }
    }
  }
  /**
   * The number of key-value entries currently in the map.
   *
   * @returns Entry count.
   */
  get size(): number {
    return this.count;
  }
  /** The entry of `k`, or `-1 - slot`, the slot a new one goes to (-1
   * without slots). */
  private find(k: K): i32 {
    if (__interpreted()) {
      return typeof k === "number"
        ? __hashFindNum(this.slots, this.ks, this.live, k)
        : __hashFind(this.slots, this.ks, this.live, k);
    }
    const mask = this.mask;
    const ks = this.ks;
    if (mask < 0) {
      return this.look(k);
    }
    const slots = this.slots;
    let h = __hash(k) & mask;
    let firstDel: i32 = -1;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return -1 - (firstDel >= 0 ? firstDel : h);
      }
      if (e < 0) {
        firstDel = firstDel < 0 ? h : firstDel;
      } else if (__sameKey(ks[e], k)) {
        return e;
      }
      h = (h + 1) & mask;
    }
  }
  /** `find` without slots. */
  private look(k: K): i32 {
    const ks = this.ks;
    for (let i: i32 = 0; i < ks.length; i++) {
      if (__sameKey(ks[i], k) && this.live[i]) {
        return i;
      }
    }
    return -1;
  }
  /** The moves an iteration beginning now follows. */
  private followed(): __MapMoves {
    let moves = this.moves;
    if (moves === null) {
      moves = new __MapMoves();
      this.moves = moves;
    }
    return moves;
  }

  /** The entries move, those at `removed` left out (`null`: all). */
  private moved(removed: i32[] | null): void {
    const moves = this.moves;
    if (moves !== null) {
      moves.removed = removed;
      moves.next = new __MapMoves();
      this.moves = moves.next;
    }
  }

  /** Drops deleted entries and rebuilds the table. */
  private rebuild(): void {
    // (Mostly the map has grown, with nothing deleted.)
    if (this.count === this.ks.length) {
      this.fillSlots();
      return;
    }
    const oldKs = this.ks;
    const oldVs = this.vs;
    const oldLive = this.live;
    const ks: K[] = [];
    const vs: V[] = [];
    const live: boolean[] = [];
    const followed = this.moves !== null;
    const removed: i32[] = [];
    for (let i: i32 = 0; i < oldKs.length; i++) {
      if (oldLive[i]) {
        ks.push(oldKs[i]);
        vs.push(oldVs[i]);
        live.push(true);
      } else if (followed) {
        removed.push(i);
      }
    }
    this.moved(removed);
    this.ks = ks;
    this.vs = vs;
    this.live = live;
    this.fillSlots();
  }

  /** Makes the table of the entries, with room for more. */
  private fillSlots(): void {
    const ks = this.ks;
    if (ks.length < __FEW) {
      this.slots = [];
      this.mask = -1;
      return;
    }
    let n: i32 = 8;
    while (n < (ks.length + 1) * 2) {
      n *= 2;
    }
    const slots: i32[] = [];
    __hashFill(slots, ks, n);
    this.slots = slots;
    this.mask = n - 1;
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
    const e = this.find(k);
    if (e >= 0) {
      this.vs[e] = v;
      return this;
    }
    return this.__add(k, v, -1 - e);
  }
  /** `set(k, v)` for each of `keys` (of a new map). */
  __addKeys(keys: K[], v: V): void {
    let i: i32 = 0;
    while (i < keys.length) {
      if (this.mask >= 0 && __interpreted()) {
        const before = this.ks.length;
        i = __hashAddAll(this.slots, this.ks, this.live, keys, i);
        for (let n: i32 = before; n < this.ks.length; n++) {
          this.vs.push(v);
          this.count++;
        }
        if (i >= keys.length) {
          return;
        }
      }
      this.set(keys[i], v);
      i++;
    }
  }
  /** A new entry, in slot `slot` if there are slots. */
  private __add(k: K, v: V, slot: i32): Map<K, V> {
    const ks = this.ks;
    const slots = this.slots;
    const few = this.mask < 0;
    // Keep the table at most half full (deleted entries included).
    if (!few && (ks.length + 1) * 2 > slots.length) {
      this.rebuild();
      return this.set(k, v);
    }
    if (!few) {
      slots[slot] = ks.length;
    }
    ks.push(__asKey(k));
    this.vs.push(v);
    this.live.push(true);
    this.count++;
    if (few && ks.length >= __FEW) {
      this.rebuild();
    }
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
    const mask = this.mask;
    const ks = this.ks;
    if (mask < 0) {
      const e = this.look(k);
      if (e >= 0) {
        this.remove(e);
      }
      return e >= 0;
    }
    const slots = this.slots;
    let h = __hash(k) & mask;
    while (true) {
      const e = slots[h];
      if (e === -1) {
        return false;
      }
      if (e >= 0 && __sameKey(ks[e], k)) {
        slots[h] = -2;
        this.remove(e);
        return true;
      }
      h = (h + 1) & mask;
    }
  }
  /** Entry `e` goes: its key and value now, its place once most are gone. */
  private remove(e: i32): void {
    const ks = this.ks;
    this.live[e] = false;
    this.count--;
    __arrayVacate(ks, e);
    __arrayVacate(this.vs, e);
    const deleted = ks.length - this.count;
    if (deleted > 32 && deleted > this.count) {
      this.rebuild();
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
    this.moved(null);
    this.slots = [];
    this.mask = -1;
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
    let moves = this.followed();
    for (let i: i32 = 0; ; i++) {
      if (moves.next !== null) {
        i = moves.now(i);
        moves = this.followed();
      }
      if (i >= this.ks.length) {
        return;
      }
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
  keys(): Generator<K> {
    return this.__keys("Map Iterator");
  }
  /** `Set.prototype.forEach` of `set`, whose map this is. */
  __eachKey<S>(f: (x: K, y: K, set: S) => void, set: S): void {
    let moves = this.followed();
    for (let i: i32 = 0; ; i++) {
      if (moves.next !== null) {
        i = moves.now(i);
        moves = this.followed();
      }
      if (i >= this.ks.length) {
        return;
      }
      if (this.live[i]) {
        const k = this.ks[i];
        f(k, k, set);
      }
    }
  }
  /** The keys, as the elements of the `Set` this is the map of. */
  __elements(): Generator<K> {
    return this.__keys("Set Iterator");
  }
  private __keys(kind: string): Generator<K> {
    let moves = this.followed();
    let next: i32 = 0;
    return new Generator<K>((g: Generator<K>): boolean => {
      if (moves.next !== null) {
        next = moves.now(next);
        moves = this.followed();
      }
      const live = this.live;
      if (g.mode === 4 && this.count === live.length && __arrayAppend(__wanted as any as K[], this.ks, next, live.length)) {
        next = live.length;
        return false;
      }
      for (let i = next; i < live.length; i++) {
        if (live[i]) {
          next = i + 1;
          g.value = this.ks[i];
          return true;
        }
      }
      next = live.length;
      return false;
    }, kind);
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
  values(): Generator<V> {
    let moves = this.followed();
    let next: i32 = 0;
    return new Generator<V>((g: Generator<V>): boolean => {
      if (moves.next !== null) {
        next = moves.now(next);
        moves = this.followed();
      }
      const live = this.live;
      if (g.mode === 4 && this.count === live.length && __arrayAppend(__wanted as any as V[], this.vs, next, live.length)) {
        next = live.length;
        return false;
      }
      for (let i = next; i < live.length; i++) {
        if (live[i]) {
          next = i + 1;
          g.value = this.vs[i];
          return true;
        }
      }
      next = live.length;
      return false;
    }, "Map Iterator");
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
  entries(): Generator<[K, V]> {
    return this.__pairs();
  }
  /** The entries, whatever a class made of this one says they are. */
  private __pairs(): Generator<[K, V]> {
    let moves = this.followed();
    let next: i32 = 0;
    return new Generator<[K, V]>((g: Generator<[K, V]>): boolean => {
      if (moves.next !== null) {
        next = moves.now(next);
        moves = this.followed();
      }
      const live = this.live;
      if (g.mode === 4) {
        const out = __wanted as any as [K, V][];
        for (let i = next; i < live.length; i++) {
          if (live[i]) {
            out.push([this.ks[i], this.vs[i]]);
          }
        }
        next = live.length;
        return false;
      }
      for (let i = next; i < live.length; i++) {
        if (live[i]) {
          next = i + 1;
          g.value = [this.ks[i], this.vs[i]];
          return true;
        }
      }
      next = live.length;
      return false;
    }, "Map Iterator");
  }
  /**
   * Default iterator for `Map`, yielding `[key, value]` tuples in insertion
   * order (equivalent to {@link entries}).
   *
   * @returns Generator of `[key, value]` entry tuples.
   */
  [Symbol.iterator](): Generator<[K, V]> {
    return this.__pairs();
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
      this.map.__addKeys(items, true);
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
    this.map.__eachKey(f, this);
  }
  /**
   * Returns a generator yielding every element in the set in insertion order.
   *
   * @returns Generator of set elements.
   */
  values(): Generator<T> {
    return this.map.__elements();
  }
  /**
   * Alias for {@link values}, yielding every element in the set in insertion
   * order.
   *
   * @returns Generator of set elements.
   */
  keys(): Generator<T> {
    return this.map.__elements();
  }
  /**
   * Returns a generator yielding `[value, value]` for every element in the
   * set in insertion order (the same shape as `Map.prototype.entries`).
   *
   * @returns Generator of `[value, value]` pairs.
   */
  *entries(): Generator<[T, T]> {
    ("Set Iterator");
    for (const x of this.map.keys()) {
      yield [x, x];
    }
  }
  /**
   * Default iterator for `Set`, yielding every element in insertion order.
   *
   * @returns Generator of set elements.
   */
  [Symbol.iterator](): Generator<T> {
    return this.map.__elements();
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
    if (__interpreted()) {
      return __hashFindWeak(this.slots, this.eps, this.live, k);
    }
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
    if ((this.eps.length + 1) * 2 > this.slots.length) {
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
          eps[e] = undefined;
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
