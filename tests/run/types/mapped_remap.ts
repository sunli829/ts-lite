// Key remapping in mapped types with template literal and intrinsic string types.
type Ev = "click" | "key";
type Handler = `on${Capitalize<Ev>}`;
const h: Handler = "onClick";
type Getters<T> = { [K in keyof T as `get${Capitalize<string & K>}`]: () => T[K] };
type G = Getters<{ name: string; age: number }>;
const g: G = { getName: () => "n", getAge: () => 3 };
type Setters<T> = { [K in keyof T & string as `set${Capitalize<K>}`]: (v: T[K]) => void };
const st: Setters<{ x: number }> = { setX: (v) => console.log("set", v) };
st.setX(4);
type Flags<T> = { [K in keyof T]: boolean };
const fl: Flags<{ a: string; b: number }> = { a: true, b: false };
type Loud<S extends string> = `${Uppercase<S>}!`;
const loud: Loud<"hey"> = "HEY!";
console.log(h, g.getName(), g.getAge(), fl.a, loud);
