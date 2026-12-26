class A {
  id<T>(x: T): T {
    return x;
  }
  plain(x: number): number {
    return x;
  }
  bounded<T extends string>(x: T): T {
    return x;
  }
}
class B extends A {
  plain<T>(x: T): number {
    return 1;
  }
}
const a = new A();
a.id<number, string>(1);
a.plain<number>(1);
a.bounded<number>(1);
const n: string = a.id(5);
