// A function made in a loop sees a variable of the loop as it was narrowed: each time around has its own.
const fs: (() => string | number)[] = [];
for (const s of ["a", "b"]) {
  let x: string | undefined = s === "a" ? undefined : s;
  if (x === undefined) x = "none";
  fs.push(() => x.length);
}
for (let i = 0; i < 2; i++) {
  for (const q of ["c", "d"]) {
    let y: string | null = null;
    y = q + i;
    fs.push(() => y.toUpperCase());
  }
  let z: string | null = i ? "z" : null;
  z ??= "dflt";
  while (z.length < 3) z += "!";
  fs.push(() => z.length);
}
function f(n: number): (() => number)[] {
  const out: (() => number)[] = [];
  do {
    switch (n) {
      case 1:
        let k: number | undefined;
        k = n * 2;
        out.push(() => k.valueOf());
        break;
      default:
        let m: number | undefined = undefined;
        m = n;
        out.push(() => m + 1);
    }
  } while (--n > 0);
  return out;
}
console.log(fs.map((g) => g()).join(), f(3).map((g) => g()).join());
export {};
