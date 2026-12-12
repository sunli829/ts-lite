import { performance } from "node:perf_hooks";

function fib(n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

function fibI32(n) {
  return n < 2 ? n : (fibI32(n - 1) + fibI32(n - 2)) | 0;
}

const t0 = performance.now();
console.log("" + fib(32));
console.log("" + fibI32(35));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
