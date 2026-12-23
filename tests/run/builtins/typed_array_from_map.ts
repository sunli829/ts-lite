const bytes = Uint8Array.from("hi", (c) => c.charCodeAt(0));
console.log(bytes.length, bytes[0], bytes[1]);
const a = Uint8Array.from([1, 2, 3]);
const b = Float64Array.from([1, 2], (v, k) => v * 10 + k);
const c = Int16Array.from(new Set([5, 6]));
console.log(a.join(), b.join(), c.join());
