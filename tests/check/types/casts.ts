// Errors of `as`.
class A {}
const x: number = 1.5;
const i = x as i32;
const s = "s" as A;
const t = 1 satisfies string;
