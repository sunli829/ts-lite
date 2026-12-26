// A function-valued property of another signature, as TypeScript allows:
// fewer parameters, a wider result. Read through the interface it is
// converted (an adapter); a write converts back, the result narrowed as
// `as` does.
interface P { g: (x: number) => boolean | void; label: string }
interface Q { g?: (x: number, y: string) => unknown }
interface T1 { g?: (x: number) => boolean }

const a: { g: () => boolean } = { g: () => true };
const t1: T1 = a;
console.log(String(t1.g!(1)));

const src: { g: (x: number) => boolean; label: string } = { g: (x: number) => x > 1, label: "a" };
const p: P = src;
console.log(String(p.g(2)), p.label);
p.g = (x: number) => {
  console.log("void " + x);
};
console.log(String(src.g(3)));
const q: Q = p;
console.log(String(q.g!(5, "s")));
const objs: P[] = [src, { g: () => true, label: "b" }];
for (const o of objs) console.log(String(o.g(0)), o.label);
