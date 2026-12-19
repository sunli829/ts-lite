// Intersection types: object types and interfaces merge; a class or a
// union in an intersection is not supported yet; distinct primitives have
// no common value.
interface Named {
  name: string;
}
interface Aged {
  age: number;
}
type Person = Named & Aged;
const ok: Person = { name: "a", age: 1 };
const missing: Person = { name: "a" };
class C {
  x = 1;
}
type WithClass = C & Named;
type Impossible = string & number;
const nothing: Impossible = "s";
