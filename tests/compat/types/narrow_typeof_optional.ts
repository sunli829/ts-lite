// nsh-core/nshs#54
const size = (s: string): number => s.length;
const check = (c: { text?: unknown }): number => {
  if (typeof c?.text !== "string") return 0;
  return size(c.text);
};
console.log(check({ text: "abc" }), check({ text: 1 }));

const c54 = (c: { a: { b?: string | number } }): number => { if (typeof c?.a?.b === "string") return c.a.b.length; return -1; };
console.log(c54({ a: { b: "xyz" } }), c54({ a: {} }));
const e54 = (c: { k: "x"; n: number } | { k: "y"; s: string }): string => { if (c?.k === "y") return c.s; return String(c.n); };
console.log(e54({ k: "y", s: "S" }), e54({ k: "x", n: 1 }));
export {};
