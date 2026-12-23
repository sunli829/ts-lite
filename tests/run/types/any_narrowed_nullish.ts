// `any` narrowed to `null | undefined` and returned as `unknown`.
function f(x: any): unknown {
  if (x === null || x === undefined) return x;
  return 1;
}
console.log(f(null), f(undefined), f(3));
