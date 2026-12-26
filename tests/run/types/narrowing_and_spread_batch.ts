// `x?.kind === "a"` narrows `x` to the non-null member with that kind.
type Sel = { kind: "rows"; anchor: number; rows: number[] } | { kind: "cells"; anchor: { row: number }; cells: number[] } | null;
function f(current: Sel): number {
  if (current?.kind === "cells") return current.anchor.row + current.cells.length;
  if (current?.kind === "rows" && current.rows.length > 0) return current.anchor;
  return 0;
}
console.log(f({ kind: "cells", anchor: { row: 2 }, cells: [1] }), f(null), f({ kind: "rows", anchor: 7, rows: [1] }));

// Assigning a captured variable narrows it.
class Anim {
  start(): string {
    return "go";
  }
  stop(): void {}
}
function plot(): () => string {
  let running: Anim | undefined;
  const play = (): string => {
    running?.stop();
    running = new Anim();
    return running.start();
  };
  return play;
}
console.log(plot()());

// `filter` with a type predicate gives an array of the narrowed type.
class A {
  n = 1;
}
class B extends A {
  m = 2;
}
const xs = ["a", null, "b"];
const a: string[] = xs.filter((x): x is string => x !== null);
const c = [1, 2, 3, 4].filter((x) => x % 2 === 0);
const objs: A[] = [new A(), new B()];
const bs: B[] = objs.filter((o): o is B => o instanceof B);
const mixed: (number | string)[] = [1, "s", 2];
const nums: number[] = mixed.filter((v): v is number => typeof v === "number");
console.log(a, c, bs.length, bs[0].m, nums);

// Spreads of conditional object literals under a union expected type keep
// their literal types; `...(c && o)` spreads `o` or nothing.
type Style = { flexDirection?: "row" | "column"; alignItems?: "center" | "start"; gap?: number; paddingLeft?: number; paddingRight?: number };
type Prop = Style | false | readonly (Style | false)[] | null | undefined;
function show(p: Prop): string {
  if (!p || Array.isArray(p)) return "-";
  const s = p as Style;
  return `${s.flexDirection ?? "_"} ${s.alignItems ?? "_"} ${s.gap ?? "_"} ${s.paddingLeft ?? "_"} ${s.paddingRight ?? "_"}`;
}
for (const terminal of [true, false]) {
  const s: Prop = { gap: 1, ...(terminal ? { flexDirection: "row", alignItems: "center" } : {}) };
  const t: Style = { ...(terminal && { flexDirection: "column" }) };
  const u: Prop = { gap: 2, ...(terminal && { alignItems: "start" }) };
  console.log(show(s), show(t), show(u));
}

// A computed key of a literal union type sets one of the declared fields.
for (const side of ["start", "end"] as const) {
  const p: Prop = { [side === "start" ? "paddingLeft" : "paddingRight"]: 4, gap: 3 };
  const q: Style = { [side === "start" ? "paddingLeft" : "paddingRight"]: 5 };
  console.log(show(p), show(q));
}
