// Type-level features: unique symbol, template literal types, `this is T`
// predicates, `<T>x` assertions, intersections and mapped type modifiers.

// unique symbol as a computed property key.
const tagKey: unique symbol = Symbol("tag");
const tagged = { [tagKey]: 42, name: "t" };
print(tagged[tagKey] + " " + tagged.name + " " + typeof tagKey);

// Template literal types (erased to `string` at run time).
type EventName = `on${"Click" | "Key"}`;
const ev: EventName = "onClick";
function idOf(x: `id-${number}`): string {
  return x.slice(3);
}
print(ev + " " + idOf("id-7"));

// `this is T` predicates on methods.
class Shape {
  isCircle(): this is Circle {
    return this instanceof Circle;
  }
}
class Circle extends Shape {
  r = 2;
}
class Box extends Shape {
  w = 3;
}
const shapes: Shape[] = [new Circle(), new Box()];
for (const s of shapes) {
  if (s.isCircle()) print("circle r=" + s.r);
  else print("not a circle");
}

// `<T>x` assertions behave like `as`.
const hello = "hello";
const len = (<string>hello).length;
const n = <number>7;
print(len + " " + n);

// Both shapes: an interface extending both (intersections are not
// supported, design doc 11.14).
interface Named {
  name: string;
}
interface Aged {
  age: number;
}
interface Person extends Named, Aged {}
function describe(p: Person): string {
  return p.name + ":" + p.age;
}
const who: Person = { name: "ann", age: 30 };
print(describe(who) + " " + describe({ name: "bob", age: 4 }));

// Mapped type modifiers.
type Mutable<T> = { -readonly [K in keyof T]: T[K] };
type Concrete<T> = { [K in keyof T]-?: T[K] };
type Frozen<T> = { +readonly [K in keyof T]+?: T[K] };
const m: Mutable<{ readonly a: number }> = { a: 1 };
m.a = 2;
const c: Concrete<{ a?: number; b?: string }> = { a: 1, b: "x" };
const f: Frozen<{ a: number }> = {};
print(m.a + " " + c.a + c.b + " " + f.a);
