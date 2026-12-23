interface A { type: string; text?: string }
type B = { type?: string; text?: string | null };
const a: A = { type: "x" };
const b1 = a as B;
console.log(b1.type);
interface C { kids?: A[] }
type D = { kids?: B[] | null };
const c: C = { kids: [a] };
const d1 = c as D;
console.log(d1.kids?.[0].type);
const d2: D = c;
console.log(d2.kids?.length);
