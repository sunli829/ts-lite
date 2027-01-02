// What the rules for object types and closures still refuse, as tsc does.
const fs: (() => number)[] = [];
function laterTurn(xs: (string | null)[]): void {
  let m: string | null = "q";
  for (const x of xs) {
    if (m) fs.push(() => m.length);
    m = x;
  }
}
function innerLoop(x: string | null): void {
  for (const _ of [1]) {
    let m = x;
    do {
      if (m) fs.push(() => m.length);
      m = null;
    } while (m);
  }
}
function oneForAll(xs: (string | null)[]): void {
  for (const x of xs) {
    var m = x;
    if (m) fs.push(() => m.length);
  }
}
type Shape = { kind: "a"; size: number } | { kind: "b"; z: string };
const read = (s: Shape, k: "kind" | "size") => s[k];
interface Loop {
  a: Loop["zz"];
}
function first<T extends { id?: string }>(x: T): T {
  return x;
}
first({ id: 3 });
