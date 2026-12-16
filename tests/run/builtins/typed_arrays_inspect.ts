// console.log and JSON.stringify of binary data (as Node shows them).
console.log(new Uint8Array([1, 2, 3]));
console.log(new Float64Array([1.5, -0, NaN]));
console.log(new Int16Array(0));
console.log(new Uint8Array(30));
console.log(new Float32Array(120));
console.log(new ArrayBuffer(3));
console.log(new ArrayBuffer(0));
console.log(new ArrayBuffer(60));
const b = new ArrayBuffer(2);
console.log(new DataView(b, 1));
console.log({ a: new Uint8Array([1]), d: [new Int8Array(2)] });
console.log([[[new Uint8Array(1)]]]);
console.log(new Uint8Array(new ArrayBuffer(8), 2, 3));
console.log(JSON.stringify(new Uint8Array([5, 6])), JSON.stringify(new ArrayBuffer(2)), JSON.stringify(new DataView(b)), JSON.stringify({ x: new Float32Array([0.5]) }));
console.log(String(new Uint8Array([1, 2])), `${new Int8Array([3])}`);
