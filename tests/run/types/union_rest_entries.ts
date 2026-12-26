// The rest of a union of object types, and `Object.keys` / `values` /
// `entries` of one: of the member it is (told by a discriminant, or by
// which object type it is).
type U = { a: number } | { a: number; b: string } | { c: boolean };
const us: U[] = [{ a: 1 }, { a: 2, b: "x" }, { c: true }];
for (const u of us) console.log(Object.keys(u), Object.values(u), Object.entries(u));
type V = { kind: "a" | "b"; x: number } | { kind: "c"; y: string };
const vs: V[] = [{ kind: "b", x: 1 }, { kind: "c", y: "s" }];
for (const v of vs) {
  const { kind, ...rest } = v;
  console.log(kind, rest, Object.entries(rest));
}
