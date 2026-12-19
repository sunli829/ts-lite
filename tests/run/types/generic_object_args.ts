// Object literals passed to parameters whose types use the call's type
// parameters: checked against those types once they are inferred.
interface Options<T> {
  initial?: T;
  label?: string;
}
interface Compare<T> {
  eq?: (a: T, b: T) => boolean;
}
function first<T>(o: Options<T>): T | undefined {
  return o.initial;
}
function pick<T>(v: T, o: Options<T>): T {
  return o.initial ?? v;
}
function same<T>(a: T, b: T, c?: Compare<T>): boolean {
  const eq = c?.eq;
  return eq ? eq(a, b) : a === b;
}
console.log(first({ initial: "b" }), first({ initial: 2, label: "n" }));
console.log(pick("a", {}), pick("a", { initial: "c" }), pick(1, { label: "x" }));
console.log(same(1, 2), same(1, 3, { eq: (a, b) => a % 2 === b % 2 }));
