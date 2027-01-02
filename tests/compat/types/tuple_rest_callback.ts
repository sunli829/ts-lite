// nsh-core/nshs#64
const hit = ([path]: readonly [string, ...unknown[]]): boolean => path.startsWith("a");
const all: [string, number, boolean][] = [["ab", 1, true]];
console.log(all.some(hit));
