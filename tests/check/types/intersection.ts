// Intersection types are not supported (design doc 11.14): an interface
// extending both describes a value that has both shapes.
interface Named {
  name: string;
}
interface Aged {
  age: number;
}
type Person = Named & Aged;
