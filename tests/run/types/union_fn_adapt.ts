// Functions converted inside unions, literal types kept through rest
// destructuring and conditional expressions.
type Live<T> = T | (() => T);
function read<T>(v: Live<T> | undefined): T | undefined {
  return typeof v === "function" ? (v as () => T)() : v;
}

// A function for the function member of a union of another signature.
const g: () => boolean = () => true;
const s: boolean | (() => boolean | undefined) | undefined = g;
console.log(typeof s, read(s));

// A union with a function member to a union with another one.
let on = false;
const h: boolean | (() => boolean) | undefined = Math.random() < 2 ? () => on : true;
const s2: boolean | (() => boolean | undefined) | undefined = h;
on = true;
console.log(read(s2));
const h2: boolean | (() => boolean) | undefined = false;
const s3: boolean | (() => boolean | undefined) | undefined = h2;
console.log(read(s3));

// Assigned, and read back through the narrowed variable.
const five: () => number = () => 5;
let later: (() => number | undefined) | undefined;
later = five;
if (later) console.log(later());
const now: (() => number | undefined) | undefined = five;
if (now) console.log(now());

// Through an optional property.
interface Opts {
  size?: Live<"small" | "large" | undefined>;
  selected?: Live<boolean | undefined>;
}
const show = (o?: Opts) => `${read(o?.size) ?? "regular"} ${read(o?.selected) ?? false}`;
console.log(show({ selected: g }), show({ selected: h }), show({}));

// An object literal constant passed as the interface.
function toggle(props: { on: boolean }) {
  const look = { size: "small" as const, selected: () => props.on };
  return show(look);
}
console.log(toggle({ on: true }), toggle({ on: false }));

// Rest destructuring keeps the properties' types.
type Width = number | "auto";
function layout(o: { width: Width; height: number; name: string }) {
  const { name, ...rest } = o;
  const w: Width = rest.width;
  return `${name} ${w} ${rest.height}`;
}
console.log(layout({ width: "auto", height: 2, name: "box" }));

// A conditional expression of a literal union and its nullable form.
type Kind = "primary" | "secondary";
function pick(v: Kind | (() => Kind) | undefined): Kind | undefined {
  return typeof v === "function" ? v() : v;
}
const k: Kind | undefined = pick(() => "secondary");
console.log(pick("primary"), k, pick(undefined));
export {};
