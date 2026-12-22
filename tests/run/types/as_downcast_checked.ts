// `as` downcasts are checked at run time (a TypeError when the value is
// not of the type; TypeScript does not check).
class Animal { name = "a"; }
class Dog extends Animal { bark(): string { return "woof"; } }
function h(style: { height?: number | string }): number {
  return (style.height as number) + 1;
}
function u(data: unknown): string {
  return (data as string).toUpperCase();
}
function p(v: number | [number, number]): string {
  return Array.isArray(v) ? "pair" : String((v as number) * 2);
}
function pair(v: number | [number, number]): number {
  return (v as [number, number])[1];
}
const pets: Animal[] = [new Dog(), new Animal()];
console.log(h({ height: 4 }), u("hi"), p(3), pair([1, 2]), (pets[0] as Dog).bark());
const tries: (() => unknown)[] = [() => h({ height: "x" }), () => u(5), () => pair(3), () => (pets[1] as Dog).bark()];
for (const f of tries) {
  try { console.log(f()); } catch (e) { console.log(String(e)); }
}

// A function taking `undefined` given `any` rest arguments: each checked
// when passed (TypeScript does not check).
function later(handler: (...args: any[]) => void, ...args: any[]): void {
  handler(...args);
}
const takesNothing = (v: undefined) => console.log("nothing", v);
try {
  later(takesNothing, 7);
} catch (e) {
  console.log(String(e));
}
