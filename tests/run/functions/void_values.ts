// A type argument inferred as `void` is `undefined`; `x && f()` with `f`
// giving nothing is `undefined` once it ran.
let on = true;
function set(v: boolean): void { on = v; }
const r = Promise.resolve("off").then((value) => value === "off" && set(false), () => {});
r.then(() => console.log(on));
const s = (x: number) => x > 1 || set(true);
s(0);
console.log(on);
const f: () => undefined = () => {};
console.log(f());
function id<T>(g: () => T): T { return g(); }
const v = id(() => {});
console.log(v);
