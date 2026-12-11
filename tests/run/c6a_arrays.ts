console.log(Array.isArray([1]), Array.from({ length: 3 }, (_, i) => i * 2).join(","), new Array(3).fill(0).join(","), Array.of(1, 2).length);
function flat(x: number | number[]): number {
  if (Array.isArray(x)) return x.length;
  return x;
}
console.log(flat([1, 2, 3]), flat(7), Array.isArray("s"));
const u: unknown = [1];
console.log(Array.isArray(u));
console.log(Array.from([1, 2, 3], (x) => x * x).join(), Array.from("ab").join("-"), Array.from(new Set([1, 1, 2])).length);
const z = new Array<number>(2);
console.log(z.length, new Array<string>(2).fill("x").join(""), Array.from({ length: 2 }).length);
const strs: string[] = new Array("a", "b");
console.log(strs.join(), Array.of<number>().length);
