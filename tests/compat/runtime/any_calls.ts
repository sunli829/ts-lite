// Calls of functions and methods of `any` values: what the arguments and the
// result become, and what an error leaves behind.
export {};
const o: any = {
  add: (a: number, b: number) => a + b,
  more: (a: number, b?: number) => (b === undefined ? a : a + b),
  text: (s: string) => s + "!",
  yes: () => true,
  nothing: () => {},
  same: (x: any) => x,
  list: (...xs: number[]) => xs.length,
  first: (a: number, ...xs: string[]) => a + xs.join("-"),
  nine: (a: any, b: any, c: any, d: any, e: any, f: any, g: any, h: any, i: any) => [a, e, i],
  fail: (m: string): number => {
    throw new Error(m);
  },
  made: () => ({ x: 1 }),
  later: async (x: number) => x * 2,
  each: function* (n: number) {
    for (let i = 0; i < n; i++) yield i;
  },
};
console.log(o.add(1, 2), o.add(0.5, 0.25), typeof o.add(1, 2), o.more(1), o.more(1, 2), o.more(1, 2, 3));
console.log(o.text("a"), o.yes(), typeof o.yes(), o.nothing(), o.same(null), o.same(), o.same(o) === o);
console.log(o.list(), o.list(1, 2, 3), o.first(1), o.first(1, "a", "b"), o.nine(1, 2, 3, 4, 5, 6, 7, 8, 9));
console.log(o.made(), o.made() === o.made(), [...o.each(3)], o.add(o.add(1, 2), o.add(3, 4)));
o.later(21).then((x: number) => console.log("later", x));

class Base {
  n = 1;
  get twice(): (x: number) => number {
    return (x) => x * 2;
  }
  step(by: number): number {
    return (this.n += by);
  }
  name(): string {
    return "base";
  }
  static make(): Base {
    return new Base();
  }
}
class Derived extends Base {
  field = (x: number) => x + this.n;
  name(): string {
    return "derived of " + super.name();
  }
}
const d: any = new Derived();
console.log(d.step(2), d.step(3), d.n, d.name(), d.field(10), d.twice(4));
d.added = (x: string) => x.length;
console.log(d.added("four"), (Base as any).make().name());
const table: any = JSON.parse('{"k": 1}');
table.f = (x: number) => x - 1;
console.log(table.f(table.k));
const dict: Record<string, (x: number) => number> = { inc: (x) => x + 1 };
console.log((dict as any).inc(1));

// A variable keeps its value when the call that gives it a new one fails.
let kept: any = "before";
try {
  kept = o.fail("no");
} catch (e) {
  console.log(kept, (e as Error).message);
}
function tried(f: any): any {
  let x: any = 1;
  try {
    x = f("inner");
  } catch (e) {
    x = [x, (e as Error).message];
  } finally {
    x = [x, "finally"];
  }
  return x;
}
console.log(tried(o.fail), tried(o.text));
for (const bad of ["missing", "n"]) {
  try {
    bad === "n" ? d.n(1) : o.missing(1);
  } catch (e) {
    console.log(e instanceof TypeError);
  }
}
for (const v of [undefined, null, 1, "s", {}] as any[]) {
  try {
    v();
  } catch (e) {
    console.log(e instanceof TypeError);
  }
}

// Through `any` and back, many times and deep.
const fib: any = (n: number) => (n < 2 ? n : fib(n - 1) + fib(n - 2));
console.log(fib(15));
const down: any = { go: (n: number): number => (n === 0 ? 0 : 1 + down.go(n - 1)) };
console.log(down.go(5000));
const endless: any = { go: (n: number): number => endless.go(n + 1) + 1 };
try {
  endless.go(0);
} catch (e) {
  console.log(e instanceof RangeError);
}
const sorted: any = [3, 1, 2];
sorted.sort((a: number, b: number) => o.add(a, -b));
console.log(sorted, sorted.map((x: any) => o.text(String(x))));
let sum = 0;
for (let i = 0; i < 3000; i++) sum += o.add(i, o.same({ v: i }).v);
console.log(sum);
