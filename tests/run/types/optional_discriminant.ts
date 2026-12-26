interface Opts { tone?: "danger"; variant?: "ghost" | "secondary" }
function a1(o: Opts) { return () => (o.tone === "danger" ? "d" : o.variant === "secondary" ? "t" : "m"); }
console.log(a1({})(), a1({ tone: "danger" })(), a1({ variant: "secondary" })());
function a2(o: Opts): string {
  if (o.tone !== "danger") return o.variant ?? "none";
  return "danger";
}
console.log(a2({}), a2({ tone: "danger" }), a2({ variant: "ghost" }));
class C { kind?: "c"; n = 1 }
const c = new C();
console.log(c.kind === "c" ? "c" : `not ${c.n}`);
type A = { kind?: "a"; a: number };
type B = { kind: "b"; b: string };
function f(x: A | B): string {
  if (x.kind !== "a") {
    if (x.kind === "b") return x.b;
    return "undef";
  }
  return "a" + x.a;
}
console.log(f({ a: 1 }), f({ kind: "a", a: 2 }), f({ kind: "b", b: "bb" }));
function g(x: A | B): string {
  switch (x.kind) {
    case "a": return "A";
    case "b": return "B";
  }
  return "fell through";
}
console.log(g({ a: 1 }), g({ kind: "b", b: "" }));
