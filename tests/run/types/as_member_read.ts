// `(x as T).p` where only a subclass may have `p`: read by name at run
// time (absent is `undefined`).
class CodeError extends Error {
  code: string;
  constructor(m: string, code: string) { super(m); this.code = code; }
}
function f(n: number): void {
  if (n > 1) throw new CodeError("x", "ERR_X");
  throw new Error("plain");
}
for (const n of [2, 0]) {
  try {
    f(n);
  } catch (e) {
    const err = e as Error;
    console.log((err as { code?: string }).code ?? "none");
    if ((err as { code?: string }).code !== "ERR_X") console.log("other");
  }
}
const ce = new CodeError("y", "Z");
console.log((ce as { code?: string }).code);
