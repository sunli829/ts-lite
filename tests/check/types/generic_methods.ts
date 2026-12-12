class A {
  id<T>(x: T): T {
    return x;
  }
  plain(x: i32): i32 {
    return x;
  }
  bounded<T extends string>(x: T): T {
    return x;
  }
}
class B extends A {
  plain<T>(x: T): i32 {
    return 1;
  }
}
const a = new A();
a.id<i32, string>(1);
a.plain<i32>(1);
a.bounded<i32>(1);
const n: string = a.id(5);
