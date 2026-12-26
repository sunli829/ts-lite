// ArrayBuffer and DataView (output checked against tsc + node).
const buf = new ArrayBuffer(16);
console.log(buf.byteLength, ArrayBuffer.isView(buf));
const v = new DataView(buf, 2, 12);
console.log(v.byteOffset, v.byteLength, ArrayBuffer.isView(v), v.buffer === buf);
v.setFloat64(0, Math.PI);
console.log(v.getUint8(0), v.getUint8(1), v.getFloat64(0), v.getFloat64(0, true));
v.setFloat64(0, -1.5, true);
console.log(v.getFloat64(0, true), v.getUint32(4, true), v.getInt32(4, true));
v.setUint16(8, 0x1234);
console.log(v.getUint16(8).toString(16), v.getUint16(8, true).toString(16), v.getInt16(8));
v.setInt16(8, -2, true);
console.log(v.getInt16(8, true), v.getUint16(8, true), v.getInt8(8), v.getUint8(8));
v.setUint32(4, 4294967295);
console.log(v.getUint32(4), v.getInt32(4), v.getFloat32(4));
v.setInt32(4, 3000000000.7);
console.log(v.getInt32(4), v.getUint32(4));
v.setInt8(0, 300); v.setUint8(1, -1);
console.log(v.getInt8(0), v.getUint8(1), v.getInt8(1));
v.setFloat32(0, 1.1);
console.log(v.getFloat32(0), v.getFloat32(0, true));
v.setUint32(0, NaN); console.log(v.getUint32(0));
const d0 = new DataView(buf);
console.log(d0.getUint8(2), d0.byteLength);
const s = buf.slice(2, -10);
console.log(s.byteLength, new DataView(s).getUint8(0), buf.slice(-3).byteLength, buf.slice(5, 2).byteLength);
const tries: (() => void)[] = [() => { v.getInt32(10); }, () => { v.getInt8(-1); }, () => { new DataView(buf, 17); }, () => { new DataView(buf, 4, 13); }, () => { new ArrayBuffer(-1); }, () => { v.setFloat64(5, 1); }];
for (const f of tries) {
  try { f(); console.log("no error"); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
let sum = 0;
const big = new DataView(new ArrayBuffer(8000));
for (let i = 0; i < 1000; i++) big.setFloat64(i * 8, i * 0.5, i % 2 === 0);
for (let i = 0; i < 1000; i++) sum += big.getFloat64(i * 8, i % 2 === 0);
console.log(sum);
