// Large dense numeric arrays (~40 MB raw data: 4M i32 + 2M f64 + 8M u8).
const ints: i32[] = new Array<i32>(4000000);
for (let i: i32 = 0; i < ints.length; i++) {
  ints[i] = i & 1023;
}
const floats: f64[] = new Array<f64>(2000000);
for (let i: i32 = 0; i < floats.length; i++) {
  floats[i] = f64(i & 255) * 0.5;
}
const bytes: u8[] = new Array<u8>(8000000);
for (let i: i32 = 0; i < bytes.length; i++) {
  bytes[i] = u8(i & 255);
}

let sum: i64 = 0;
for (let i: i32 = 0; i < ints.length; i++) {
  sum += i64(ints[i]);
}
for (let i: i32 = 0; i < floats.length; i++) {
  sum += i64(floats[i]);
}
for (let i: i32 = 0; i < bytes.length; i++) {
  sum += i64(bytes[i]);
}
print(`${sum}`);
