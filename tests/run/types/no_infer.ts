function pick<T>(xs: T[], fallback: NoInfer<T>): T { return xs.length > 0 ? xs[0] : fallback; }
console.log(pick([1, 2], 9), pick<string>([], "z"));
function eq<T>(a: T, b: NoInfer<T>): boolean { return a === b; }
console.log(eq("a", "a"), eq(1, 2));
type Box<T> = { v: NoInfer<T> };
const bx: Box<number> = { v: 3 };
console.log(bx.v);
