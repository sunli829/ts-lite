// Errors of `as`: it never converts or checks (design doc 11.14).
class A {}
class B extends A {}
const x: number = 1.5;
const i = x as i32;
const s = "s" as A;
const t = 1 satisfies string;
const down = new A() as B;
const u: unknown = 1;
const n = u as number;
const boxed = x as unknown;
const arr: number[] = [1, 2];
const tup = arr as [number, number];
const wide = "a" as "a" | "b";
const str: string = "a";
const narrow = str as "a" | "b";
const choice = (Math.random() > 2 ? "a" : 1) as string;
