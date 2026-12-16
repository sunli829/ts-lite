class A {
  f(x: number): void {}
  g(): number {
    return 1;
  }
}
class B extends A {
  f(x: string): void {}
}
class C extends A {
  f(x: number, y: string): void {}
  g(): string {
    return "";
  }
}
