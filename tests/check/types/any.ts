// `unknown` is usable only after narrowing; `any` is checked at run time
// and each use warns (TSL-P2001..P2006, design doc 11.17).
function f(u: unknown, a: any): void {
  const n: number = u;
  const m = u + 1;
  const l = u.length;
  const xs: any[] = [];
  if (typeof u === "number") {
    const ok: number = u;
  }
  const k: number = a;
  const p = a.name;
  a.count = 1;
  a.run(2);
  const s = a + 1;
}
type T = Map<string, any>;
