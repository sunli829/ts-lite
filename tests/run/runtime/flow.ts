// What the whole program's flow of values settles at compile time must stay
// what JavaScript does: objects written by name, through interfaces and by
// `Object.defineProperty`, made by `JSON.parse` and casts, and values told
// apart by type tests.

interface Named {
  name: string;
  note?: string;
  run?: () => string;
}

// ----- written by a computed name, as `any` -----

const plain: Named = { name: "plain" };
const keys = ["name", "note"];
const asAny: any = plain;
for (const k of keys) asAny[k] = k + "!";
console.log(plain.name, plain.note);

class Holder {
  item: { say(): string } = { say: () => "first" };
  count = 1;
}
const holder = new Holder();
console.log(holder.item.say());
const holderAny: any = holder;
for (const k of ["item"]) holderAny[k] = { say: () => "second" };
console.log(holder.item.say(), holder.count);

// ----- a lacking optional property, added later -----

class Bare { name = "bare"; }
const bare: Named = new Bare();
console.log(bare.note, bare.run === undefined);
Object.defineProperty(bare, "note", { get: () => "defined", enumerable: true });
console.log(bare.note);
const bare2: Named = new Bare();
const bare2Any: any = bare2;
const more: any = { note: "assigned" };
for (const k of Object.keys(more)) bare2Any[k] = more[k];
console.log(bare2.note);

// ----- made by the runtime -----

interface Noted {
  name: string;
  note?: string;
}
const parsed: Named = JSON.parse<Noted>('{"name":"parsed","note":"json"}');
const literal: Named = { name: "literal" };
for (const n of [parsed, literal]) console.log(n.name, n.note);
const pair = JSON.parse<any>('[{"name":"a"},{"name":"b","note":"n"}]') as [Named, Named];
console.log(pair[0].name, pair[0].note, pair[1].name, pair[1].note);

// ----- given to a dictionary, and back -----

const table: any = { a: { hi: () => "a" }, b: { hi: () => "b" } };
const dict = table as Record<string, { hi(): string }>;
for (const k of Object.keys(dict)) console.log(k, dict[k].hi());
const registry: Record<string, any> = {};
registry["x"] = new Holder();
(registry["x"] as Holder).item = { say: () => "from the dictionary" };
console.log((registry["x"] as Holder).item.say());

// ----- through an interface, on objects of unknown classes -----

interface Slot {
  value: { text: string } | undefined;
}
class SlotA implements Slot {
  value: { text: string } | undefined = undefined;
}
class SlotB implements Slot {
  pad = 0;
  value: { text: string } | undefined = { text: "b" };
}
const slots: any[] = [new SlotA(), new SlotB(), { value: { text: "c" } }];
const known = new SlotA();
slots.push(known);
console.log(known.value === undefined);
for (const s of slots) (s as Slot).value = { text: "set " + ((s as Slot).value?.text ?? "none") };
console.log(slots.map((s) => (s as Slot).value!.text).join(", "), known.value!.text);

// ----- a value or a function -----

type Live<T> = T | (() => T);
const read = <T,>(v: Live<T>): T => (typeof v === "function" ? (v as () => T)() : v);
const style = { width: 1, label: "s" };
console.log(read(style).width, read(() => ({ width: 2, label: "f" })).width, read("text"), read(() => 5));
const later: Live<Named | undefined>[] = [undefined, { name: "v" }, () => undefined, () => ({ name: "c", note: "d" })];
console.log(later.map((l) => { const v = read(l); return v ? `${v.name}/${v.note}` : "-"; }).join(" "));

// ----- type tests, in loops and of variables assigned again -----

type Mixed = string | number | boolean | null | undefined | (() => string) | Holder | Named | string[];
function kind(v: Mixed): string {
  if (v === null) return "null";
  if (v === undefined) return "undefined";
  if (typeof v === "string") return "string " + v.length;
  if (typeof v === "number") return "number " + (v + 1);
  if (typeof v === "boolean") return "boolean " + !v;
  if (typeof v === "function") return "function " + v();
  if (Array.isArray(v)) return "array " + v.join("+");
  if (v instanceof Holder) return "holder " + v.count;
  return "named " + v.name;
}
const mixed: Mixed[] = ["abc", 1, 1.5, true, false, null, undefined, () => "r", new Holder(), { name: "m" }, ["p", "q"]];
for (const m of mixed) console.log(kind(m));

let cur: Mixed = "start";
let steps = "";
for (let i = 0; i < 6; i++) {
  if (typeof cur === "string") {
    steps += "s";
    cur = i % 2 ? 1 : () => "again";
  } else if (typeof cur === "function") {
    steps += "f" + cur().length;
    cur = 2;
  } else {
    steps += "o";
    cur = "back";
  }
}
console.log(steps);

function unwrap(v: any): string {
  while (typeof v === "function") v = v();
  return typeof v === "object" && v !== null ? Object.keys(v).join() : String(v);
}
console.log(unwrap(() => () => "deep"), unwrap(() => ({ k: 1, j: 2 })), unwrap(null), unwrap(3));

// ----- classes, and what a cast refuses -----

class Animal {
  constructor(public name: string) {}
  sound(): string { return "..."; }
}
class Dog extends Animal { sound(): string { return "woof"; } }
class Puppy extends Dog { sound(): string { return "yip"; } }
class Cat extends Animal { sound(): string { return "meow"; } }
const makers: Record<string, new (n: string) => Animal> = { dog: Dog, puppy: Puppy, cat: Cat };
const zoo: Animal[] = Object.keys(makers).map((k) => new makers[k](k));
for (const a of zoo) console.log(a.name, a.sound(), a instanceof Dog ? "dog" : "other", a instanceof Animal);

// ----- closures kept by unknown code, thrown objects, generators -----

const callbacks: any = { list: [] as any[] };
const seen: string[] = [];
function listen(f: (n: Named) => void) { callbacks.list.push(f); }
listen((n) => seen.push(n.name + (n.note ?? "")));
listen((n) => { n.note = "changed"; });
for (const f of callbacks.list) f({ name: "event" });
const shared: Named = { name: "shared" };
for (const f of callbacks.list) f(shared);
console.log(seen.join(), shared.note);

class Fail extends Error {
  constructor(message: string, readonly retry: () => string) { super(message); }
}
function attempt(f: () => void): string {
  try { f(); return "fine"; } catch (e) {
    if (e instanceof Fail) return e.message + " " + e.retry();
    return (e as Error).message;
  }
}
console.log(attempt(() => { throw new Fail("no", () => "retried"); }), attempt(() => { throw new Error("plain"); }), attempt(() => {}));

function* items(): Generator<Named | (() => Named)> {
  yield { name: "g1" };
  yield () => ({ name: "g2", note: "lazy" });
}
for (const i of items()) { const n = read(i); console.log(n.name, n.note); }

async function main() {
  const got = await Promise.all([Promise.resolve<Named>({ name: "p1" }), new Promise<Named>((r) => r({ name: "p2", run: () => "run" }))]);
  for (const g of got) console.log(g.name, g.run?.());
}
main();

interface TextSlot { value: string }
interface HasName { name(): string }
interface Choice<T> { label: string; value: T }
type LiveValue<T> = T | (() => T);
interface Look { color?: string; size?: number }
function callName<T extends HasName>(x: T): string { return x.name(); }
function twice<T extends HasName>(x: T): string { return callName(x) + callName(x); }
class P implements HasName { name() { return "P"; } }
class Q implements HasName { name() { return "Q"; } }
class Beast { constructor(public name: string) {} sound() { return this.name + "?"; } }
class Hound extends Beast { sound() { return this.name + "!"; } }

// Accessors with the same code, each calling what its own object holds.
{
  const log: string[] = [];
  const slot = (name: string): TextSlot => ({
    get value() { return name; },
    set value(v: string) { log.push(`${name}=${v}`); },
  });
  const other = (): TextSlot => ({
    get value() { return "other"; },
    set value(v: string) { log.push("other:" + v); },
  });
  const third = { get value() { return "third"; }, set value(v: string) { log.push("third:" + v); } };
  const a = slot("a");
  const b = other();
  a.value = "1";
  b.value = "2";
  third.value = "3";
  const show = (s: TextSlot) => s.value;
  console.log(a.value, b.value, third.value, show(a), show(b), show(third), log.join());
}

// Generic functions of the same source, each instance calling its own.
{
  console.log(callName(new P()), callName(new Q()), twice(new P()), twice(new Q()));
}

// Options whose literal types differ, read through a common type.
{
  const pick = <T extends string>(all: Choice<T>[], v: T): string => {
    for (const c of all) if (c.value === v) return c.label;
    return "none";
  };
  const sides = [{ label: "Buy", value: "buy" }, { label: "Sell", value: "sell" }] as const;
  console.log(pick<"buy" | "sell">([...sides], "sell"));
  const opts: Choice<"x" | "y" | undefined>[] = [{ label: "X", value: "x" }, { label: "U", value: undefined }];
  console.log(opts.map((o) => o.label + ":" + String(o.value)).join());
}

// `typeof` of functions, objects with a call, classes and `null`.
{
  const read = <T,>(v: LiveValue<T>): T => (typeof v === "function" ? (v as () => T)() : (v as T));
  const looks: LiveValue<Look>[] = [{ color: "red" }, () => ({ color: "blue", size: 2 }), { size: 3 }];
  console.log(looks.map((l) => { const s = read(l); return `${s.color}/${s.size}`; }).join());
  const kinds: unknown[] = [null, undefined, "s", 1, true, [1], {}, () => 1, class K {}];
  console.log(kinds.map((k) => (typeof k === "object" ? "o" : typeof k === "function" ? "f" : "-")).join(""));
  const none = (v: string | null): string => (typeof v === "object" ? "null" : v);
  console.log(none(null), none("text"));
}

// Arrays reached only through `any`, written through their static types.
{
  const store: Record<string, unknown> = {};
  const dogs: Hound[] = [new Hound("rex")];
  const animals: Beast[] = [new Beast("cat")];
  const names: string[] = ["n"];
  store["dogs"] = dogs;
  store["animals"] = animals;
  store["names"] = names;
  const key = ["dogs", "animals", "names"];
  (store[key[1]] as Beast[]).push(new Hound("fido"));
  (store[key[0]] as Hound[]).push(new Hound("ace"));
  (store[key[2]] as string[])[0] = "changed";
  console.log(dogs.map((d) => d.sound()).join(), animals.map((d) => d.sound()).join(), names.join());
  const held = { list: animals };
  store["held"] = held;
  (store["held"] as { list: Beast[] }).list = [new Hound("new")];
  console.log(held.list.length, held.list[0].sound());
}

// `length` of arrays through an interface.
{
  const size = (x: { length: number }): number => x.length + 0.5;
  const long = (x: { readonly length: number }): number => x.length;
  console.log(size([1, 2, 3]), size(["a"]), long([1, 2]), long("four"));
}
