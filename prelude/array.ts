// Array methods (standard library S3). The checker turns `xs.f(args)` into
// `__array_f(xs, args)`; the functions are generic (monomorphized), and
// calls of callbacks that are known closures are inlined.

/** A relative index (negative: from the end), clamped to `0..=len`. */
function __arrayIndex(x: number, len: i32): i32 {
  if (x !== x) {
    return 0;
  }
  if (x < 0) {
    x = x + len;
    return x < 0 ? 0 : i32(x);
  }
  return x > len ? len : i32(x);
}

function __array_forEach<T>(a: T[], f: (x: T, i: number, a: T[]) => void): void {
  for (let i: i32 = 0; i < a.length; i++) {
    f(a[i], i, a);
  }
}

function __array_map<T, U>(a: T[], f: (x: T, i: number, a: T[]) => U): U[] {
  const out: U[] = [];
  for (let i: i32 = 0; i < a.length; i++) {
    out.push(f(a[i], i, a));
  }
  return out;
}

function __array_filter<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): T[] {
  const out: T[] = [];
  for (let i: i32 = 0; i < a.length; i++) {
    if (f(a[i], i, a)) {
      out.push(a[i]);
    }
  }
  return out;
}

function __array_reduce<T, U>(a: T[], f: (acc: U, x: T, i: number, a: T[]) => U, init: U): U {
  let acc = init;
  for (let i: i32 = 0; i < a.length; i++) {
    acc = f(acc, a[i], i, a);
  }
  return acc;
}

function __array_reduce1<T>(a: T[], f: (acc: T, x: T, i: number, a: T[]) => T): T {
  if (a.length === 0) {
    throw new TypeError("Reduce of empty array with no initial value");
  }
  let acc = a[0];
  for (let i: i32 = 1; i < a.length; i++) {
    acc = f(acc, a[i], i, a);
  }
  return acc;
}

function __array_reduceRight<T, U>(
  a: T[],
  f: (acc: U, x: T, i: number, a: T[]) => U,
  init: U,
): U {
  let acc = init;
  for (let i: i32 = a.length - 1; i >= 0; i--) {
    acc = f(acc, a[i], i, a);
  }
  return acc;
}

function __array_reduceRight1<T>(a: T[], f: (acc: T, x: T, i: number, a: T[]) => T): T {
  if (a.length === 0) {
    throw new TypeError("Reduce of empty array with no initial value");
  }
  let acc = a[a.length - 1];
  for (let i: i32 = a.length - 2; i >= 0; i--) {
    acc = f(acc, a[i], i, a);
  }
  return acc;
}

function __array_find<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): T | undefined {
  for (let i: i32 = 0; i < a.length; i++) {
    if (f(a[i], i, a)) {
      return a[i];
    }
  }
  return undefined;
}

function __array_findIndex<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): number {
  for (let i: i32 = 0; i < a.length; i++) {
    if (f(a[i], i, a)) {
      return i;
    }
  }
  return -1;
}

function __array_findLast<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): T | undefined {
  for (let i: i32 = a.length - 1; i >= 0; i--) {
    if (f(a[i], i, a)) {
      return a[i];
    }
  }
  return undefined;
}

function __array_findLastIndex<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): number {
  for (let i: i32 = a.length - 1; i >= 0; i--) {
    if (f(a[i], i, a)) {
      return i;
    }
  }
  return -1;
}

function __array_some<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): boolean {
  for (let i: i32 = 0; i < a.length; i++) {
    if (f(a[i], i, a)) {
      return true;
    }
  }
  return false;
}

function __array_every<T>(a: T[], f: (x: T, i: number, a: T[]) => boolean): boolean {
  for (let i: i32 = 0; i < a.length; i++) {
    if (!f(a[i], i, a)) {
      return false;
    }
  }
  return true;
}

function __array_indexOf<T>(a: T[], x: T, from?: number): number {
  for (let i: i32 = __arrayIndex(from ?? 0, a.length); i < a.length; i++) {
    if (a[i] === x) {
      return i;
    }
  }
  return -1;
}

function __array_lastIndexOf<T>(a: T[], x: T, from?: number): number {
  let start: i32 = a.length - 1;
  if (from !== undefined) {
    start = from < 0 ? i32(from) + a.length : from >= a.length ? a.length - 1 : i32(from);
  }
  for (let i: i32 = start; i >= 0; i--) {
    if (a[i] === x) {
      return i;
    }
  }
  return -1;
}

/** SameValueZero: `NaN` is found. */
function __array_includes<T>(a: T[], x: T, from?: number): boolean {
  for (let i: i32 = __arrayIndex(from ?? 0, a.length); i < a.length; i++) {
    const y = a[i];
    if (y === x || (y !== y && x !== x)) {
      return true;
    }
  }
  return false;
}

function __array_join<T>(a: T[], sep?: string): string {
  const s = sep ?? ",";
  let out = "";
  for (let i: i32 = 0; i < a.length; i++) {
    if (i > 0) {
      out += s;
    }
    out += a[i];
  }
  return out;
}

function __array_toString<T>(a: T[]): string {
  return __array_join(a, ",");
}

function __array_slice<T>(a: T[], start?: number, end?: number): T[] {
  const from = __arrayIndex(start ?? 0, a.length);
  const to = end === undefined ? a.length : __arrayIndex(end, a.length);
  const out: T[] = [];
  for (let i: i32 = from; i < to; i++) {
    out.push(a[i]);
  }
  return out;
}

function __array_concat<T>(a: T[], ...others: T[][]): T[] {
  const out: T[] = [];
  for (const x of a) {
    out.push(x);
  }
  for (const o of others) {
    for (const x of o) {
      out.push(x);
    }
  }
  return out;
}

function __array_reverse<T>(a: T[]): T[] {
  let i: i32 = 0;
  let j: i32 = a.length - 1;
  while (i < j) {
    const t = a[i];
    a[i] = a[j];
    a[j] = t;
    i++;
    j--;
  }
  return a;
}

function __arrayStringLess<T>(x: T, y: T): number {
  const a = "" + x;
  const b = "" + y;
  return a < b ? -1 : a > b ? 1 : 0;
}

/** `sort()`: by the elements' strings, as in JavaScript. */
function __array_sort0<T>(a: T[]): T[] {
  return __array_sort(a, __arrayStringLess);
}

/** Stable merge sort, in place. */
function __array_sort<T>(a: T[], c: (x: T, y: T) => number): T[] {
  const n = a.length;
  if (n < 2) {
    return a;
  }
  let src: T[] = __array_slice(a, 0, n);
  let dst: T[] = __array_slice(a, 0, n);
  for (let width: i32 = 1; width < n; width *= 2) {
    for (let lo: i32 = 0; lo < n; lo += 2 * width) {
      const mid = lo + width < n ? lo + width : n;
      const hi = lo + 2 * width < n ? lo + 2 * width : n;
      let i = lo;
      let j = mid;
      let k = lo;
      while (i < mid && j < hi) {
        if (c(src[j], src[i]) < 0) {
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

/** Removes the first element (`undefined` when empty). */
function __array_shift<T>(a: T[]): T | undefined {
  if (a.length === 0) {
    return undefined;
  }
  const first = a[0];
  for (let i: i32 = 1; i < a.length; i++) {
    a[i - 1] = a[i];
  }
  a.pop();
  return first;
}

function __array_unshift<T>(a: T[], ...items: T[]): number {
  const n = items.length;
  if (n === 0) {
    return a.length;
  }
  const old = a.length;
  for (let i: i32 = 0; i < n; i++) {
    a.push(items[0]);
  }
  for (let i: i32 = old - 1; i >= 0; i--) {
    a[i + n] = a[i];
  }
  for (let i: i32 = 0; i < n; i++) {
    a[i] = items[i];
  }
  return a.length;
}

function __array_splice<T>(a: T[], start: number, deleteCount?: number, ...items: T[]): T[] {
  const len = a.length;
  const from = __arrayIndex(start, len);
  let count: i32 = len - from;
  if (deleteCount !== undefined) {
    const d = deleteCount !== deleteCount || deleteCount < 0 ? 0 : deleteCount;
    count = d < count ? i32(d) : count;
  }
  const removed: T[] = [];
  for (let i: i32 = 0; i < count; i++) {
    removed.push(a[from + i]);
  }
  // The elements after the removed ones, then the new layout.
  const tail: T[] = [];
  for (let i: i32 = from + count; i < len; i++) {
    tail.push(a[i]);
  }
  while (a.length > from) {
    a.pop();
  }
  for (const x of items) {
    a.push(x);
  }
  for (const x of tail) {
    a.push(x);
  }
  return removed;
}

function __array_fill<T>(a: T[], value: T, start?: number, end?: number): T[] {
  const from = __arrayIndex(start ?? 0, a.length);
  const to = end === undefined ? a.length : __arrayIndex(end, a.length);
  for (let i: i32 = from; i < to; i++) {
    a[i] = value;
  }
  return a;
}

function __array_at<T>(a: T[], index: number): T | undefined {
  const i = index < 0 ? index + a.length : index;
  if (i !== i || i < 0 || i >= a.length) {
    return undefined;
  }
  return a[i32(i)];
}

function __array_flat<T>(a: T[][]): T[] {
  const out: T[] = [];
  for (const xs of a) {
    for (const x of xs) {
      out.push(x);
    }
  }
  return out;
}

function __array_flatMap<T, U>(a: T[], f: (x: T, i: number, a: T[]) => U[]): U[] {
  const out: U[] = [];
  for (let i: i32 = 0; i < a.length; i++) {
    for (const x of f(a[i], i, a)) {
      out.push(x);
    }
  }
  return out;
}

/** `new Array<T>(n)`, every element `zero` (ts-lite has no holes). */
function __array_new<T>(n: number, zero: T): T[] {
  if (!(n >= 0 && n <= 4294967295 && n === Math.trunc(n))) {
    throw new RangeError("Invalid array length");
  }
  const out: T[] = [];
  for (let i = 0; i < n; i++) {
    out.push(zero);
  }
  return out;
}

/** `Array.from({ length: n }, f)`. */
function __array_fromLength<T>(n: number, f: (v: undefined, i: number) => T): T[] {
  const len = n > 0 ? Math.min(Math.floor(n), 4294967295) : 0;
  const out: T[] = [];
  for (let i = 0; i < len; i++) {
    out.push(f(undefined, i));
  }
  return out;
}
