// Preserving const/immutable narrowing in closures & multi-level property narrowing.

// 1. Narrowed const / non-reassigned local preserved inside closures (including boxed unions).
function greet(prefix: string | null, items: string[]): string[] {
  if (prefix === null) return [];
  return items.map((s) => prefix.toUpperCase() + ":" + s);
}
print(greet("hi", ["a", "b"]).join(","));

function scaleAll(factor: number | string, xs: number[]): number[] {
  if (typeof factor === "number") {
    // Unboxed from union into closure capture!
    return xs.map((x) => x * factor);
  }
  return xs;
}
print(scaleAll(3, [1, 2, 4]).join(","));

// 2. Nested closure narrowing (outer narrows to string | number, inner narrows further to number).
function nestedNarrow(v: string | number | null): number {
  if (v === null) return -1;
  const f = (): number => {
    if (typeof v === "number") {
      const g = (): number => v + 10;
      return g();
    }
    return v.length;
  };
  return f();
}
print("nested:" + nestedNarrow(5) + ":" + nestedNarrow("abcd") + ":" + nestedNarrow(null));

// 3. Immutable global narrowed before closure.
const maybeGlobal: string | null = "world";
if (maybeGlobal !== null) {
  const arr = ["hello"].map((x) => x + " " + maybeGlobal.toUpperCase());
  print(arr[0]);
}

// 4. Multi-level property narrowing (`a.b.c !== null`, discriminated union on `a.b.shape`).
interface Leaf {
  text: string | null;
}
interface Mid {
  leaf: Leaf | null;
}
interface Root {
  mid: Mid | null;
}
function readDeep(r: Root): string {
  if (r.mid !== null && r.mid.leaf !== null && r.mid.leaf.text !== null) {
    return r.mid.leaf.text.toUpperCase();
  }
  return "none";
}
print("deep1:" + readDeep({ mid: { leaf: { text: "ok" } } }));
print("deep2:" + readDeep({ mid: { leaf: { text: null } } }));
print("deep3:" + readDeep({ mid: null }));

// Multi-level discriminated union narrowing
type Shape = { kind: "circle"; r: number } | { kind: "box"; w: number; h: number };
class Holder {
  constructor(public inner: { shape: Shape }) {}
}
function holderArea(h: Holder): number {
  if (h.inner.shape.kind === "circle") {
    return h.inner.shape.r * h.inner.shape.r;
  }
  return h.inner.shape.w * h.inner.shape.h;
}
print("area:" + holderArea(new Holder({ shape: { kind: "circle", r: 4 } })) + ":" + holderArea(new Holder({ shape: { kind: "box", w: 3, h: 5 } })));

// Invalidation on intermediate property reassignment
const box: Root = { mid: { leaf: { text: "first" } } };
if (box.mid !== null && box.mid.leaf !== null && box.mid.leaf.text !== null) {
  print("before:" + box.mid.leaf.text);
  box.mid = { leaf: { text: "second" } };
  if (box.mid !== null && box.mid.leaf !== null && box.mid.leaf.text !== null) {
    print("after:" + box.mid.leaf.text);
  }
}
