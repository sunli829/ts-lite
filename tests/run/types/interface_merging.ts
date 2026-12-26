// Interfaces of one name in one scope merge (declaration merging).
interface A {
  x: number;
}
interface A {
  y: string;
}
const a: A = { x: 1, y: "s" };
console.log(a.x, a.y);

namespace N {
  export interface B {
    p: number;
  }
}
namespace N {
  export interface B {
    q: number;
  }
}
const b: N.B = { p: 1, q: 2 };
console.log(b.p + b.q);
