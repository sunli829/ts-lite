// Integers of 64 bits and of more, and where one becomes the other.
const edges: bigint[] = [0n, 1n, -1n, 31n, 2147483647n, 2147483648n, -2147483649n, 4294967296n, 9007199254740993n];
for (const e of [62n, 63n, 64n, 65n, 127n, 128n, 200n]) edges.push(2n ** e - 1n, 2n ** e, -(2n ** e), -(2n ** e) - 1n);
edges.push(123456789012345678901234567890n, -98765432109876543210n, 10n ** 40n + 7n);

// A digest of all results: `h` mixes the digits of each.
let h = 0;
const mix = (x: bigint | boolean | number): void => {
  for (const c of String(x)) h = (Math.imul(h, 31) + c.charCodeAt(0)) | 0;
};
for (const a of edges) {
  for (const b of edges) {
    mix(a + b);
    mix(a - b);
    mix(a * b);
    if (b !== 0n) {
      mix(a / b);
      mix(a % b);
      if ((a / b) * b + a % b !== a) console.log("wrong", a, b);
    }
    mix(a & b);
    mix(a | b);
    mix(a ^ b);
    mix(a < b);
    mix(a <= b);
    mix(a === b);
  }
  for (const n of [0n, 1n, 31n, 63n, 64n, 65n, 130n]) {
    mix(a << n);
    mix(a >> n);
    mix(a << -n);
  }
  for (const n of [0, 1, 8, 32, 63, 64, 65, 200]) {
    mix(BigInt.asIntN(n, a));
    mix(BigInt.asUintN(n, a));
  }
  mix(-a);
  mix(~a);
  mix(Number(a));
  mix(a ? 1 : 0);
  let c = a;
  c++;
  mix(c);
  c--;
  c--;
  mix(c);
  for (const radix of [2, 7, 16, 36]) if (BigInt(a.toString(10)) !== a || a.toString(radix).length < 1) console.log("text", a, radix);
  console.log(a, a.toString(16), a.toString(36), Number(a), h);
}
for (const b of [0n, 1n, -1n, 2n, -3n, 10n]) console.log(b ** 0n, b ** 1n, b ** 64n, b ** 101n);

for (const s of ["", " 42 ", "-42", "+42", "0xfF", "0o17", "0b101", "0", "-0", "000123", "123456789012345678901234567890", "1.5", "1e3", "-0x1", "0x", "+-1", "--1", "- 1", "12n", "abc"]) {
  try {
    console.log(JSON.stringify(s), BigInt(s));
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}
for (const x of [0, -0, 1, -1, 9007199254740991, 9007199254740992, -9007199254740994, 9223372036854775807, -9223372036854775808, 1e21, 1.7976931348623157e308, true, false, 0.5, NaN, Infinity]) {
  try {
    console.log(x, String(BigInt(x)).slice(0, 40));
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}
for (const f of [(): bigint => 1n / 0n, (): bigint => 1n % 0n, (): bigint => 2n ** (2n ** 70n), (): bigint => 1n << (2n ** 40n)]) {
  try {
    console.log(f());
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}
// To the nearest number, of two as near the even one.
for (const x of [2n ** 53n + 1n, 2n ** 53n + 3n, 2n ** 64n + 2n ** 11n, 2n ** 64n + 2n ** 11n + 1n, 2n ** 64n + 3n * 2n ** 11n, 2n ** 1023n, 2n ** 1024n, -(2n ** 1100n)]) console.log(Number(x));

// As keys, by value.
{
  const m = new Map<bigint, number>();
  const s = new Set<bigint | number>();
  for (let i = 0n; i < 40n; i++) {
    m.set(i * 2n ** 62n, Number(i));
    s.add(i);
    s.add(Number(i));
  }
  let found = 0;
  for (let i = 0n; i < 40n; i++) {
    found += m.get(i * 2n ** 62n) ?? 1000;
    s.add(i);
  }
  console.log(m.size, found, m.has(1n), s.size, s.has(3n), s.has(3), s.has(41n));
  console.log(m.delete(2n ** 62n), m.size, [...m.keys()][1]);
}
// Mixed with numbers and text, and printed.
console.log(1n < 1.5, 2n > 1, 2n == (2 as any), (2n as any) === 2, 1n + BigInt(2), `${2n ** 65n}`, [2n ** 65n, -1n], { big: 10n });
console.log([3n, -(2n ** 70n), 2n ** 70n, 0n, -5n].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)).join());
{
  let [a, b] = [0n, 1n];
  for (let i = 0; i < 300; i++) [a, b] = [b, a + b];
  let f = 1n;
  for (let i = 2n; i <= 60n; i++) f *= i;
  let g = f;
  for (let i = 60n; i > 1n; i--) g /= i;
  console.log(a, f, g, typeof a);
}
{
  const v = new DataView(new ArrayBuffer(16));
  v.setBigInt64(0, -2n);
  v.setBigUint64(8, 2n ** 64n - 3n, true);
  console.log(v.getBigInt64(0), v.getBigUint64(0), v.getBigInt64(8, true), v.getBigUint64(8, true));
  const u = new BigUint64Array([1n, 2n ** 64n - 1n, -1n, 2n ** 63n]);
  const i = new BigInt64Array([1n, 2n ** 64n - 1n, -1n, 2n ** 63n]);
  console.log(u, i, [...u].join(), u.reduce((x, y) => x + y, 0n));
}
