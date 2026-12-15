// Errors raised in inlined functions keep the frames of the calls.
function at(xs: number[], i: number): number {
  return xs[i];
}
function outer(xs: number[]): number {
  return at(xs, 5) + 1;
}
function rep(s: string, n: number): string {
  return s.repeat(n);
}
function pick(xs: number[], first: boolean): number {
  return first ? at(xs, 0) : at(xs, 9);
}
try {
  console.log(outer([1]));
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
  console.log(pick([7], true), pick([7], false));
} catch (e) {
  console.log((e as Error).stack);
}
console.log(rep("ab", 2), "x".padStart(3, "-"));
