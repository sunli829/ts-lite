class Box<T, U = T> {
  constructor(public a: T, public b: U) {}
}
const x = new Box<number, number, number>(1, 2, 3);
function id<T>(v: T): T {
  return v;
}
const f = id;
interface Mapper {
  map<U>(g: (x: number) => U): U[];
}
class NoMap implements Mapper {}
class OneParam {
  static count<T>(v: T): T {
    return v;
  }
}
const g = id<number, string>;
