class Box<T, U = T> {
  constructor(public a: T, public b: U) {}
}
const x = new Box<i32, i32, i32>(1, 2, 3);
function id<T>(v: T): T {
  return v;
}
const f = id;
interface Mapper {
  map<U>(g: (x: i32) => U): U[];
}
class NoMap implements Mapper {}
class OneParam {
  static count<T>(v: T): T {
    return v;
  }
}
const g = id<i32, string>;
