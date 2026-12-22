// Spreading and iterating a union of arrays whose elements have one
// representation; a literal candidate and one of its base infer the base;
// normalized array items with getters; `await` of a promise or `undefined`;
// a `void` branch in a conditional for a `() => void`; fewer parameters
// taking wider types; `string && x` is `"" | x`.
type RecursiveArray<T> = readonly (T | RecursiveArray<T>)[];
type S = { a: number };
type StyleProp<T> = T | RecursiveArray<T | false | null | undefined> | false | null | undefined;
function withBase(style: StyleProp<S>): StyleProp<S> {
  return [{ a: 1 }, ...(Array.isArray(style) ? style : [style])];
}
console.log(JSON.stringify(withBase([{ a: 2 }, false])), JSON.stringify(withBase({ a: 3 })));

function seg<T extends string | number>(p: { options: readonly T[]; value: T; onChange: (v: T) => void }): string {
  p.onChange(p.options[1]);
  return p.options.join("/") + " " + p.value;
}
let offset = 8;
console.log(seg({ options: [0, 8, 16], value: offset, onChange: (v) => { offset = v; } }), offset);

const xs = [1, 2, 3];

const counts = () => ({ up: 3, down: 1 });
const options = [
  { value: "all" as const, label: "All", count: 10 },
  { value: "gainers" as const, label: "Gainers", get count() { return counts().up; } },
  { value: "active" as const, label: "Active" },
];
function list<T extends string>(p: { options: readonly { value: T; label: string; count?: number }[] }): string {
  return p.options.map((o) => `${o.value}:${o.count ?? "-"}`).join(" ");
}
console.log(list({ options }));

class Palette {
  async matchedCount(): Promise<number> {
    return 5;
  }
}
async function matched(p: Palette | undefined): Promise<number> {
  return (await p?.matchedCount()) ?? 0;
}

function pop(): void {
  console.log("pop");
}
async function confirmIt() {
  console.log("confirm");
}
const onBack: () => void = () => (xs.length > 5 ? confirmIt() : pop());
onBack();

const log = (x?: number) => console.log("value", x);
[1, 2].forEach(log);

type Row = { id: string; parent?: string; name: string };
const path = (rows: Row[], row: Row): string => {
  const parent = row.parent && rows.find((r) => r.id === row.parent);
  return parent ? `${path(rows, parent)} / ${row.name}` : row.name;
};
const rows: Row[] = [{ id: "a", name: "A" }, { id: "b", parent: "a", name: "B" }, { id: "c", parent: "b", name: "C" }];
console.log(path(rows, rows[2]));

matched(new Palette()).then((n) => matched(undefined).then((m) => console.log(n, m)));
