const s = <number>"text";
interface Named { name: string }
interface Aged { age: number }
interface Person extends Named, Aged {}
const partial: Person = { name: "x" };
class Shape {
  isBox(): this is Box {
    return this instanceof Box;
  }
}
class Box extends Shape {
  w = 1;
}
const sh = new Shape();
const w: number = sh.w;
let e = 2;
e **= "3";
