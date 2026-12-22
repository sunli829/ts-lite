// Contextual typing that TypeScript gives through type parameters and
// unions of function types.
type Id = "a" | "b";
const groups: { id: Id; label: string }[] = [
  { id: "a", label: "A" },
  { id: "b", label: "B" },
];
// A call argument for a parameter with a tuple in its type (`[string, V][]`):
// its arrays get the tuple's shape once `V` is inferred.
const labels = Object.fromEntries(groups.map((g) => [g.id, g.label]));
console.log(labels, labels["b"]);
function pairs<V>(entries: [string, V][]): V[] {
  return entries.map((e) => e[1]);
}
console.log(pairs(groups.map((g) => ["x", g.label.length])));
// A dictionary as an object type of its keys: read by name.
type Labels = Record<Id, string>;
const named = Object.fromEntries(groups.map((g) => [g.id, g.label])) as Labels;
console.log(named.a, named.b);
// A lambda in a union of function types: the signature taking as many
// parameters as the lambda requires.
type Child = string | (() => string) | ((value: () => number) => string);
const child: Child = (v) => "got " + v();
const none: Child = () => "none";
console.log(typeof child, typeof none);
