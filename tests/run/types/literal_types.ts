// Literal types: `const` keeps them, `let` widens, `===` and `switch`
// narrow, and a `switch` over every value is exhaustive.
type Dir = "up" | "down";

function step(d: Dir): number {
  switch (d) {
    case "up":
      return 1;
    case "down":
      return -1;
  }
}

function label(d: Dir): string {
  if (d === "up") {
    const u: "up" = d;
    return u + "!";
  }
  const w: "down" = d;
  return w.toUpperCase();
}

const k = "up";
let m = "up";
m = "sideways";
const pick = Math.random() > 2 ? "up" : "down";
const t: Dir = pick;
console.log(step(k), step("down"), label("up"), label(t), m);

// Fields and arrays of literal types.
const arr: Dir[] = ["up", "down", "up"];
const obj: { dir: Dir; n: 1 | 2 } = { dir: "up", n: 2 };
let total = 0;
for (const d of arr) total += step(d);
console.log(arr, obj, total, obj.n + 1, `${obj.dir}-${obj.n}`);

// Discriminated unions by literal-typed fields.
type Shape = { kind: "c"; r: number } | { kind: "s"; side: number };
function area(sh: Shape): number {
  switch (sh.kind) {
    case "c":
      return sh.r * sh.r * 3;
    case "s":
      return sh.side * sh.side;
  }
}
const shapes: Shape[] = [{ kind: "c", r: 1 }, { kind: "s", side: 2 }];
console.log(shapes.map(area), shapes.map((s) => s.kind));

// Boolean literals and `as`.
type Result = { ok: true; value: number } | { ok: false; error: string };
function show(r: Result): string {
  return r.ok ? `value ${r.value}` : `error ${r.error}`;
}
console.log(show({ ok: true, value: 3 }), show({ ok: false, error: "x" }));
const flag: true = true;
const b: boolean = flag;
const s = "down" as Dir;
const radix = Math.random() > 2 ? 16 : Math.trunc(10.5);
console.log(b, s, radix, (255).toString(radix));

// Optional chains and `??` keep literal types where they are expected.
interface Init {
  dir?: Dir;
}
function dirOf(init?: Init): Dir {
  return init?.dir ?? "up";
}
console.log(dirOf(), dirOf({ dir: "down" }));

// `Record` with literal keys is an object type.
const flags: Record<"a" | "b", boolean> = { a: true, b: false };
console.log(flags.a, flags.b);
