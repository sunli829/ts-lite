// Literal types, discriminated unions, tuples and type operators.

interface Circle {
  kind: "circle";
  r: number;
}
interface Square {
  kind: "square";
  side: number;
}
type Rect = { kind: "rect"; w: number; h: number };
type Shape = Circle | Square | Rect;

function area(s: Shape): number {
  if (s.kind === "circle") return 3 * s.r * s.r;
  if (s.kind !== "square") return s.w * s.h;
  return s.side * s.side;
}
function name(s: Shape): string {
  switch (s.kind) {
    case "circle":
      return "circle " + s.r;
    case "square":
      return "square " + s.side;
    default:
      return s.kind;
  }
}
const shapes: Shape[] = [
  { kind: "circle", r: 2 },
  { kind: "square", side: 3 },
  { kind: "rect", w: 2, h: 5 },
];
for (const s of shapes) print("" + area(s) + " " + name(s) + " " + s.kind);

// Classes with literal discriminants.
class Ok {
  readonly tag: "ok" = "ok";
  constructor(public value: number) {}
}
class Err {
  readonly tag: "err" = "err";
  constructor(public message: string) {}
}
function show(r: Ok | Err): string {
  return r.tag === "ok" ? "value " + r.value : "error " + r.message;
}
print(show(new Ok(1)) + "; " + show(new Err("bad")));

// Literal types erase to their base types.
type Dir = "up" | "down";
let d: Dir = "up";
const flag = true as const;
d = "down";
print(d + " " + flag);

// Tuples.
function divmod(a: number, b: number): [number, number] {
  return [a / b, a % b];
}
const qr = divmod(17, 5);
const [q, r] = divmod(9, 4);
print("" + qr[0] + " " + qr[1] + " " + q + " " + r);
const pair: [string, number] = ["x", 1];
print(pair[0] + pair[1]);

// Type operators.
interface User {
  id: number;
  name: string;
  email: string | null;
}
type UserId = User["id"];
type Keys = keyof User;
type Preview = Pick<User, "id" | "name">;
type NoEmail = Omit<User, "email">;
type Draft = Partial<User>;
type Named = { name: string; age: number };
type Mapped = { [K in keyof Preview]: string };
type IsStr<T> = T extends string ? "yes" : "no";
type Flags = Record<"a" | "b", boolean>;
const id: UserId = 7;
const k: Keys = "name";
const p: Preview = { id: 1, name: "ann" };
const ne: NoEmail = { id: 2, name: "bob" };
const dr: Draft = { name: "cy" };
const nm: Named = { name: "dee", age: 30 };
const mp: Mapped = { id: "1", name: "n" };
const yes: IsStr<string> = "yes";
const defaultUser = { id: 0, name: "", email: null };
let copy: typeof id = 3;
print("" + id + " " + k + " " + p.name + " " + ne.id + " " + dr.id + " " + nm.age + " " + mp.id + " " + yes + " " + copy);
type R = ReturnType<typeof divmod>;
const rr: R = [1, 2];
print("" + rr[1]);
