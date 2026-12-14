export function greet(n: string): string {
  return "hi " + n;
}
export namespace greet {
  export const prefix = "P";
}
export class Box<T> {
  constructor(public v: T) {}
  static count = 7;
  static make(): Box<number> {
    return new Box(1);
  }
}
export namespace Box {
  export class Inner {
    w = 9;
  }
  export function wrap<U>(u: U): Box<U> {
    return new Box(u);
  }
  export type Pair = [number, number];
}
