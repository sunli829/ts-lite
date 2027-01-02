// What a generator returns does not matter to an iterable; what it yields does.
function* g(): Generator<string, number> { yield "a"; return 1; }
const numbers: Iterable<number> = g();
const iterator: Iterator<number> = g();
const given: { value: number } = { value: 1 };
const other: { value: any; more: number } = given;
// (And to who calls it itself.)
const ends: () => Generator<string, void> = g;
const named: { steps: () => Generator<string> } = { steps: g };
