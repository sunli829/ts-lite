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
function g(): void {
  const k = 1;
  class Cap {
    get(): number {
      return k;
    }
  }
  const x = Cap;
}
