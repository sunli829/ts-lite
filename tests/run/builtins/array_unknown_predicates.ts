const xs = [1, 2, 3, 4];
console.log(xs.filter((x) => x > 2).join(), xs.filter((x) => x % 2).join(), xs.filter((x) => x > 2 ? { d: x } : null).length);
console.log(xs.find((x) => x > 2), xs.findIndex((x) => x - 1), xs.findLast((x) => x < 3 ? "y" : ""), xs.findLastIndex((x) => x > 9));
console.log(xs.some((x) => x > 3), xs.every((x) => x), [0, 1].every((x) => x), ["a", ""].filter((s) => s).length);
const ys: (string | null)[] = ["a", null, "b"];
const zs: string[] = ys.filter((y): y is string => y !== null);
console.log(zs.join("-"));
const lists = (["bullet", "ordered", "task"] as const)
  .map((kind) => ({ kind, found: kind === "task" ? null : { depth: kind.length } }))
  .filter((l) => l.found)
  .sort((a, b) => b.found!.depth - a.found!.depth);
console.log(lists.map((l) => l.kind).join());
