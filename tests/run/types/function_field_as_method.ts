// A function-valued property satisfies a method of an interface, as in
// TypeScript.
interface M {
  set(v: number): void;
  get(): number;
}
let stored = 0;
const o = { set: (n: number): void => { stored = n; }, get: (): number => stored * 2 };
const m: M = o;
m.set(4);
console.log(m.get(), o.get());
