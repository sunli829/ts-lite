// Errors raised in inlined functions keep the frames of the calls.
class Cell {
  v: number;
  constructor(v: number) {
    this.v = v;
  }
}
function at(xs: Cell[], i: number): number {
  return xs[i].v;
}
function outer(xs: Cell[]): number {
  return at(xs, 5) + 1;
}
function rep(s: string, n: number): string {
  return s.repeat(n);
}
function pick(xs: Cell[], first: boolean): number {
  return first ? at(xs, 0) : at(xs, 9);
}
try {
  console.log(outer([new Cell(1)]));
} catch (e) {
  console.log((e as Error).stack);
}
try {
  console.log(rep("ab", -1));
} catch (e) {
  // The first frame is the prelude's `String.prototype.repeat`.
  console.log((e as Error).stack!.split("\n").slice(2).join("\n"));
}
try {
  console.log(pick([new Cell(7)], true), pick([new Cell(7)], false));
} catch (e) {
  console.log((e as Error).stack);
}
console.log(rep("ab", 2), "x".padStart(3, "-"));
