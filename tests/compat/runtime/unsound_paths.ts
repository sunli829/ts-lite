// Code paths that TypeScript's types say are impossible run as in
// JavaScript: no checks are added for them.

// Fields read before the constructor assigns them are `undefined`.
class Early {
  n: number;
  flag: boolean;
  name: string;
  late!: number;
  constructor() {
    this.report("before");
    this.n = 1;
    this.flag = true;
    this.name = "x";
    this.report("after");
  }
  report(when: string): void {
    console.log(when, this.n, this.flag, this.name, this.late, typeof this.n);
  }
}
const early = new Early();
console.log(early.late, early.late === undefined, early.late ?? -1);

// A switch over every member of a union without `default`: a value of
// another type falls out of it.
type Shape = { kind: "circle"; r: number } | { kind: "square"; side: number };
function area(s: Shape): string {
  switch (s.kind) {
    case "circle":
      return "circle " + s.r;
    case "square":
      return "square " + s.side;
  }
  return "none of them";
}
const shapes = [{ kind: "circle", r: 1 }, { kind: "square", side: 2 }] as Shape[];
console.log(area(shapes[0]), area(shapes[1]));
type Dir = "up" | "down";
function sign(d: Dir): number {
  switch (d) {
    case "up":
      return 1;
    case "down":
      return -1;
  }
  return 0;
}
class Unset {
  d!: Dir;
}
console.log(sign("up"), sign("down"), sign(new Unset().d));

// Function values that are `undefined`.
interface Handlers {
  onA?: (x: number) => number;
  onB: (x: number) => number;
}
const hs = { onB: (x: number) => x * 2 } as Handlers;
console.log(hs.onA?.(1), hs.onB(2));
const fs: ((x: number) => number)[] = [];
try {
  fs[0](1);
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
// (`!` only changes the static type.)
let callback: (x: number) => number = (x) => x;
callback = hs.onA!;
try {
  callback(1);
} catch (e) {
  console.log((e as Error).message);
}

// Narrowed fields changed by a call keep their new value.
class Holder {
  value: string | undefined = "set";
}
const holder = new Holder();
function reset(): void {
  holder.value = undefined;
}
if (holder.value !== undefined) {
  reset();
  console.log(holder.value, typeof holder.value);
}

// Dictionary reads are `T` (as without `noUncheckedIndexedAccess`).
const counts: Record<string, number> = {};
for (const w of ["a", "b", "a"]) {
  counts[w] = (counts[w] ?? 0) + 1;
}
const z: number = counts["z"];
console.log(counts["a"], counts["b"], z, z === undefined);
const lists: Record<string, number[]> = {};
for (const name of ["a", "b", "a"]) {
  const existing = lists[name];
  if (existing !== undefined) {
    existing.push(1);
  } else {
    lists[name] = [0];
  }
}
console.log(lists, lists["none"], typeof lists["none"]);
const flags: Record<string, boolean> = { on: true };
const labels: Record<string, string> = {};
console.log(flags["off"], flags["off"] ? "y" : "n", !flags["off"], labels["x"] ?? "dflt");
console.log(String(flags["off"]), `${labels["x"]}`, [flags["off"], counts["q"]]);

// Variables declared without a value are `undefined` until assigned.
let unsetNum: number;
let unsetBool: boolean;
let unsetStr: string;
function readUnset(): string {
  return `${unsetNum} ${unsetBool} ${unsetStr} ${typeof unsetNum} ${unsetNum + 1}`;
}
console.log(readUnset());
unsetNum = 1;
unsetBool = true;
unsetStr = "a";
console.log(readUnset());
function viaClosure(): string {
  let y: number;
  const read = (): number => y;
  const before = read();
  y = 2;
  return before + " " + read();
}
console.log(viaClosure());
