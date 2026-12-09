// Errors around `any` and `unknown`.
function f(u: unknown, a: any): void {
  const n: number = u;
  const m = u + 1;
  const l = u.length;
  a.go();
  const xs: number[] = a;
}
