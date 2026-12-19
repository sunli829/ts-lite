// `this` types (the enclosing class or interface), optional methods with
// optional/rest parameters, named rest tuple elements, and ambient
// declarations in a source file (they throw when used: the host does not
// provide them).
class Builder {
  parts: string[] = [];
  add(p: string): this {
    this.parts.push(p);
    return this;
  }
}
console.log(new Builder().add("a").add("b").parts.join(","));

interface Chain<T> {
  value: T;
  next(): this;
}
const c: Chain<number> = {
  value: 1,
  next() {
    return c;
  },
};
console.log(c.next().next().value);

interface Hooks {
  cancel?(reason?: string): void;
  log?(...xs: number[]): number;
}
const h: Hooks = {
  log: (...xs: number[]) => xs.length,
};
console.log(h.cancel === undefined, h.log ? h.log(1, 2, 3) : -1);

type Rest = [first: string, ...others: number[]];
const r: Rest = ["x", 1, 2];
console.log(r.length);

declare function missing(x: number): number;
declare class Ghost {
  constructor(n: number);
  get size(): number;
}
try {
  missing(1);
} catch (e) {
  console.log(e instanceof Error ? e.message : "?");
}
try {
  new Ghost(1);
} catch (e) {
  console.log(e instanceof Error ? e.message : "?");
}
