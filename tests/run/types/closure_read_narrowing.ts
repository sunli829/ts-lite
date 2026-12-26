// A variable that closures only read keeps its narrowing in its function;
// one a closure assigns does not.
function f(s: string, names: string[]): number {
  let m: RegExpExecArray | null;
  let hits = 0;
  while ((m = /a(b)/g.exec(s))) {
    if (names.some((n) => n === m![1])) hits++;
    hits += m.index;
    break;
  }
  return hits;
}
function g(): number {
  let v: number | undefined = 1;
  const bump = () => { v = undefined; };
  if (v !== undefined) { bump(); return v ?? -1; }
  return 0;
}
console.log(f("xab", ["b"]), g());
