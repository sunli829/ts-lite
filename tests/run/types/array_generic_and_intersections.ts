// `Array<T>` as a type, an empty interface extending `Array<T>` (a
// recursive array type), an intersection over a union, `any[K]`, and a
// generic call taking its type argument from the expected type.
const xs: Array<number> = [1, 2, 3];
console.log(xs.length);

type El = string | number | ArrEl | null;
interface ArrEl extends Array<El> {}
const e: El = ["a", ["b", 1], null];
console.log(JSON.stringify(e));

type Item = { label: string } & ({ kind: "a"; x: number } | { kind: "b"; y: string });
const items: Item[] = [
  { label: "one", kind: "a", x: 1 },
  { label: "two", kind: "b", y: "s" },
];
for (const i of items) {
  console.log(i.label, i.kind === "a" ? i.x : i.y);
}
type Flex = number | "auto" | (string & {});
const f: Flex = "12px";
console.log(f);

type Loose = any["anything"];
const l: Loose = 5;
console.log(l);

interface Box {
  v: number;
}
function find(): Promise<Box | null> {
  return Promise.resolve(null);
}
find().then((b) => console.log(b === null));
