// `undefined` in the representation of a number or a boolean, in a union
const o = JSON.parse("{}") as { b: boolean; n: number };
const b = o.b, n = o.n;
console.log((b as boolean | undefined) ?? "none", (n as number | undefined) ?? "none");
console.log((b as boolean | string | undefined) === undefined, typeof (n as number | string | undefined));
export {};
