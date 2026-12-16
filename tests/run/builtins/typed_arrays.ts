// Typed arrays (output checked against tsc + node; reading out of range is a
// RangeError here, undefined in JavaScript).
const a = new Uint8Array([1, 2, 300, -1]);
console.log(a.length, a[0], a[2], a[3], a.join("-"), a.BYTES_PER_ELEMENT, Uint8Array.BYTES_PER_ELEMENT);
a[1] = 513; a[9] = 5; a[0] += 10; a[0]++;
console.log(a.toString(), a.byteLength, a.byteOffset);
const f = new Float64Array(4);
f.fill(1.5, 1, 3);
console.log(f.join(","), f.map((x, i) => x * i).join(","), f.reduce((p, c) => p + c), f.reduce((p, c) => p + "|" + c, ""));
const i16 = Int16Array.of(5, -3, 70000, 2);
console.log(i16.join(","), i16.sort().join(","), i16.indexOf(2), i16.includes(-3), i16.at(-1));
const buf = new ArrayBuffer(16);
const u32 = new Uint32Array(buf, 4, 2);
const u8 = new Uint8Array(buf);
u32[0] = 0x01020304;
console.log(u8.join(","), u32.byteOffset, u32.length);
const sub = u8.subarray(4, 8);
sub[0] = 0xff;
console.log(u32[0].toString(16), sub.byteOffset, sub.length);
const c = new Uint8ClampedArray([300, -5, 1.5, 2.5, 0.5, NaN]);
console.log(c.join(","));
const f32 = new Float32Array([1.1, 2.5]);
console.log(f32[0], f32.join(","));
console.log([...new Int8Array([1, -2])].join(","), Array.from(new Uint16Array([7, 8])).join(","));
for (const [k, v] of new Int32Array([4, 5]).entries()) console.log(k, v);
const s = new Uint8Array(new Set<number>([9, 8]));
console.log(s.join(","), Float64Array.from([1, 2], (v) => v * 10).join(","));
const r = new Int32Array([3, 1, 2]);
console.log(r.toSorted().join(","), r.join(","), r.toReversed().join(","), r.with(0, 9).join(","), r.slice(1).join(","));
console.log(r.filter((x) => x > 1).join(","), r.find((x) => x < 3), r.findLastIndex((x) => x > 0), r.every((x) => x > 0), r.some((x) => x > 2));
r.set([7, 8], 1); console.log(r.join(","));
r.copyWithin(0, 1); console.log(r.join(","));
r.reverse(); console.log(r.join(","));
console.log(ArrayBuffer.isView(r), r.buffer.byteLength, new Uint8Array(r).join(","));
const tries: (() => void)[] = [() => { console.log(r[5]); }, () => { new Uint16Array(buf, 1); }, () => { new Uint32Array(new ArrayBuffer(6)); }, () => { new Uint8Array(buf, 4, 20); }, () => { r.set([1, 2, 3], 2); }, () => { r.with(5, 1); }, () => { new Int8Array(-1); }];
for (const t of tries) {
  try { t(); console.log("no error"); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
