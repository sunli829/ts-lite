// Intersection types: object types and interfaces merge; a class with
// object types of properties is the class with extra properties (read by
// name, design doc 11.17); a class with methods or a union is not
// supported yet; distinct primitives have no common value.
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
interface Greets {
  greet(): string;
}
type WithMethods = C & Greets;
type Impossible = string & number;
const nothing: Impossible = "s";
