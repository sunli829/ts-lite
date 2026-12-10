interface User {
  id: number;
  name: string;
}
type A = Pick<User, "nope">;
type B = { a: number } & { a: string };
type C = User["missing"];
function f(): void {
  const local = 1;
  let x: typeof local = 2;
}
const t: [number, string] = [1, "a"];
const bad = t[2];
const [p, q, r] = t;
type D = { [K in string]: number };
interface Circle {
  kind: "circle";
  r: number;
}
interface Square {
  kind: "square";
  side: number;
}
function g(s: Circle | Square): number {
  if (s.kind === "circle") return s.side;
  return s.r;
}
