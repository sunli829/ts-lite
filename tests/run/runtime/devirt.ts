// Calls that become direct (devirtualized) must behave like virtual calls.

class Base {
  constructor(public v: number) {}
  // Never overridden: called directly.
  get(): number {
    return this.v;
  }
  // Overridden below: stays virtual on `Base` receivers.
  name(): string {
    return "base";
  }
  describe(): string {
    return this.name() + ":" + this.get();
  }
}
class Mid extends Base {
  name(): string {
    return "mid";
  }
}
class Leaf extends Mid {
  // Overrides only at the bottom of the hierarchy.
  get(): number {
    return this.v * 100;
  }
}

const items: Base[] = [new Base(1), new Mid(2), new Leaf(3)];
for (const b of items) {
  print(b.describe() + " " + b.get());
}
// Static type `Mid`: `name` is not overridden below `Mid`, `get` is.
const m: Mid = new Leaf(4);
print(m.name() + " " + m.get());
const plain = new Mid(5);
print(plain.name() + " " + plain.get());

// An interface with a single implementing class.
interface Counter {
  next(): number;
}
class Seq implements Counter {
  constructor(private n: number) {}
  next(): number {
    this.n++;
    return this.n;
  }
}
function drain(c: Counter, k: number): number {
  let t: number = 0;
  for (let i: number = 0; i < k; i++) {
    t += c.next();
  }
  return t;
}
print("" + drain(new Seq(0), 10));

// An interface with two implementing classes stays dynamic.
interface Shape {
  area(): number;
}
class Sq implements Shape {
  constructor(public s: number) {}
  area(): number {
    return this.s * this.s;
  }
}
class Tri implements Shape {
  constructor(public b: number, public h: number) {}
  area(): number {
    return (this.b * this.h) / 2;
  }
}
const shapes: Shape[] = [new Sq(2), new Tri(3, 4), new Sq(1)];
let total = 0.0;
for (const s of shapes) {
  total += s.area();
}
print("" + total);
