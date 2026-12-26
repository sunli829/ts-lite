// Type forms common in declaration files: interfaces extending type aliases
// and utility types, `void` and `never` in unions, `PromiseLike`, and
// derived ambient classes.
type Base = { id: number; name: string; secret: string };
interface Public extends Omit<Base, "secret"> {
  shown: boolean;
}
type Extra = { tag: string };
interface Tagged extends Extra, Partial<Base> {}
const p: Public = { id: 1, name: "a", shown: true };
const t: Tagged = { tag: "x", id: 2 };
console.log(p.id, p.name, p.shown, t.tag, t.id, t.name);

type Callback = () => void | Promise<void>;
const cbs: Callback[] = [() => {}, async () => {}];
console.log(cbs.length);
type OnlyStr = string | never;
const s: OnlyStr = "s";
console.log(s);

async function later(x: PromiseLike<number>): Promise<number> {
  return (await x) + 1;
}
later(Promise.resolve(1)).then((v) => console.log(v));

declare class Animal {
  constructor(name: string);
  readonly name: string;
  #private;
}
declare class Dog extends Animal {
  constructor(name: string, breed: string);
  bark(): string;
}
try {
  new Dog("d", "b");
} catch (e) {
  console.log(e instanceof Error ? e.message : "?");
}
