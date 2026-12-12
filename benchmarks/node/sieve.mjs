import { performance } from "node:perf_hooks";

function sieve(n) {
  const flags = new Uint8Array(n + 1);
  flags.fill(1);
  let count = 0;
  for (let i = 2; i <= n; i++) {
    if (flags[i] === 1) {
      count++;
      for (let j = i * 2; j <= n; j += i) {
        flags[j] = 0;
      }
    }
  }
  return count;
}

const t0 = performance.now();
console.log("" + sieve(20000000));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
