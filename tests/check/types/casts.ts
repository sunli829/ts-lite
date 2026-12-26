// Errors of `as`: it never converts (design doc 11.14); downcasts are
// checked at run time (see tests/run/types/as_downcast_checked.ts).
class A {}
class B extends A {}
const x: number = 1.5;
const i = x as number;
const s = "s" as A;
const t = 1 satisfies string;
const u: unknown = 1;
const boxed = x as unknown;
const arr: number[] = [1, 2];
const tup = arr as [number, number];
const wide = "a" as "a" | "b";
const str: string = "a";
const narrow = str as "a" | "b";
