const m = /(a)(b)?/.exec("a");
if (m) {
  const n: number = m[2].length;
  const s: string = m[1];
}
const r: RegExpMatchArray | null = "x".match(/x/);
const xs: string[] = r!;
const k = "x".replace(/x/, 5);
