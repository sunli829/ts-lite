// Declaration merging of a namespace with a function, class or enum of the
// same name.
import { greet as hello, Box } from "./modules/merged_lib";

function greet(name: string): string {
  return "hi " + name;
}
namespace greet {
  export const prefix = "P";
  export function loud(n: string): string {
    return greet(n).toUpperCase();
  }
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
  static unit(): Point {
    return new Point(1, 1);
  }
}
namespace Point {
  export const origin = new Point(0, 0);
  export function of(x: number): Point {
    return new Point(x, x);
  }
  export interface Like {
    x: number;
  }
}

enum Color {
  Red,
  Green,
}
namespace Color {
  export function name(c: Color): string {
    return c === Color.Red ? "red" : "green";
  }
}

// A namespace with only types may come first.
namespace onlyTypes {
  export interface T {
    a: number;
  }
}
function onlyTypes(): number {
  return 1;
}

function id<T>(x: T): T {
  return x;
}
namespace id {
  export const tag = "id";
}

print(`${greet("a")} ${greet.prefix} ${greet.loud("b")}`);
const g = greet;
print(g("z"));
print(`${Point.origin.x} ${Point.of(3).y} ${Point.unit().x}`);
const l: Point.Like = { x: 5 };
print(`${l.x}`);
print(`${Color.name(Color.Green)} ${Color.Red}`);
const t: onlyTypes.T = { a: onlyTypes() };
print(`${t.a} ${id(5)} ${id.tag}`);

// Merged declarations imported from another module.
print(`${hello("x")} ${hello.prefix}`);
print(`${Box.count} ${Box.make().v} ${new Box.Inner().w} ${Box.wrap("s").v}`);
const p: Box.Pair = [1, 2];
print(`${p[1]}`);
