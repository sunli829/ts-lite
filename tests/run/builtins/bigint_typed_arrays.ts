// BigInt64Array, BigUint64Array and DataView's bigint methods (output checked
// against tsc + node).
const a = new BigInt64Array([1n, -2n, 9223372036854775807n]);
console.log(a.length, a[0].toString(), a[1].toString(), a[2].toString(), a.join(","));
a[0] = 18446744073709551615n; a[1] += 5n; a[2]++;
console.log(a.join(","), a.includes(3n), a.indexOf(-1n));
const u = new BigUint64Array(a.buffer);
console.log(u.join(","), u.sort().join(","), BigUint64Array.of(5n, 1n).toSorted().join(","));
const d = new DataView(new ArrayBuffer(16));
d.setBigInt64(0, -3n); d.setBigUint64(8, 2n ** 64n - 2n, true);
console.log(d.getBigInt64(0).toString(), d.getBigUint64(0).toString(), d.getBigUint64(8, true).toString(), d.getUint8(0), d.getUint8(8));
console.log(BigInt64Array.from([1n, 2n], (v) => v * 3n).join(","), [...BigInt64Array.of(7n)].map((x) => x.toString()).join(","), a.reduce((p, c) => p + c).toString());
console.log(a, u.subarray(1));
for (const f of [() => JSON.stringify({ a: 1n }), () => JSON.stringify(new BigInt64Array(1))]) {
  try { console.log(f()); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
console.log(new BigUint64Array(8));
