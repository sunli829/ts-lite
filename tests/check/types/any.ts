// `any` is not supported (TSL1011); `unknown` is usable only after narrowing.
function f(u: unknown, a: any): void {
  const n: number = u;
  const m = u + 1;
  const l = u.length;
  const xs: any[] = [];
  if (typeof u === "number") {
    const ok: number = u;
  }
}
type T = Map<string, any>;
