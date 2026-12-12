// Mapped type key remapping (`as`), empty tuple `[]`, indexed access,
// variance annotations, `as const` tuple inference, and exported generic fn.

interface User {
  id: number;
  name: string;
  secret: string;
}

type Getters<T> = {
  [K in keyof T as `get${Capitalize<K>}`]: () => T[K];
};

type PublicOnly<T> = {
  [K in keyof T as K extends "secret" ? never : K]: T[K];
};

type StringFields<T> = {
  [K in keyof T as T[K] extends string ? K : never]: T[K];
};

const g: Getters<User> = {
  getId: () => 42,
  getName: () => "alice",
  getSecret: () => "shh",
};
print(g.getName() + ":" + g.getId());

const pub: PublicOnly<User> = { id: 1, name: "bob" };
print(pub.name + ":" + pub.id);

const strs: StringFields<User> = { name: "carol", secret: "x" };
print(strs.name + ":" + strs.secret);

// Empty tuple `[]`
type Empty = [];
const e: Empty = [];
type WithEmpty = [string, ...Empty, number];
const we: WithEmpty = ["hi", 7];
type NoParams = Parameters<() => void>;
const np: NoParams = [];
print("empty:" + e.length + ":" + np.length + ":" + we[0] + ":" + we[1]);

// Indexed access types
interface A { kind: "a"; v: number }
interface B { kind: "b"; v: string }
type UnionV = (A | B)["v"];
type ArrElem = number[][0];
type StrChar = string[number];
type DictVal = Record<string, boolean>["anything"];
type TuplePick = [string, number][0 | 1];
const uv: UnionV = "ok";
const ae: ArrElem = 99;
const sc: StrChar = "z";
const dv: DictVal = true;
const tp: TuplePick = 12;
print("idx:" + uv + ":" + ae + ":" + sc + ":" + dv + ":" + tp);

// Variance & const type parameter modifiers
interface Box<out T> {
  readonly value: T;
}
type Sink<in T> = (x: T) => void;
class Cell<in out T> {
  constructor(public v: T) {}
}
function keep<const T>(x: T): T {
  return x;
}
const b: Box<number> = { value: 5 };
const c = new Cell<string>("cell");
let sunk = "";
const sink: Sink<string> = (s) => { sunk = s; };
sink("done");
print("var:" + b.value + ":" + c.v + ":" + sunk + ":" + keep("k"));

// `as const` tuple inference (including nested)
const pair = ["hello", 42] as const;
const nested = { tag: "ok", items: [10, "ten"] } as const;
const emptyConst = [] as const;
print("const:" + pair[0].toUpperCase() + ":" + (pair[1] + 1) + ":" + nested.items[0] + ":" + nested.items[1] + ":" + emptyConst.length);

// Exported generic function in entry module
export function identity<T>(x: T): T {
  return x;
}
print("gen:" + identity(123) + ":" + identity("abc"));
