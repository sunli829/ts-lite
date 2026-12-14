// A namespace with values must come after the function or class it merges
// with (TS2434).
export {};

namespace late {
  export const x = 1;
}
function late(): void {}

namespace Later {
  export function make(): number {
    return 1;
  }
}
class Later {}

// Namespace members may not repeat static or enum member names (TS2300).
class C {
  static x = 1;
  static f(): void {}
}
namespace C {
  export const x = 2;
  export function f(): void {}
  export const y = 3;
}
enum E {
  A,
}
namespace E {
  export const A = 5;
}
