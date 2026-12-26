// `any` values: reads, writes, calls, operators and conversions checked at
// run time (design doc 11.17).
class Point {
  x = 1;
  y = 2;
  label = "p";
  get sum(): number {
    return this.x + this.y;
  }
  scale(k: number): number {
    return this.x * k;
  }
}

function reads(): void {
  const p: any = new Point();
  console.log(p.x, p.y, p.sum, p.missing);
  const o: any = { name: "ts", n: 3 };
  console.log(o.name, o.n);
  const s: any = "hello";
  console.log(s.length);
  const arr: any = [1, 2, 3];
  console.log(arr.length, arr[1]);
  const j: any = JSON.parse('{"a": {"b": 5}}');
  console.log(j.a.b);
}

function writes(): void {
  const p: any = new Point();
  p.x = 5;
  p.extra = "added";
  console.log(p.x, p.extra, p.scale(3));
  const n: number = p.x;
  const s: string = p.label;
  console.log(n + 1, s.toUpperCase());
  const f: any = (a: number, b: number) => a + b;
  console.log(f(2, 3));
  const o: any = {};
  o.count = 1;
  o.count = o.count + 1;
  console.log(o.count);
  // A field keeps its type: a value of another type is a TypeError.
  try {
    p.x = "not a number";
  } catch (e) {
    console.log((e as Error).message);
  }
  const typed: Point = p;
  console.log(typed.x);
  try {
    const bad: string = p.x;
    console.log(bad);
  } catch (e) {
    console.log((e as Error).message);
  }
}

function operators(): void {
  const a: any = 5;
  const b: any = "7";
  console.log(a + 1, a + b, "x" + a, a * 2, b - 1, a > 3, b < "8", a === 5);
  if (a) console.log("truthy");
  if (typeof b === "string") console.log(b.length);
  console.log(`a=${a} b=${b}`);
  const maybe: any = null;
  console.log(maybe ?? "fallback", maybe == null);
  const pick = (flag: boolean): any => (flag ? 1 : "one");
  console.log(pick(true), pick(false));
  function takes(n: number): number {
    return n * 10;
  }
  console.log(takes(a));
}

function compound(): void {
  let x: any = 1;
  x += 2;
  x++;
  console.log(x, ++x, x--, x);
  let s: any = "a";
  s += 1;
  console.log(s);
  const o: any = { k: 1, "q r": "z" };
  const key = "k";
  o[key] += 10;
  o["q r"] += "!";
  console.log(o.k, o["q r"], ++o.k, o.k--, o.k);
  const p: any = new Point();
  p.x *= 5;
  p.x++;
  console.log(p.x);
}

function iteration(): void {
  const list: any = [1, "two", 3];
  for (const v of list) console.log(v);
  const nums: number[] = [1, 2, 3];
  const xs: any = nums;
  let sum = 0;
  for (const v of xs) sum += v;
  console.log(sum);
  const word: any = "hey";
  for (const c of word) console.log(c);
  try {
    const n: any = 4;
    for (const v of n) console.log(v);
  } catch (e) {
    console.log((e as Error).message);
  }
}

reads();
writes();
operators();
compound();
iteration();
