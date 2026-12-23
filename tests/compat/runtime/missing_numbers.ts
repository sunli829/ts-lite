// `null` / `undefined` held in `number` slots. (Arithmetic and ordering on
// `null` held this way give NaN / false, not those of 0: see
// docs/ts-differences.md.)
function nul(): number | null {
  return null;
}
function und(): number | undefined {
  return undefined;
}
const z = nul()!;
console.log(z === 0, z == null, z === null, z, `${z}`, String(z), typeof z, z ?? 5);
const w = und()!;
console.log(w + 1, w < 1, w >= 0, -w, Math.abs(w), Math.max(w, 1), w, w ?? 7, typeof w);
class P {
  v!: number;
}
const p = new P();
const arr: number[] = [];
console.log(p.v + 1, arr[3] * 2, Math.min(arr[3], 1), Math.floor(arr[3]), p.v < 0 || p.v >= 0);
const vals: number[] = [1, z, 3, w];
console.log(vals, JSON.stringify(vals), vals.includes(z), vals.indexOf(w));
const nan = 0 / 0;
console.log(nan === nan, w === w, z === z, w === z, Number.isNaN(w), isNaN(z));
