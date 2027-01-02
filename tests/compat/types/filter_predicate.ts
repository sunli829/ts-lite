// nsh-core/nshs#63
type MenuItem = { label: string; submenu?: readonly Item[] } | { type: "separator" };
type Item = MenuItem | null | undefined | false;
const isRule = (i: MenuItem | undefined): boolean => i !== undefined && "type" in i;
const items: readonly Item[] = [{ label: "a" }, false, { type: "separator" }, null];
const there = items.filter((i): i is MenuItem => !!i);
console.log(there.map((i) => isRule(i)).join(), isRule(there[5]));

type M = { a: string } | { b: number };
type It = M | null | false;
const xs: It[] = [{ a: "1" }, null, { b: 2 }, false];
const isM = (i: It): i is M => !!i;
console.log(xs.filter(isM).length, xs.find((i): i is M => !!i));
export {};
