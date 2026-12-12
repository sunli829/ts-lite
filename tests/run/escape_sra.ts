// Escape analysis & scalar replacement correctness tests (including tricky
// loop-carried aliasing, conditional updates, nested objects, interface
// devirtualization, inlined closure boxes, and union boxed primitives).

interface Shape {
  area(): number;
}

class Rect implements Shape {
  w: number;
  h: number;
  constructor(w: number, h: number) {
    this.w = w;
    this.h = h;
  }
  area(): number {
    return this.w * this.h;
  }
}

class Tri implements Shape {
  b: number;
  h: number;
  constructor(b: number, h: number) {
    this.b = b;
    this.h = h;
  }
  area(): number {
    return (this.b * this.h) / 2;
  }
}

function makeRect(w: number, h: number): Shape {
  return new Rect(w, h);
}

// 1. Non-escaping objects, tuples, nested objects, and devirtualized factory.
function sumShapes(n: number): number {
  let total = 0;
  for (let i = 1; i <= n; i++) {
    const r = new Rect(i, i + 1);
    const pair: [number, number] = [r.w, r.h];
    const box = { inner: new Rect(pair[0], 2), extra: pair[1] };
    const s = makeRect(box.inner.w, box.extra);
    if (r instanceof Rect && !(r instanceof Tri)) {
      total += s.area() + box.inner.h;
    }
  }
  return total;
}
console.log(sumShapes(5));
console.log(new Tri(4, 3).area());

// 2. Loop-carried previous instance MUST NOT be conflated with current.
function prevAndCur(n: number): number {
  let prev: Rect | null = null;
  let sum = 0;
  for (let i = 1; i <= n; i++) {
    const cur = new Rect(i, i * 10);
    if (prev !== null) {
      sum += prev.w * 100 + prev.h + cur.w;
    }
    prev = cur;
  }
  return sum;
}
console.log(prevAndCur(5));

// 3. Conditional re-allocation inside loop (only 1 live instance at a time).
function conditionalRealloc(n: number): number {
  let p = new Rect(0, 0);
  let sum = 0;
  for (let i = 1; i <= n; i++) {
    if (i % 2 === 1) {
      p = new Rect(i, i * 2);
    }
    sum += p.w + p.h;
  }
  return sum;
}
console.log(conditionalRealloc(6));

// 4. Inlined closure capturing mutable variable (NewClosure + BoxNew -> scalar).
function closureSum(xs: number[]): number {
  let acc = 0;
  xs.forEach((x) => {
    acc += x * 2;
  });
  return acc;
}
console.log(closureSum([1, 2, 3, 4, 5]));

// 5. Non-escaping boxed primitive union.
function unionBox(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    const v: number | null = i;
    if (v !== null) {
      sum += v;
    }
    const z: number | null = 0;
    if (z) {
      sum += 1000;
    }
  }
  return sum;
}
console.log(unionBox(6));

// 6. Exception handler reading object allocated in try block.
function tryCatchEscape(flag: boolean): number {
  let p = new Rect(7, 8);
  try {
    p = new Rect(10, 20);
    if (flag) {
      throw new Error("boom");
    }
    p.w = 99;
  } catch (_e) {
    return p.w + p.h;
  }
  return p.w + p.h;
}
console.log(tryCatchEscape(true), tryCatchEscape(false));
