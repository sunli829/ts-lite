const s = <number>"text";
type Named = { name: string };
type Aged = { age: number };
const partial: Named & Aged = { name: "x" };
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
