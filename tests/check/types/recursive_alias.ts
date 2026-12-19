// Union and array aliases may refer to themselves; other aliases may not.
type Json = string | number | boolean | null | Json[] | { [k: string]: Json };
const ok: Json = { a: [1, "x", { b: null }] };
const bad: Json = undefined;
const f: Json = () => 1;
const n: number = ok;
let p: Json[] = [new Map<string, number>()];
type Self = Self;
type Arr = Arr[];
type A = string | A;
type Tree<T> = T | Tree<T>[];
