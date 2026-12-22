function id<T>(x: T): T {
  return x;
}
id<number, number>(1);
function needs<T extends string>(x: T): T {
  return x;
}
needs(1);
function noInfer<T>(): T[] {
  return [];
}
noInfer();
class Box<T> {
  constructor(public v: T) {}
}
const b: Box = new Box(1);
const n: Box<string> = new Box(1);
class Plain {}
const p = new Plain<number>();
