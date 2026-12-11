function f(): number {
  let base = 10;
  class A {
    get(): number {
      return base;
    }
  }
  base = 11;
  return new A().get();
}
const B = class {};
const x = B;
