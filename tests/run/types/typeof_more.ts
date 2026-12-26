// `typeof f` of a function without a declared result, and `typeof x` of
// literal types (`"center"` is a string).
async function start() { return { n: 3, name: "s" }; }
async function widths(app: Awaited<ReturnType<typeof start>>): Promise<number> { return app.n; }
start().then((a) => widths(a)).then((n) => console.log(n));
function plain() { return [1, 2]; }
const xs: ReturnType<typeof plain> = plain();
console.log(xs.length);
interface Point2 { x: number; y: number }
function f(asked: Point2 | "center" | "parent" | undefined): string {
  if (typeof asked !== "object") return `asked ${asked ?? "nothing"}`;
  return `${asked.x},${asked.y}`;
}
console.log(f({ x: 1, y: 2 }), f("center"), f(undefined));
