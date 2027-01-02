// A field read behind a test of the object's type stays behind it when the
// rest of its loop's invariant reads move out: in an object of another type
// the bytes there are something else.

class Inner {
  v = 1;
  w = { z: 4 };
}
class A {
  b = new Inner();
  w = 2;
}
class B {
  n = 1.5;
  m = 2.5;
}

function byClass(x: A | B, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x instanceof A) t += x.b.v;
  return t;
}
console.log("class", byClass(new A(), 3), byClass(new B(), 3));

function numberField(x: A | B, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x instanceof A) t += x.w;
  return t;
}
console.log("number field", numberField(new A(), 3), numberField(new B(), 3));

interface P {
  k: "p";
  b: { v: number };
}
interface Q {
  k: "q";
  b: number;
}
function byKind(x: P | Q, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x.k === "p") t += x.b.v;
  return t;
}
console.log("kind", byKind({ k: "p", b: { v: 2 } }, 3), byKind({ k: "q", b: 1.5 }, 3));

const text = "abcdefghijklmnopqrstuvwxyz";
function notString(x: A | string, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (typeof x !== "string") t += x.b.v;
  return t;
}
console.log("not a string", notString(new A(), 3), notString(text, 3));

function notArray(x: A | number[], n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x instanceof A) t += x.b.v;
  return t;
}
console.log("not an array", notArray(new A(), 3), notArray([1.5, 2.5, 3.5], 3));

function ofUnknown(x: unknown, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x instanceof A) t += x.b.v;
  return t;
}
for (const x of [new A(), new B(), 5, "s", true, undefined, null]) console.log("unknown", ofUnknown(x, 3));

// Classes told apart by a field, a switch, and a number.
class K1 {
  k: "a" = "a";
  id = 1;
  b = new Inner();
}
class K2 {
  k: "b" = "b";
  id = 2;
  b = 1.5;
}
function bySwitch(x: K1 | K2, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    switch (x.k) {
      case "a":
        t += x.b.v + x.b.w.z;
        break;
      case "b":
        t += x.b;
    }
    t += x.id;
  }
  return t;
}
console.log("switch", bySwitch(new K1(), 3), bySwitch(new K2(), 3));

interface N1 {
  k: 1;
  b: { v: number };
}
interface N2 {
  k: 2;
  b: number;
}
function byNumber(x: N1 | N2, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += x.k === 1 ? x.b.v : x.b;
  return t;
}
console.log("number", byNumber({ k: 1, b: { v: 2 } }, 3), byNumber({ k: 2, b: 1.5 }, 3));

interface Ok {
  ok: true;
  b: { v: number };
}
interface Bad {
  ok: false;
  b: number;
}
function byBoolean(x: Ok | Bad, n: number): number {
  let t = 0;
  while (n-- > 0) {
    if (!x.ok) continue;
    t += x.b.v;
  }
  return t;
}
console.log("boolean", byBoolean({ ok: true, b: { v: 2 } }, 3), byBoolean({ ok: false, b: 1.5 }, 3));

// The fields taken from the object one by one.
function taken(x: P | Q, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const { k, b } = x;
    if (k === "p") t += b.v;
  }
  return t;
}
console.log("taken", taken({ k: "p", b: { v: 2 } }, 3), taken({ k: "q", b: 1.5 }, 3));

function takenBefore(x: P | Q, n: number): number {
  const { k, b } = x;
  let t = 0;
  for (let i = 0; i < n; i++) if (k === "p") t += b.v;
  return t;
}
console.log("taken before", takenBefore({ k: "p", b: { v: 2 } }, 3), takenBefore({ k: "q", b: 1.5 }, 3));

function testedBefore(x: A | B, n: number): number {
  const isA = x instanceof A;
  let t = 0;
  for (let i = 0; i < n; i++) if (isA) t += x.b.v;
  return t;
}
console.log("tested before", testedBefore(new A(), 3), testedBefore(new B(), 3));

// A field of the object is what is tested.
class Holder {
  p: A | B;
  on = true;
  constructor(p: A | B) {
    this.p = p;
  }
  sum(n: number): number {
    let t = 0;
    for (let i = 0; i < n; i++) if (this.on && this.p instanceof A) t += this.p.b.v;
    return t;
  }
}
console.log("field", new Holder(new A()).sum(3), new Holder(new B()).sum(3));

// Two reads of it, which both move out of the loop.
class Plain {
  p: A | B;
  constructor(p: A | B) {
    this.p = p;
  }
  sum(n: number): number {
    let t = 0;
    for (let i = 0; i < n; i++) if (this.p instanceof A) t += this.p.b.v;
    return t;
  }
  square(n: number): number {
    let t = 0;
    for (let i = 0; i < n; i++) for (let j = 0; j < n; j++) if (this.p instanceof A) t += this.p.b.v;
    return t;
  }
}
console.log("field twice", new Plain(new A()).sum(3), new Plain(new B()).sum(3));
console.log("field twice", new Plain(new A()).square(3), new Plain(new B()).square(3));

let shared: A | B = new A();
let tagged: K1 | K2 = new K1();
function ofShared(n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (shared instanceof A) t += shared.b.v;
  return t;
}
function ofTagged(out: K1, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    out.k = "a";
    for (let j = 0; j < n; j++) if (tagged.k === "a") t += tagged.b.v;
  }
  return t;
}
console.log("variable", ofShared(3), ofTagged(new K1(), 3));
shared = new B();
tagged = new K2();
console.log("variable", ofShared(3), ofTagged(new K1(), 3));

// A kind read past a missing object.
function optional(x: P | Q | undefined, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x?.k === "p") t += x.b.v;
  return t;
}
console.log("optional", optional({ k: "p", b: { v: 2 } }, 3), optional({ k: "q", b: 1.5 }, 3), optional(undefined, 3));

// Two loops, and a test that leaves the round or ends it.
function nested(x: A | B, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    for (let j = 0; j < n; j++) {
      if (!(x instanceof A)) break;
      t += x.b.v;
    }
  }
  return t;
}
console.log("nested", nested(new A(), 3), nested(new B(), 3));

function both(x: A | B, y: A | B, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    if (x instanceof A) {
      t += x.w;
      if (y instanceof A) t += y.b.v;
    } else {
      t += x.m;
    }
    t += i;
  }
  return t;
}
console.log("both", both(new A(), new A(), 3), both(new A(), new B(), 3), both(new B(), new A(), 3));

// A subclass's field, and a guard in a function that is inlined.
class Base {
  n = 1.5;
}
class Derived extends Base {
  b = new Inner();
}
class Other extends Base {
  f = 1e300;
}
function bySubclass(x: Base, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) {
    t += x.n;
    if (x instanceof Derived) t += x.b.v;
  }
  return t;
}
console.log("subclass", bySubclass(new Derived(), 2), bySubclass(new Base(), 2), bySubclass(new Other(), 2));

function isA(x: A | B): x is A {
  return x instanceof A;
}
function inner(x: A): number {
  return x.b.v;
}
function inlined(x: A | B, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (isA(x)) t += inner(x);
  return t;
}
console.log("inlined", inlined(new A(), 3), inlined(new B(), 3));

// The elements of an array behind a test of what it is.
function elements(x: number[] | A, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (Array.isArray(x)) t += x[i];
  return t;
}
console.log("elements", elements([1.5, 2.5, 3.5], 3), elements(new A(), 3));

// What stays valid: a field of `this` behind a test of another, a missing
// object.
class State {
  on = true;
  mode = "a";
  step = 2;
  inner = new Inner();
  maybe: Inner | undefined;
  sum(n: number): number {
    let t = 0;
    for (let i = 0; i < n; i++) {
      if (this.on) t += this.step;
      if (this.mode === "a") t += this.inner.v;
      if (this.maybe) t += this.maybe.v;
    }
    return t;
  }
}
const state = new State();
console.log("state", state.sum(3));
state.maybe = new Inner();
console.log("state", state.sum(3));

function missing(x: A | undefined, n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) if (x !== undefined) t += x.b.v;
  return t;
}
console.log("missing", missing(new A(), 3), missing(undefined, 3));
