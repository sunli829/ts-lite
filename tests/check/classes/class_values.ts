abstract class Base {
  abstract run(): void;
}
class Concrete {
  static readonly tag = "c";
  constructor(public x: number) {}
}
class Box<T> {
  constructor(public v: T) {}
}

// Abstract class cannot be assigned to a concrete constructor type or `new`-ed.
const bad1: new () => Base = Base;
function bad2(C: typeof Base): Base {
  return new C();
}
function bad3(C: abstract new () => Base): Base {
  return new C();
}

// Readonly static via class value cannot be assigned.
function bad4(C: typeof Concrete): void {
  C.tag = "x";
}

// Wrong argument type to `new` on class value.
const Ctor = Concrete;
const bad5 = new Ctor("not a number");

// Non-constructible value in `new` and `instanceof`.
const notCtor = 42;
const bad6 = new notCtor();
const c = new Concrete(1);
const bad7 = c instanceof notCtor;

// Generic class template as value / `typeof`.
const bad8 = Box;
type Bad9 = typeof Box;
