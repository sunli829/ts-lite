// `any` to function types, and to unions with a function member.
type Element = { tag: string } | (() => Element) | string | null | undefined;

function show(e: Element): string {
  if (typeof e === "function") return "fn:" + show(e());
  if (typeof e === "string") return "str:" + e;
  if (e === null || e === undefined) return "none";
  return "obj:" + e.tag;
}

const values: any[] = [() => "x", "y", { tag: "z" }, null, () => () => ({ tag: "deep" })];
for (const v of values) {
  const e: Element = v;
  console.log(show(e));
}

const f: (a: number, b: string) => string = ((x: number, y: string) => y + x) as any;
console.log(f(1, "a"));
const g: (n: number) => number = (n: number) => n * 2;
const h: (n: number) => number = ((n: number) => n + 1) as any;
console.log(g(4), h(4));
const cb: ((s: string) => void) | undefined = ((s: string) => console.log("cb", s)) as any;
if (cb) cb("hi");
try {
  const bad: (n: number) => number = (() => "nope") as any;
  console.log(bad(1));
} catch (err) {
  console.log("TypeError:", (err as Error).message);
}

// Functions with `any` (or `unknown`) parameters or results as typed ones.
interface KeyEvent { key: string; shift: boolean }
function on(handler: (e: KeyEvent) => void): void { handler({ key: "a", shift: true }); }
on((e: any) => console.log("key", e.key, e.shift));
const g2: (n: number) => number = (n: any) => n * 2;
console.log(g2(4));
const parse: (s: string) => number = (s: string): any => Number(s) + 1;
console.log(parse("41"));
const u: (x: number) => void = (x: unknown) => console.log("unknown", x);
u(3);
