// Large dense numeric arrays (~40 MB raw data: 4M number + 2M number + 8M number).
const ints: number[] = new Array<number>(4000000);
for (let i: number = 0; i < ints.length; i++) {
  ints[i] = i & 1023;
}
const floats: number[] = new Array<number>(2000000);
for (let i: number = 0; i < floats.length; i++) {
  floats[i] = (i & 255) * 0.5;
}
const bytes: number[] = new Array<number>(8000000);
for (let i: number = 0; i < bytes.length; i++) {
  bytes[i] = (i & 255);
}

let sum: number = 0;
for (let i: number = 0; i < ints.length; i++) {
  sum += (ints[i]);
}
for (let i: number = 0; i < floats.length; i++) {
  sum += (floats[i]);
}
for (let i: number = 0; i < bytes.length; i++) {
  sum += (bytes[i]);
}
print(`${sum}`);
