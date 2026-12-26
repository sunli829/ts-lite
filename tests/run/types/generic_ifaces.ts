// Generic interfaces: extending generic interfaces, implementing them,
// and generic methods called through interfaces.

interface A<T> { x: T; }
interface B<T> extends A<T> { y: T; }
interface C extends A<string> { z: number; }
const b: B<number> = { x: 1, y: 2 };
const c: C = { x: "s", z: 3 };
const a: A<number> = b;
print("" + b.x + b.y + c.x + c.z + a.x);

interface Mapper {
  map<U>(f: (x: number) => U): U[];
}
class Nums implements Mapper {
  constructor(public xs: number[]) {}
  map<U>(f: (x: number) => U): U[] {
    const out: U[] = [];
    for (const x of this.xs) { out.push(f(x)); }
    return out;
  }
}
class Single implements Mapper {
  map<U>(f: (x: number) => U): U[] {
    return [f(100)];
  }
}
interface Container<T> {
  get(): T;
  convert<R>(f: (t: T) => R): R;
}
class Cell<T> implements Container<T> {
  constructor(private v: T) {}
  get(): T { return this.v; }
  convert<R>(f: (t: T) => R): R { return f(this.v); }
}
const ms: Mapper[] = [new Nums([1, 2, 3]), new Single()];
for (const m of ms) {
  const s = m.map((x) => "v" + x);
  const d = m.map<number>((x) => x * 0.5);
  print(s[0] + " " + s.length + " " + d[0]);
}
const cell: Container<string> = new Cell<string>("abc");
print(cell.get() + " " + cell.convert((s) => s.length));
