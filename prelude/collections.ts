// Map and Set (standard library S4): generic classes, compiled only when
// used. Entries keep their insertion order; an open-addressing table of
// entry indices finds keys by `__hash` (a hash consistent with `===`, made
// by the compiler for the key type). Keys are compared with SameValueZero
// (`NaN` equals `NaN`).

function __sameKey<K>(a: K, b: K): boolean {
  return a === b || (a !== a && b !== b);
}

class __HashIndex {
  /** Entry index per slot; -1: empty. Deleted entries keep their slot. */
  slots: i32[] = [];
  mask: i32 = -1;
  constructor() {}
  reset(capacity: i32): void {
    let n: i32 = 8;
    while (n < capacity * 2) {
      n *= 2;
    }
    this.slots = [];
    for (let i: i32 = 0; i < n; i++) {
      this.slots.push(-1);
    }
    this.mask = n - 1;
  }
}

class Map<K, V> {
  private ks: K[] = [];
  private vs: V[] = [];
  private live: boolean[] = [];
  private count: i32 = 0;
  private index: __HashIndex = new __HashIndex();
  constructor(entries?: [K, V][]) {
    this.index.reset(8);
    if (entries !== undefined) {
      for (const e of entries) {
        this.set(e[0], e[1]);
      }
    }
  }
  get size(): number {
    return this.count;
  }
  private find(k: K): i32 {
    const slots = this.index.slots;
    const mask = this.index.mask;
    let h = __hash(k) & mask;
    while (true) {
      const e = slots[h];
      if (e < 0) {
        return -1;
      }
      if (this.live[e] && __sameKey(this.ks[e], k)) {
        return e;
      }
      h = (h + 1) & mask;
    }
  }
  private insertSlot(k: K, e: i32): void {
    const mask = this.index.mask;
    let h = __hash(k) & mask;
    while (this.index.slots[h] >= 0) {
      h = (h + 1) & mask;
    }
    this.index.slots[h] = e;
  }
  /** Drops deleted entries and rebuilds the table. */
  private rebuild(): void {
    const ks: K[] = [];
    const vs: V[] = [];
    const live: boolean[] = [];
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        ks.push(this.ks[i]);
        vs.push(this.vs[i]);
        live.push(true);
      }
    }
    this.ks = ks;
    this.vs = vs;
    this.live = live;
    this.index.reset(ks.length + 1);
    for (let i: i32 = 0; i < ks.length; i++) {
      this.insertSlot(ks[i], i);
    }
  }
  set(k: K, v: V): Map<K, V> {
    const e = this.find(k);
    if (e >= 0) {
      this.vs[e] = v;
      return this;
    }
    // Keep the table at most half full (deleted entries included).
    if ((this.ks.length + 1) * 2 > this.index.slots.length) {
      this.rebuild();
    }
    this.ks.push(k);
    this.vs.push(v);
    this.live.push(true);
    this.insertSlot(k, this.ks.length - 1);
    this.count++;
    return this;
  }
  get(k: K): V | undefined {
    const e = this.find(k);
    return e < 0 ? undefined : this.vs[e];
  }
  has(k: K): boolean {
    return this.find(k) >= 0;
  }
  delete(k: K): boolean {
    const e = this.find(k);
    if (e < 0) {
      return false;
    }
    this.live[e] = false;
    this.count--;
    return true;
  }
  clear(): void {
    this.ks = [];
    this.vs = [];
    this.live = [];
    this.count = 0;
    this.index.reset(8);
  }
  forEach(f: (v: V, k: K, m: Map<K, V>) => void): void {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        f(this.vs[i], this.ks[i], this);
      }
    }
  }
  *keys(): Generator<K> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        yield this.ks[i];
      }
    }
  }
  *values(): Generator<V> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        yield this.vs[i];
      }
    }
  }
  *entries(): Generator<[K, V]> {
    for (let i: i32 = 0; i < this.ks.length; i++) {
      if (this.live[i]) {
        const e: [K, V] = [this.ks[i], this.vs[i]];
        yield e;
      }
    }
  }
  *[Symbol.iterator](): Generator<[K, V]> {
    yield* this.entries();
  }
}

class Set<T> {
  private map: Map<T, boolean> = new Map<T, boolean>();
  constructor(items?: T[]) {
    if (items !== undefined) {
      for (const x of items) {
        this.map.set(x, true);
      }
    }
  }
  get size(): number {
    return this.map.size;
  }
  add(x: T): Set<T> {
    this.map.set(x, true);
    return this;
  }
  has(x: T): boolean {
    return this.map.has(x);
  }
  delete(x: T): boolean {
    return this.map.delete(x);
  }
  clear(): void {
    this.map.clear();
  }
  forEach(f: (x: T, y: T, s: Set<T>) => void): void {
    for (const x of this.map.keys()) {
      f(x, x, this);
    }
  }
  values(): Generator<T> {
    return this.map.keys();
  }
  keys(): Generator<T> {
    return this.map.keys();
  }
  *[Symbol.iterator](): Generator<T> {
    yield* this.map.keys();
  }
}

// Object helpers (S5, C7f): dictionary values/entries/assign and overloaded
// `Object.fromEntries`.

class __Object {
  static values<T>(d: Record<string, T>): T[] {
    const out: T[] = [];
    for (const k in d) {
      out.push(d[k]!);
    }
    return out;
  }

  static entries<T>(d: Record<string, T>): [string, T][] {
    const out: [string, T][] = [];
    for (const k in d) {
      const e: [string, T] = [k, d[k]!];
      out.push(e);
    }
    return out;
  }

  static fromEntries<V>(entries: [string, V][]): Record<string, V>;
  static fromEntries<V>(entries: Map<string, V>): Record<string, V>;
  static fromEntries<V>(entries: [string, V][] | Map<string, V>): Record<string, V> {
    const out: Record<string, V> = {};
    if (Array.isArray(entries)) {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    } else {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    }
    return out;
  }

  /** `Object.assign` from an `any` value or a dictionary: copies at run time. */
  static assign(target: any, src: any): void {
    for (const k of Object.keys(src)) {
      target[k] = src[k];
    }
  }

  static assignDict<T>(target: Record<string, T>, src: Record<string, T>): void {
    for (const k in src) {
      target[k] = src[k]!;
    }
  }

  static assignToDict<T>(target: Record<string, T>, src: any): void {
    for (const k of Object.keys(src)) {
      target[k] = src[k] as T;
    }
  }

  static assignFromDict<T>(target: any, src: Record<string, T>): void {
    for (const k in src) {
      target[k] = src[k]!;
    }
  }
}
