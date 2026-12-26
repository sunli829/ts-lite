// A property read by its name at a known place is still checked against the
// type it is read as (node does not check).
interface Named {
  kind: "a" | "b";
  size: number;
  on?: boolean;
}
interface Wide {
  kind: string;
  size: number;
  on?: boolean;
}
function show(n: Named): string {
  return n.kind + n.size + n.on;
}
const wide: Wide = { kind: "zzz", size: 2, on: true };
try {
  console.log(show(wide as Named));
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}
const calls: any = { twice: (n: number): number => n * 2 };
console.log(calls.twice(4));
try {
  console.log(calls.twice("4"));
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}
// A conversion that no value there passes, and one only `null` does.
class Box {
  constructor(readonly n: number) {}
}
function make(n: number): any {
  return new Box(n);
}
function perhaps(n: number): any {
  return n > 0 ? new Box(n) : null;
}
function names(v: any): string {
  try {
    const list = v as string[] | null;
    return list === null ? "null" : list.join();
  } catch (e) {
    return (e as Error).message;
  }
}
try {
  const list = make(1) as string[];
  console.log("not here", list.length);
} catch (e) {
  console.log((e as Error).message);
}
console.log(names(perhaps(1)), names(perhaps(0)));
// A rest parameter's arguments are checked too.
const join: any = (...all: string[]): string => all.join();
try {
  console.log(join("a", 1));
} catch (e) {
  console.log(e instanceof TypeError);
}
