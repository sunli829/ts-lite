// Namespaces.

namespace Geometry {
  export const unit = 1;
  let created = 0;
  export interface Point {
    x: number;
    y: number;
  }
  export class Vec implements Point {
    constructor(
      public x: number,
      public y: number,
    ) {
      created++;
    }
    static zero(): Vec {
      return new Vec(0, 0);
    }
    len(): number {
      return Math2.hypot(this.x, this.y);
    }
  }
  export function count(): number {
    return created;
  }
  export namespace Math2 {
    export function hypot(a: number, b: number): number {
      return sqrt(a * a + b * b) * unit;
    }
    function sqrt(v: number): number {
      let r = v;
      for (let i = 0; i < 30; i++) r = (r + v / r) / 2;
      return r;
    }
  }
  export enum Axis {
    X,
    Y,
  }
  export type P2 = Point;
  print("init " + unit);
}

namespace Util.Strings {
  export function shout(s: string): string {
    return s + "!";
  }
}

const v = new Geometry.Vec(3, 4);
print("" + v.len() + " " + Geometry.count());
const p: Geometry.Point = Geometry.Vec.zero();
print("" + p.x + " " + Geometry.count() + " " + Geometry.unit);
print("" + Geometry.Math2.hypot(6, 8) + " " + Geometry.Axis.Y);
print(Util.Strings.shout("hey"));
if (v instanceof Geometry.Vec) print("vec");
let a: Geometry.Axis = Geometry.Axis.X;
print("" + a);
const p2: Geometry.P2 = { x: 1, y: 2 };
print("" + p2.y);
