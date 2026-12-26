// Custom type predicates, assertion functions, `in` narrowing, and conditional `infer`.

// 1. Custom type predicates (function, arrow, generic, static method, `this is`).
function isStr(x: string | number): x is string {
  return typeof x === "string";
}

const isNum = (x: string | number): x is number => typeof x === "number";

function isDefined<T>(x: T | null | undefined): x is T {
  return x !== null && x !== undefined;
}

class Cat {
  lives: number;
  constructor(lives: number) {
    this.lives = lives;
  }
  meow(): string {
    return "meow:" + this.lives;
  }
}

class Dog {
  breed: string;
  constructor(breed: string) {
    this.breed = breed;
  }
  bark(): string {
    return "bark:" + this.breed;
  }
  static isDog(x: Cat | Dog): x is Dog {
    return x instanceof Dog;
  }
}

function describeVal(x: string | number): string {
  if (isStr(x)) {
    return "str:" + x.toUpperCase();
  } else {
    return "num:" + (x + 1);
  }
}

function describeVal2(x: string | number): string {
  if (isNum(x)) {
    return "n=" + (x * 2);
  }
  return "s=" + x.length;
}

function unwrapOrZero(x: number | null | undefined): number {
  if (isDefined(x)) {
    return x + 10;
  }
  return 0;
}

function describePetStatic(p: Cat | Dog): string {
  if (Dog.isDog(p)) {
    return p.bark();
  }
  return p.meow();
}

console.log(describeVal("hi"), describeVal(41));
console.log(describeVal2(21), describeVal2("abcd"));
console.log(unwrapOrZero(5), unwrapOrZero(null), unwrapOrZero(undefined));
console.log(describePetStatic(new Cat(9)), describePetStatic(new Dog("husky")));

// 2. Assertion functions (`asserts x is T` and `asserts cond`).
function assertStr(x: string | number): asserts x is string {
  if (typeof x !== "string") {
    throw new Error("expected string");
  }
}

function assert(cond: boolean, msg: string): asserts cond {
  if (!cond) {
    throw new Error(msg);
  }
}

function useAsserts(a: string | number, b: number | null): string {
  assertStr(a);
  assert(b !== null, "b was null");
  return a.toUpperCase() + ":" + (b + 1);
}

console.log(useAsserts("ok", 99));
try {
  assert(false, "failed-assert");
} catch (e) {
  console.log((e as Error).message);
}

// 3. `in` operator narrowing on unions of classes and object types.
interface Circle {
  radius: number;
}
interface Square {
  side: number;
}

function areaOf(s: Circle | Square): number {
  if ("radius" in s) {
    return s.radius * s.radius * 3;
  } else {
    return s.side * s.side;
  }
}

function speakPet(p: Cat | Dog): string {
  if ("bark" in p) {
    return p.bark();
  }
  return p.meow();
}

function negatedIn(s: Circle | Square): number {
  if (!("side" in s)) {
    return s.radius;
  }
  return s.side;
}

console.log(areaOf({ radius: 2 }), areaOf({ side: 5 }));
console.log(speakPet(new Cat(7)), speakPet(new Dog("corgi")));
console.log(negatedIn({ radius: 4 }), negatedIn({ side: 6 }));

// 4. Conditional type `infer`.
type UnwrapArray<T> = T extends (infer U)[] ? U : T;
type AwaitedVal<T> = T extends Promise<infer V> ? V : T;
type MyReturn<T> = T extends (...args: never[]) => infer R ? R : never;
type First<T> = T extends [infer H, ...unknown[]] ? H : never;
type Tail<T> = T extends [unknown, ...infer R] ? R : never;
type PropVal<T> = T extends { value: infer V } ? V : never;
type OnlyStrElem<T> = T extends (infer S extends string)[] ? S : number;

class Box<T> {
  v: T;
  constructor(v: T) {
    this.v = v;
  }
}
type BoxInner<T> = T extends Box<infer V> ? V : never;

const u1: UnwrapArray<number[]> = 123;
const u2: UnwrapArray<string> = "plain";
const u3: UnwrapArray<number[] | string[]> = "dist";
const aw: AwaitedVal<Promise<number>> = 77;
const mr: MyReturn<(a: string) => boolean> = true;
const f1: First<[string, number, boolean]> = "head";
const t1: Tail<[string, number, boolean]> = [42, false];
const pv: PropVal<{ value: string; id: number }> = "prop";
const bi: BoxInner<Box<number>> = 88;
const os1: OnlyStrElem<string[]> = "yes";
const os2: OnlyStrElem<boolean[]> = 0;

console.log(u1, u2, u3, aw, mr, f1, t1[0], t1[1], pv, bi, os1, os2);
