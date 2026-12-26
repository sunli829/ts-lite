// A function as one taking `...args: any[]` and returning `unknown`, also
// in a union with `null` / `undefined`; `any` returned from a `void`
// function.
function call(f: ((...args: any[]) => unknown) | null | undefined): unknown {
  if (f === null || f === undefined) return f;
  return f(41, "x");
}
function g(n: number): void {
  console.log("g", n);
}
console.log(call(g));
console.log(call((n: number): number => n + 1));
console.log(call(null));
function h<R>(): R {
  const v: any = 3;
  return v;
}
h<void>();
function k(): void {
  const v: any = 3;
  return v;
}
k();
console.log("done");
