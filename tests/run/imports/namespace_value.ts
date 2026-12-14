// A namespace used as a value is an object of the values it exports.
export {};

namespace Geo {
  export const unit = 10;
  export let count = 1;
  export function area(r: number): number {
    return Math.PI * r * r;
  }
  export class P {
    constructor(public x: number) {}
  }
  export namespace Inner {
    export const deep = "d";
  }
  const hidden = 5;
  export function peek(): number {
    return hidden;
  }
  export interface Shape {
    k: number;
  }
}

const g = Geo;
print(`${g.unit} ${g.count} ${g.area(1).toFixed(2)} ${new g.P(3).x} ${g.Inner.deep} ${g.peek()}`);

// `Math` is the standard library's namespace.
const m = Math;
print(`${m.sqrt(16)} ${m.PI} ${m.max(1, 9, 4)} ${[4, 9].map((x) => m.sqrt(x)).join(",")}`);

// Passed where an object type is expected: only the members it has.
function use(o: { area(r: number): number; unit: number }): number {
  return o.area(2) + o.unit;
}
print(`${use(Geo).toFixed(1)} ${typeof Geo} ${typeof Math}`);
