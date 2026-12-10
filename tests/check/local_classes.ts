function f(): number {
  const base = 10;
  class A {
    get(): number {
      return base;
    }
  }
  return new A().get();
}
const B = class {};
const x = B;
