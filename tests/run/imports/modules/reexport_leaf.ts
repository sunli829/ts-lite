const internal = 10;
const shadowed = 999;

function double(x: number): number {
  return x * 2;
}

class Box {
  constructor(public v: number) {}
}

interface Pair {
  a: number;
  b: number;
}

enum Color {
  Red = 1,
  Blue = 2,
}

export { internal as shadowed, double as twice, Box as Container, Color as Shade };
export type { Pair as Duo };

export function getLocalShadowed(): number {
  return shadowed;
}

export default function (x: number): number {
  return x + 100;
}
