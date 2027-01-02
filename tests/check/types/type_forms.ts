// What arrays with fixed elements or properties, merged literals and optional properties still refuse, as tsc does.
type Key = [string, ...unknown[]];
const a: Key = [1, 2];
const b: Key = [];
const u: unknown[] = ["a"];
const c: Key = u;
const d: Key = ["a"];
d[0] = 5;
const n: string[] & { id: number } = ["a"];
const f: [number, ...unknown[]] = ["x", 1] as [string, number];
const mixed = () => [{ x: 1 }, { z: 2 }];
const g: (string | { y: number })[] = mixed();
const h: { x: number }[] = mixed();
const i: (string | { x: string })[] = mixed();
const maybe: { x: number | undefined } = { x: 1 };
const j: number[] = Object.values(maybe);
export {};
