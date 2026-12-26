// Calls through `any` of one known function with a rest parameter, of
// functions with and without properties, and a conversion that never works.
const sum: any = (first: number, ...more: number[]): number =>
  more.reduce((a, b) => a + b, first);
console.log(sum(1), sum(1, 2), sum(1, 2, 3, 4));
const names: any = (...all: string[]): string => all.length + ":" + all.map((s) => s.toUpperCase()).join();
console.log(names(), names("a"), names("a", "b", "c"));
const mixed: any = (...all: unknown[]): string => all.map((v) => typeof v).join();
console.log(mixed(), mixed(1, "a", null, undefined, { x: 1 }));
interface P {
  x: number;
}
const points: any = (label: string, ...ps: P[]): string => label + ps.map((p) => p.x).join();
console.log(points("p"), points("p", { x: 1 }, { x: 2 }));
const kept: any = (...all: string[]): string[] => all;
const one = kept("a", "b") as string[];
one.push("c");
console.log(one.join(), [...one].reverse().join(), one.includes("b"));

const bare: any = (a: number): number => a;
console.log(bare.extra);
const given: any = (a: number): number => a;
given.extra = 5;
console.log(given.extra, given(2));
function extend(f: any, key: string): any {
  f[key] = key + "!";
  return f;
}
const computed: any = (): number => 1;
extend(computed, "extra");
console.log(computed.extra, computed.other);
function option(o: any): boolean {
  return o !== undefined && o !== null && o.initial !== undefined;
}
console.log(option(() => 1));

async function later(): Promise<number> {
  return 1;
}
later().then((v) => console.log("then", v));
