const xs = [3, 1, 2];
console.log(xs.map((x) => x * 2), xs.filter((x) => x > 1), xs.reduce((a, b) => a + b), xs.reduce((a, b) => a + b, 10));
console.log(xs.reduce((acc, x) => acc + x, ""), xs.reduceRight((a, b) => a + "" + b, ""), [1, 2, 3].reduceRight((a, b) => a - b));
console.log([3, 1, 10, 2].sort(), [3, 1, 10, 2].sort((a, b) => a - b), ["b", "a"].sort(undefined));
console.log(xs.indexOf(1), xs.lastIndexOf(3), xs.includes(2), [NaN].includes(NaN), xs.join("-"), xs.toString(), xs.slice(1), xs.at(-1));
console.log(xs.find((x) => x > 1), xs.findIndex((x) => x > 5), xs.findLast((x) => x > 0), xs.some((x) => x > 2), xs.every((x) => x > 0));
const ys = [1, 2, 3, 4, 5];
console.log(ys.splice(1, 2), ys, ys.splice(2), ys, [1, 2].concat([3], 4), [[1], [2, 3]].flat(), xs.flatMap((x) => [x, x]));
const zs = [1, 2]; zs.unshift(0); console.log(zs, zs.shift(), zs.reverse(), new Array<number>(3).fill(7), Array.of(1, 2), Array.from({ length: 2 }, (_, i) => i));
xs.forEach((x, i) => console.log(i, x));
try { ([] as number[]).reduce((a: number, b: number) => a + b); } catch (e) { console.log((e as Error).message); }
for (const k in xs) console.log(k);
console.log([1, 2, 3].lastIndexOf(3, NaN), [1, 2, 3].at(NaN));
