// Whether the objects a loop uses are there is found out before it: a missing
// one is noticed in the round that uses it, and after what comes before that.
class A {
  a = 1;
  m(k: number): number {
    return k + this.a;
  }
}

class Grid {
  w = 3;
  d = [1, 2, 3, 4, 5, 6, 7, 8, 9];
  at(i: number, j: number): number {
    return this.d[i * this.w + j];
  }
}

function attempt(f: () => unknown): void {
  try {
    console.log(f());
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}

function counted(x: A | undefined, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += x!.m(i);
  return t;
}
attempt(() => counted(new A(), 4));
attempt(() => counted(undefined, 0));
attempt(() => counted(undefined, 4));

function fixed(x: A | undefined, y: A | undefined): number {
  let t = 0;
  for (let i = 0; i < 3; i++) t += x!.a + y!.m(i);
  return t;
}
attempt(() => fixed(new A(), new A()));
attempt(() => fixed(new A(), undefined));
attempt(() => fixed(undefined, undefined));

function nested(g: Grid | undefined, n: number, m: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) for (let j = 0; j < m; j++) t += g!.at(i, j);
  return t;
}
attempt(() => nested(new Grid(), 3, 3));
attempt(() => nested(undefined, 3, 0));
attempt(() => nested(undefined, 0, 3));
attempt(() => nested(undefined, 1, 1));

function square(g: Grid | undefined): number {
  let t = 0;
  for (let i = 0; i < 3; i++) for (let j = 0; j < 3; j++) t += g!.at(i, j);
  return t;
}
attempt(() => square(new Grid()));
attempt(() => square(undefined));

// What the handler sees was assigned in that round.
function caught(x: A | undefined, n: number): string {
  let last = -1;
  let t = 0;
  try {
    for (let i = 5; i < n; i++) {
      last = i;
      t += x!.a;
    }
  } catch (e) {
    return "caught " + last + " " + t;
  }
  return "done " + last + " " + t;
}
console.log(caught(new A(), 8), caught(undefined, 8), caught(undefined, 2));

// Written before the check.
const seen = new A();
function written(x: A | undefined, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    seen.a = i + 10;
    t += x!.m(i);
  }
  return t;
}
attempt(() => written(undefined, 2));
console.log(seen.a);

// Assigned in the loop, and a loop with other ways on.
function walk(first: { v: number; next?: any } | undefined, n: number): number {
  let t = 0;
  let at = first;
  let i = 0;
  while (i < n) {
    i++;
    if (i % 3 === 0) continue;
    t += at!.v;
    at = at!.next;
  }
  return t;
}
attempt(() => walk({ v: 1, next: { v: 2 } }, 2));
attempt(() => walk({ v: 1, next: { v: 2 } }, 5));

function doWhile(x: A | undefined, n: number): number {
  let t = 0;
  let i = 0;
  do t += x!.m(i);
  while (++i < n);
  return t;
}
attempt(() => doWhile(new A(), 0));
attempt(() => doWhile(undefined, 0));

// Down, by two, to a bound that is part of the range.
function ways(x: A | undefined, n: number): number {
  let t = 0;
  for (let i = n; i > 0; i--) t += x!.m(i);
  for (let i = 0; i <= n; i += 2) t += x!.m(i);
  for (let i = 1; i <= n; i++) t += x!.m(i);
  return t;
}
attempt(() => ways(new A(), 5));
attempt(() => ways(undefined, -1));

// An object read from another, each missing or there.
class Holder {
  x: A | undefined = new A();
  only: A;
  constructor() {
    this.only = new A();
  }
}
function chain(h: Holder | undefined, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += h!.x!.a + h!.only.m(i);
  return t;
}
function chainOfThree(h: Holder | undefined): number {
  let t = 0;
  for (let i = 0; i < 3; i++) t += h!.x!.a + h!.only.m(i);
  return t;
}
const empty = new Holder();
empty.x = undefined;
for (const f of [(h?: Holder) => chain(h, 3), (h?: Holder) => chain(h, 0), chainOfThree]) {
  attempt(() => f(new Holder()));
  attempt(() => f(empty));
  attempt(() => f(undefined));
}

function indexed(b: number[] | undefined, g: { at: number }, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += b![g.at];
  return t;
}
attempt(() => indexed([1, 2], { at: 1 }, 3));
attempt(() => indexed(undefined, { at: 1 }, 3));

// What the test of the loop assigns.
function test(x: A | undefined): number {
  let last = -1;
  let t = 0;
  try {
    for (let i = 0; (last = i + 5), i < 3; i++) t += x!.a;
  } catch {
    return last;
  }
  return t;
}
console.log(test(new A()), test(undefined));

// An object assigned right before the loop.
function assigned(o: A | undefined, b: A | undefined, p: A, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += o!.a;
  o = b;
  for (let i = 0; i < n; i++) {
    p.a = i;
    o!.a = i;
  }
  return t;
}
attempt(() => assigned(new A(), new A(), new A(), 3));
attempt(() => assigned(new A(), undefined, new A(), 3));

// What one run of the inner loop leaves for the next, with another object.
function left(os: (A | undefined)[], n: number): number {
  let t = 0;
  for (let r = 0; r < 2; r++) {
    const o = os[r];
    for (let j = 0; j < n; j++) {
      if (r === 0) {
        var x: number | undefined = j + 1;
      }
      t += x ?? 0;
      if (r === 0) t += o!.a;
    }
  }
  return t;
}
attempt(() => left([new A(), undefined], 2));
