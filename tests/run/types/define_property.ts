// Object.defineProperty puts properties into an object's dynamic area.
let dark = true;
type Palette = Record<"background" | "text", string>;
const darkP: Palette = { background: "black", text: "white" };
const lightP: Palette = { background: "white", text: "black" };

function themed<T extends object>(d: T, l: T): T {
  const out = {} as T;
  for (const key of Object.keys(d) as (keyof T)[]) {
    Object.defineProperty(out, key, { enumerable: true, get: () => (dark ? d : l)[key] });
  }
  return out;
}

interface Colors {
  background: string;
  text: string;
}
const colors: Colors = themed(darkP, lightP);
console.log(colors.background, colors.text);
dark = false;
console.log(colors.background, colors.text);

// Data property on an empty object, read through an object type.
const o = {};
Object.defineProperty(o, "x", { value: 5, enumerable: true });
console.log((o as { x: number }).x);

// Getter and setter on a class instance.
class Box {
  v = 1;
}
const b = new Box();
let stored = 10;
Object.defineProperty(b, "twice", {
  get: () => stored * 2,
  set: (n: number) => {
    stored = n;
  },
});
const bt = b as Box & { twice?: number };
console.log(bt.twice);
bt.twice = 21;
console.log(stored, bt.twice);

// Several properties at once.
const p = {};
Object.defineProperties(p, { a: { value: "A" }, b: { value: "B" } });
const pa = p as { a: string; b: string };
console.log(pa.a + pa.b);

// A declared field cannot be redefined.
try {
  Object.defineProperty(b, "v", { value: 2 });
} catch (e) {
  console.log(e instanceof TypeError);
}
