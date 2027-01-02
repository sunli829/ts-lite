/**
 * The methods of arrays, given to `Array.prototype`.
 *
 * @remarks
 * Methods with overloads (`reduce`, `reduceRight`, `sort`) are function
 * declarations with overload signatures assigned to the prototype; the
 * implementation tells the forms apart by its rest parameter, whose length
 * is a constant in the version made for each call. `class
 * __Array` holds helpers the compiler calls for `Array.of` / `Array.from` /
 * `new Array(n)` and `for...in`.
 *
 * @example
 * ```ts
 * console.log([3, 1, 2].sort().map((x) => x * 2).reduce((a, b) => a + b));
 * ```
 *
 * @module
 */

/** Array storage. */
declare module "native:array" {
  /** Makes room for `capacity` elements in `array` without changing it. */
  export function reserve<T>(array: readonly T[], capacity: number): void;
  /** Lets go of element `index` of `array`, which is not read again before
   * it is written. */
  export function vacate<T>(array: readonly T[], index: number): void;
  /**
   * Moves `count` elements of `array` from index `from` on to `to` on, all
   * of them within its length. False: they have to be written one by one
   * (to a tuple, each of whose elements has a type of its own).
   */
  export function move<T>(array: readonly T[], to: i32, from: i32, count: i32): boolean;
  /**
   * Appends the elements `from` to before `end` of `other` to `array`.
   * False: they have to be pushed one by one (stored in another way).
   */
  export function append<T, U>(array: readonly T[], other: readonly U[], from: i32, end: i32): boolean;
  /**
   * Appends the elements of `value` to `array`. False: it is no array, or
   * they have to be pushed one by one (stored in another way).
   */
  export function appendAny(array: any[], value: unknown): boolean;
  /** The length of `value`, an array. */
  export function lengthAny(value: unknown): i32;
  /** Element `index` of `value`, an array (`undefined` past the end). */
  export function atAny(value: unknown, index: i32): any;
  /** Sorts strings by their code units. False: it has other elements. */
  export function sortText<T>(array: T[]): boolean;
  /**
   * The first index from `from` on of an element that is `value`, or -1.
   * `NaN` is found if `nan` says so. -2: they have to be compared one by one.
   */
  export function find<T>(array: readonly T[], value: unknown, from: i32, nan: boolean): i32;
  /** `find` of a number, which needs no box. */
  export function findNumber<T>(array: readonly T[], value: number, from: i32, nan: boolean): i32;
  /**
   * Whether the interpreter runs this, where a loop over elements takes many
   * times as long as the runtime does. Known when code is made: as the
   * condition of an `if`, it leaves one way only in each kind of code.
   */
  export function interpreted(): boolean;
  /** The elements' strings joined by `separator`; `undefined` when it takes
   * code of the program to make them. */
  export function joined<T>(array: readonly T[], separator: string): unknown;
}

import {
  append as __arrayAppend,
  appendAny as __arrayAppendAny,
  atAny as __arrayAtAny,
  find as __arrayFind,
  findNumber as __arrayFindNumber,
  interpreted as __interpreted,
  joined as __arrayJoined,
  lengthAny as __arrayLengthAny,
  move as __arrayMove,
  reserve as __arrayReserve,
  sortText as __arraySortText,
  vacate as __arrayVacate,
} from "native:array";

/**
 * A relative index (truncated; negative: from the end), clamped to
 * `0..=len` (`NaN` is 0).
 */
function __arrayIndex(x: number, len: i32): i32 {
  let n = Math.trunc(x);
  if (n !== n) {
    return 0;
  }
  if (n < 0) {
    n = n + len;
    return n < 0 ? 0 : i32(n);
  }
  return n > len ? len : i32(n);
}

function __arrayStringLess<T>(x: T, y: T): number {
  const a = "" + x;
  const b = "" + y;
  return a < b ? -1 : a > b ? 1 : 0;
}

/** `__arrayStringLess`, for elements most of which are strings. */
function __arrayTextLess<T>(x: T, y: T): number {
  const a = typeof x === "string" ? x : "" + x;
  const b = typeof y === "string" ? y : "" + y;
  return a < b ? -1 : a > b ? 1 : 0;
}

/*
 * The methods taking a callback visit the elements present when they start
 * (a callback's `push` does not extend the walk) and stop at the end of an
 * array the callback shortens, as JavaScript skips the missing elements.
 */

/** Calls `callbackfn` for each element. */
Array.prototype.forEach = function <T>(
  this: readonly T[],
  callbackfn: (value: T, index: number, array: readonly T[]) => void,
): void {
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    callbackfn(this[i], i, this);
  }
};

/** A generator of the elements, in order. */
Array.prototype.values = function* <T>(this: readonly T[]): Generator<T> {
  ("Array Iterator");
  for (let i: i32 = 0; i < this.length; i++) {
    yield this[i];
  }
};

/**
 * A generator of the elements, in order: what makes an array an
 * `Iterable<T>` (`for...of` over an array does not call it).
 */
Array.prototype[Symbol.iterator] = function* <T>(this: readonly T[]): Generator<T> {
  ("Array Iterator");
  for (let i: i32 = 0; i < this.length; i++) {
    yield this[i];
  }
};

/** A generator of the indices, in order. */
Array.prototype.keys = function* <T>(this: readonly T[]): Generator<number> {
  ("Array Iterator");
  for (let i: i32 = 0; i < this.length; i++) {
    yield i;
  }
};

/** A generator of `[index, element]` pairs, in order. */
Array.prototype.entries = function* <T>(this: readonly T[]): Generator<[number, T]> {
  ("Array Iterator");
  for (let i: i32 = 0; i < this.length; i++) {
    yield [i, this[i]];
  }
};

/** The results of `callbackfn` for each element. */
Array.prototype.map = function <T, U>(
  this: readonly T[],
  callbackfn: (value: T, index: number, array: readonly T[]) => U,
): U[] {
  const out: U[] = [];
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    out.push(callbackfn(this[i], i, this));
  }
  return out;
};

/**
 * The elements for which `predicate` is true (of type `S` when it is a type
 * predicate `value is S`).
 */
function __arrayFilter<T, S extends T>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => value is S,
): S[];
function __arrayFilter<T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): T[];
function __arrayFilter<T, S = T, R = boolean>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): S[] {
  const out: S[] = [];
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    const x = this[i];
    if (predicate(x, i, this)) {
      out.push(x as S);
    }
  }
  return out;
}

Array.prototype.filter = __arrayFilter;

/**
 * The elements combined by `callbackfn` from the first to the last,
 * starting with `initialValue` (or the first element; `TypeError` when
 * there is none).
 */
function __arrayReduce<T>(
  this: readonly T[],
  callbackfn: (previousValue: T, currentValue: T, currentIndex: number, array: readonly T[]) => T,
): T;
function __arrayReduce<T>(
  this: readonly T[],
  callbackfn: (previousValue: T, currentValue: T, currentIndex: number, array: readonly T[]) => T,
  initialValue: T,
): T;
function __arrayReduce<T, U>(
  this: readonly T[],
  callbackfn: (previousValue: U, currentValue: T, currentIndex: number, array: readonly T[]) => U,
  initialValue: U,
): U;
function __arrayReduce<T, U = T>(
  this: readonly T[],
  callbackfn: (previousValue: U, currentValue: T, currentIndex: number, array: readonly T[]) => U,
  ...initialValue: U[]
): U {
  for (const init of initialValue) {
    let acc = init;
    const len = this.length;
    for (let i: i32 = 0; i < len && i < this.length; i++) {
      acc = callbackfn(acc, this[i], i, this);
    }
    return acc;
  }
  if (this.length === 0) {
    throw new TypeError("Reduce of empty array with no initial value");
  }
  // Only with the first signature, where `U` is `T`.
  let acc = __sameType<U>(this[0]);
  const len = this.length;
  for (let i: i32 = 1; i < len && i < this.length; i++) {
    acc = callbackfn(acc, this[i], i, this);
  }
  return acc;
}

Array.prototype.reduce = __arrayReduce;

/** As `reduce`, from the last element to the first. */
function __arrayReduceRight<T>(
  this: readonly T[],
  callbackfn: (previousValue: T, currentValue: T, currentIndex: number, array: readonly T[]) => T,
): T;
function __arrayReduceRight<T>(
  this: readonly T[],
  callbackfn: (previousValue: T, currentValue: T, currentIndex: number, array: readonly T[]) => T,
  initialValue: T,
): T;
function __arrayReduceRight<T, U>(
  this: readonly T[],
  callbackfn: (previousValue: U, currentValue: T, currentIndex: number, array: readonly T[]) => U,
  initialValue: U,
): U;
function __arrayReduceRight<T, U = T>(
  this: readonly T[],
  callbackfn: (previousValue: U, currentValue: T, currentIndex: number, array: readonly T[]) => U,
  ...initialValue: U[]
): U {
  for (const init of initialValue) {
    let acc = init;
    for (let i: i32 = this.length - 1; i >= 0; i--) {
      if (i >= this.length) {
        continue;
      }
      acc = callbackfn(acc, this[i], i, this);
    }
    return acc;
  }
  if (this.length === 0) {
    throw new TypeError("Reduce of empty array with no initial value");
  }
  let acc = __sameType<U>(this[this.length - 1]);
  for (let i: i32 = this.length - 2; i >= 0; i--) {
    if (i >= this.length) {
      continue;
    }
    acc = callbackfn(acc, this[i], i, this);
  }
  return acc;
}

Array.prototype.reduceRight = __arrayReduceRight;

/**
 * The first element for which `predicate` is true (of type `S` when it is a
 * type predicate `value is S`).
 */
function __arrayFind<T, S extends T>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => value is S,
): S | undefined;
function __arrayFind<T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): T | undefined;
function __arrayFind<T, S = T, R = boolean>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): S | undefined {
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    const x = this[i];
    if (predicate(x, i, this)) {
      return x as S;
    }
  }
  return undefined;
}

Array.prototype.find = __arrayFind;

/** The index of the first element for which `predicate` is true (`-1`: none). */
Array.prototype.findIndex = function <T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): number {
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    if (predicate(this[i], i, this)) {
      return i;
    }
  }
  return -1;
};

/** The last element for which `predicate` is true. */
function __arrayFindLast<T, S extends T>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => value is S,
): S | undefined;
function __arrayFindLast<T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): T | undefined;
function __arrayFindLast<T, S = T, R = boolean>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): S | undefined {
  for (let i: i32 = this.length - 1; i >= 0; i--) {
    if (i >= this.length) {
      continue;
    }
    const x = this[i];
    if (predicate(x, i, this)) {
      return x as S;
    }
  }
  return undefined;
}

Array.prototype.findLast = __arrayFindLast;

/** The index of the last element for which `predicate` is true (`-1`: none). */
Array.prototype.findLastIndex = function <T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): number {
  for (let i: i32 = this.length - 1; i >= 0; i--) {
    if (i >= this.length) {
      continue;
    }
    if (predicate(this[i], i, this)) {
      return i;
    }
  }
  return -1;
};

/** Whether `predicate` is true for some element. */
Array.prototype.some = function <T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): boolean {
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    if (predicate(this[i], i, this)) {
      return true;
    }
  }
  return false;
};

/** Whether `predicate` is true for every element. */
Array.prototype.every = function <T, R>(
  this: readonly T[],
  predicate: (value: T, index: number, array: readonly T[]) => R,
): boolean {
  const len = this.length;
  for (let i: i32 = 0; i < len && i < this.length; i++) {
    if (!predicate(this[i], i, this)) {
      return false;
    }
  }
  return true;
};

/**
 * How far the interpreter searches an array before it leaves the rest to the
 * runtime. A call costs about as much as looking at as many elements again, so
 * it has to have more than that to look at.
 */
const __SEARCHED_HERE: i32 = 24;

/** The first index of `value` from `from` on, or of `NaN` if `nan`, where many elements are left. */
function __arraySearch<T>(array: readonly T[], value: T, from: i32, nan: boolean): i32 {
  // (The runtime does not compare functions.)
  if (typeof value !== "function") {
    const at =
      typeof value === "number" ? __arrayFindNumber(array, value, from, nan) : __arrayFind(array, value, from, nan);
    if (at > -2) {
      return at;
    }
  }
  for (let i = from; i < array.length; i++) {
    const y = array[i];
    if (y === value || (nan && y !== y)) {
      return i;
    }
  }
  return -1;
}

/** The first index of `searchElement` from `fromIndex` (`-1`: none). */
Array.prototype.indexOf = function <T>(this: readonly T[], searchElement: T, fromIndex: number = 0): number {
  if (__interpreted()) {
    // (As `__arrayIndex`, without the call when an `i32` can have the index.)
    let i = i32(fromIndex);
    if (i !== fromIndex && !(fromIndex > -2147483648 && fromIndex < 2147483648)) {
      i = __arrayIndex(fromIndex, this.length);
    }
    if (i < 0) {
      i += this.length;
      if (i < 0) i = 0;
    }
    const end: i32 = this.length - i > 2 * __SEARCHED_HERE ? i + __SEARCHED_HERE : this.length;
    for (; i < end; i++) {
      if (this[i] === searchElement) {
        return i;
      }
    }
    return end === this.length ? -1 : __arraySearch(this, searchElement, i, false);
  }
  for (let i: i32 = __arrayIndex(fromIndex, this.length); i < this.length; i++) {
    if (this[i] === searchElement) {
      return i;
    }
  }
  return -1;
};

/** The last index of `searchElement` at or before `fromIndex` (`-1`: none). */
Array.prototype.lastIndexOf = function <T>(
  this: readonly T[],
  searchElement: T,
  fromIndex: number = Infinity,
): number {
  const n = fromIndex !== fromIndex ? 0 : Math.trunc(fromIndex);
  const k = n >= 0 ? Math.min(n, this.length - 1) : this.length + n;
  for (let i: i32 = k < 0 ? -1 : i32(k); i >= 0; i--) {
    if (this[i] === searchElement) {
      return i;
    }
  }
  return -1;
};

/** Whether `searchElement` occurs from `fromIndex` on (`NaN` is found). */
Array.prototype.includes = function <T>(
  this: readonly T[],
  searchElement: T,
  fromIndex: number = 0,
): boolean {
  if (__interpreted()) {
    // (As in `indexOf`.)
    let i = i32(fromIndex);
    if (i !== fromIndex && !(fromIndex > -2147483648 && fromIndex < 2147483648)) {
      i = __arrayIndex(fromIndex, this.length);
    }
    if (i < 0) {
      i += this.length;
      if (i < 0) i = 0;
    }
    const end: i32 = this.length - i > 2 * __SEARCHED_HERE ? i + __SEARCHED_HERE : this.length;
    for (; i < end; i++) {
      const y = this[i];
      if (y === searchElement || (y !== y && searchElement !== searchElement)) {
        return true;
      }
    }
    return end !== this.length && __arraySearch(this, searchElement, i, searchElement !== searchElement) >= 0;
  }
  for (let i: i32 = __arrayIndex(fromIndex, this.length); i < this.length; i++) {
    const y = this[i];
    if (y === searchElement || (y !== y && searchElement !== searchElement)) {
      return true;
    }
  }
  return false;
};

/** The elements' strings joined by `separator`. */
Array.prototype.join = function <T>(this: readonly T[], separator: string = ","): string {
  const joined = __arrayJoined(this, separator);
  if (typeof joined === "string") {
    return joined;
  }
  let out = "";
  for (let i: i32 = 0; i < this.length; i++) {
    if (i > 0) {
      out += separator;
    }
    const x = this[i];
    // (`null` and `undefined` are empty.)
    if (x !== null && x !== undefined) {
      out += x;
    }
  }
  return out;
};

/** The elements' strings joined by commas. */
Array.prototype.toString = function <T>(this: readonly T[]): string {
  return this.join(",");
};

/**
 * A new array: the elements, then each item's elements if it is an array,
 * or the item itself (decided by each item's static type: the rest
 * parameter is a tuple, expanded per position).
 */
Array.prototype.concat = function <T, U extends readonly unknown[] | []>(
  this: readonly T[],
  ...items: U
): T[] {
  const out = this.slice();
  const _ = { [P in keyof items]: __concatAdd(out, items[P]) };
  return out;
};

/** Appends `v` to `out`: its elements if it is an array, else itself. */
function __concatAdd<T, V>(out: T[], v: V): i32 {
  if (Array.isArray(v)) {
    if (!__arrayAppend(out, v, 0, v.length)) {
      for (const x of v) {
        out.push(x);
      }
    }
  } else {
    out.push(v);
  }
  return 0;
}

/** The elements from `start` to before `end` (negative: from the end). */
Array.prototype.slice = function <T>(this: readonly T[], start: number = 0, end: number = Infinity): T[] {
  const from = __arrayIndex(start, this.length);
  const to = __arrayIndex(end, this.length);
  const out: T[] = [];
  if (from < to && !__arrayAppend(out, this, from, to)) {
    for (let i: i32 = from; i < to; i++) {
      out.push(this[i]);
    }
  }
  return out;
};

/** Reverses the elements in place. */
Array.prototype.reverse = function <T>(this: T[]): T[] {
  let i: i32 = 0;
  let j: i32 = this.length - 1;
  while (i < j) {
    const t = this[i];
    this[i] = this[j];
    this[j] = t;
    i++;
    j--;
  }
  return this;
};

/** Stable merge sort of `a` in place by `compare`. */
function __arrayMergeSort<T>(a: T[], compare: (x: T, y: T) => number): T[] {
  const n = a.length;
  if (n < 2) {
    return a;
  }
  let src: T[] = [];
  let dst: T[] = [];
  if (!__arrayAppend(src, a, 0, n) || !__arrayAppend(dst, a, 0, n)) {
    src = a.slice(0, n);
    dst = a.slice(0, n);
  }
  for (let width: i32 = 1; width < n; width *= 2) {
    for (let lo: i32 = 0; lo < n; lo += 2 * width) {
      const mid = lo + width < n ? lo + width : n;
      const hi = lo + 2 * width < n ? lo + 2 * width : n;
      let i = lo;
      let j = mid;
      let k = lo;
      while (i < mid && j < hi) {
        if (compare(src[j], src[i]) < 0) {
          dst[k] = src[j];
          j++;
        } else {
          dst[k] = src[i];
          i++;
        }
        k++;
      }
      while (i < mid) {
        dst[k] = src[i];
        i++;
        k++;
      }
      while (j < hi) {
        dst[k] = src[j];
        j++;
        k++;
      }
    }
    const t = src;
    src = dst;
    dst = t;
  }
  for (let i: i32 = 0; i < n; i++) {
    a[i] = src[i];
  }
  return a;
}

/**
 * Sorts the elements in place (stable) by `compareFn`, or by their strings
 * as in JavaScript.
 */
function __arraySort<T>(this: T[], compareFn?: (a: T, b: T) => number): T[];
function __arraySort<T>(this: T[], ...compareFn: (((a: T, b: T) => number) | undefined)[]): T[] {
  for (const c of compareFn) {
    if (c !== undefined) {
      return __arrayMergeSort(this, c);
    }
  }
  if (this.length < 2) {
    return this;
  }
  if (typeof this[0] === "string") {
    return __arraySortText(this) ? this : __arrayMergeSort(this, __arrayTextLess);
  }
  return __arrayMergeSort(this, __arrayStringLess);
}

Array.prototype.sort = __arraySort;

/** Removes the first element (`undefined` when empty). */
Array.prototype.shift = function <T>(this: T[]): T | undefined {
  if (this.length === 0) {
    return undefined;
  }
  const first = this[0];
  if (!__arrayMove(this, 0, 1, this.length - 1)) {
    for (let i: i32 = 1; i < this.length; i++) {
      this[i - 1] = this[i];
    }
  }
  this.pop();
  return first;
};

/** Inserts `items` at the start; the new length. */
Array.prototype.unshift = function <T>(this: T[], ...items: T[]): number {
  const n = items.length;
  if (n === 0) {
    return this.length;
  }
  const old = this.length;
  for (let i: i32 = 0; i < n; i++) {
    this.push(items[0]);
  }
  if (!__arrayMove(this, n, 0, old)) {
    for (let i: i32 = old - 1; i >= 0; i--) {
      this[i + n] = this[i];
    }
  }
  for (let i: i32 = 0; i < n; i++) {
    this[i] = items[i];
  }
  return this.length;
};

/**
 * Removes `deleteCount` elements from `start` (all when absent) and
 * inserts `items` there; the removed elements.
 */
Array.prototype.splice = function <T>(
  this: T[],
  start: number,
  deleteCount: number = Infinity,
  ...items: T[]
): T[] {
  const len = this.length;
  const from = __arrayIndex(start, len);
  const d = deleteCount !== deleteCount || deleteCount < 0 ? 0 : deleteCount;
  const count: i32 = d < len - from ? i32(d) : len - from;
  const removed = this.slice(from, from + count);
  const n = items.length;
  if (n !== count) {
    // What follows goes to its new place.
    for (let i: i32 = count; i < n; i++) {
      this.push(items[0]);
    }
    const tail = len - from - count;
    if (!__arrayMove(this, from + n, from + count, tail)) {
      if (n < count) {
        for (let i: i32 = 0; i < tail; i++) {
          this[from + n + i] = this[from + count + i];
        }
      } else {
        for (let i: i32 = tail - 1; i >= 0; i--) {
          this[from + n + i] = this[from + count + i];
        }
      }
    }
    if (n < count) {
      this.length = len - count + n;
    }
  }
  for (let i: i32 = 0; i < n; i++) {
    this[from + i] = items[i];
  }
  return removed;
};

/** Sets the elements from `start` to before `end` to `value`. */
Array.prototype.fill = function <T>(
  this: T[],
  value: T,
  start: number = 0,
  end: number = Infinity,
): T[] {
  const from = __arrayIndex(start, this.length);
  const to = __arrayIndex(end, this.length);
  for (let i: i32 = from; i < to; i++) {
    this[i] = value;
  }
  return this;
};

/** The element at `index` (negative: from the end). */
Array.prototype.at = function <T>(this: readonly T[], index: number): T | undefined {
  const n = index !== index ? 0 : Math.trunc(index);
  const i = n < 0 ? n + this.length : n;
  if (i < 0 || i >= this.length) {
    return undefined;
  }
  return this[i32(i)];
};

/** The elements of the element arrays (one level). */
Array.prototype.flat = function <T>(this: readonly (readonly T[])[]): T[] {
  const out: T[] = [];
  for (const xs of this) {
    for (const x of xs) {
      out.push(x);
    }
  }
  return out;
};

/** The elements of the arrays `callbackfn` gives for each element. */
function __arrayFlatMap<T, U>(
  this: readonly T[],
  callbackfn: (value: T, index: number, array: readonly T[]) => readonly U[],
): U[];
function __arrayFlatMap<T, U>(
  this: readonly T[],
  callbackfn: (value: T, index: number, array: readonly T[]) => U | readonly U[],
): U[];
function __arrayFlatMap<T, U>(
  this: readonly T[],
  callbackfn: (value: T, index: number, array: readonly T[]) => U | readonly U[],
): U[] {
  const out: U[] = [];
  for (let i: i32 = 0; i < this.length; i++) {
    const got = callbackfn(this[i], i, this);
    if (Array.isArray(got)) {
      for (const x of got) {
        out.push(x as U);
      }
    } else {
      out.push(got as U);
    }
  }
  return out;
}

Array.prototype.flatMap = __arrayFlatMap;

/** Helpers the compiler calls (not methods of arrays). */
class __Array {
  /** `Array.prototype.includes` for the compiler's own calls. */
  static includes<T>(a: T[], x: T): boolean {
    return a.includes(x);
  }

  /** `[...out, ...more]` in `out`, with room for `room` elements after. */
  static append<T>(out: T[], more: readonly T[], room: number): void {
    if (room > 0) {
      __arrayReserve(out, out.length + more.length + room);
    }
    if (!__arrayAppend(out, more, 0, more.length)) {
      for (const x of more) {
        out.push(x);
      }
    }
  }

  /** `new Array<T>(n)` / `new Array<T>(n).fill(zero)`, every element `zero`. */
  static newFilled<T>(n: number, zero: T): T[] {
    if (!(n >= 0 && n <= 4294967295 && n === Math.trunc(n))) {
      throw new RangeError("Invalid array length");
    }
    const out: T[] = [];
    if (n > 0) {
      __arrayReserve(out, n);
      for (let i = 0; i < n; i++) {
        out.push(zero);
      }
    }
    return out;
  }

  /** `for (const k in arr)` index keys. */
  static keys<T>(a: T[]): string[] {
    const out: string[] = [];
    if (a.length > 0) {
      __arrayReserve(out, a.length);
      for (let i: i32 = 0; i < a.length; i++) {
        out.push("" + i);
      }
    }
    return out;
  }
}

/** What `Array.from` passes to its function: elements, or `undefined`. */
type __FromElem<S> = unknown extends S
  ? any
  : S extends Iterable<infer T>
    ? T
    : S extends ArrayLike<infer T>
      ? T
      : undefined;
/** The array part of `T` (`unknown` stays `unknown`). */
type __ArrayPart<T> = unknown extends T ? any : object extends T ? any : Extract<T, readonly unknown[]>;

/** `Array(...items)`, where `Array` is a value. */
function __builtin_Array(...items: any[]): any {
  if (items.length !== 1 || typeof items[0] !== "number") {
    return items;
  }
  const out: any[] = new Array(items[0]);
  return out;
}

/** `new Array(...items)`. */
function __newArray(...items: any[]): any {
  return __builtin_Array(...items);
}

/** `value instanceof Array`. */
function __instanceOfArray(value: any): boolean {
  return Array.isArray(value);
}

/** The static functions of `Array`. */
namespace Array {
  /** An array of the arguments. */
  export function of<T>(...items: T[]): T[] {
    return items;
  }

  /** Whether `x` is an array (narrows `x` to the array members of its type). */
  export function isArray<T>(x: T): x is __ArrayPart<T> {
    return __isArray(x);
  }

  /**
   * A new array of the elements of an iterable (array, string, `Map`,
   * `Set`, generator...), or of `length` values for an array-like
   * `{ length: n }`, each passed through `f` if given.
   */
  export function from<S, U = __FromElem<S>>(src: S, f?: (v: __FromElem<S>, i: number) => U): U[] {
    const out: U[] = [];
    if (__isIterableOf(src)) {
      let i = 0;
      if (__isType<any>(src)) {
        // (An `any` that is `{ length: n }`.)
        if (__isArrayLike(src)) {
          for (const x of __anyElems(src)) {
            out.push(f !== undefined ? f(x as __FromElem<S>, i) : (x as U));
            i++;
          }
          return out;
        }
      }
      for (const x of src) {
        out.push(f !== undefined ? f(x, i) : __sameType<U>(x));
        i++;
      }
    } else {
      const n = src.length;
      const of: any = src;
      // (Nearly always just `{ length: n }`.)
      const has = Object.keys(of).length > 1;
      for (let i = 0; i < n; i++) {
        const u = has ? (of[i] as __FromElem<S>) : __sameType<__FromElem<S>>(undefined);
        out.push(f !== undefined ? f(u, i) : __sameType<U>(u));
      }
    }
    return out;
  }
}

/** Whether `x` is an object with a length and no elements to iterate over. */
function __isArrayLike(x: any): boolean {
  if (typeof x !== "object" || x === null || __isArray(x)) return false;
  return !(Symbol.iterator in x) && typeof x.length === "number";
}

/**
 * What the method `name` of `Array.prototype` runs on when it is called on
 * `x`, perhaps no array: an array of the elements of one that is like an
 * array, so that the result is an array too. `changes`: the method writes to
 * `x`, which has to be what it changes.
 */
function __borrower(x: any, name: string, changes: boolean): any {
  if (x === undefined || x === null) {
    throw new TypeError(`Array.prototype.${name} called on null or undefined`);
  }
  if (Array.isArray(x) || changes) return x;
  // (It is one element of the result.)
  if (name === "concat") return [x];
  const out: any[] = [];
  const length = Number(x.length);
  for (let i = 0; i < length; i++) out.push(x[i]);
  return out;
}

/** Whether the type of `x` is iterable (decided at compile time). */
function __isIterableOf<S>(x: S): x is Extract<S, Iterable<unknown>> {
  return __isIterable(x);
}

/**
 * An array that is only read: the same as `readonly T[]`.
 *
 * @example
 * ```ts
 * function first(xs: ReadonlyArray<number>): number | undefined {
 *   return xs[0];
 * }
 * console.log(first([4, 5])); // 4
 * ```
 */
type ReadonlyArray<T> = readonly T[];

/** An array, a string, or an object with a `length` and elements like one. */
interface ArrayLike<T> {
  readonly length: number;
  readonly [i: number]: T;
}

/** Argument `i` of a call given the elements of `args`. */
function __argumentAt(args: readonly any[], i: i32): any {
  return i >= 0 && i < args.length ? args[i] : undefined;
}

// An array stored in another way than the type it is used as says (`ViewFns`
// in the compiler): a `number[]` used as an `unknown[]`.

function __viewGet(array: any, i: i32): any {
  return array[i];
}

function __viewSet(array: any, i: i32, value: any): void {
  array[i] = value;
}

function __viewPush(array: any, value: any): void {
  array.push(value);
}

function __viewPop(array: any): any {
  return array.pop();
}

function __viewBoxed(array: any): any {
  const boxed: any[] = [];
  for (const x of array) {
    boxed.push(x);
  }
  return boxed;
}
