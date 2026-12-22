// The result of a call of ambient overloads has the overload's return
// type (also a union), not the implementation's `never`.
type Elem = { k: number } | string;
declare function f(p: number): Elem;
declare function f(p: string): Elem;
const a: boolean = f(1);
declare function g(p: number): number | string;
declare function g(p: string): number | string;
const b: boolean = g("x");
