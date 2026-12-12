import { performance } from "node:perf_hooks";

function build(n) {
  let total = 0;
  for (let i = 0; i < n; i++) {
    const s = "item-" + i + "-" + i * 7;
    total = (total + s.length) | 0;
  }
  return total;
}

function compare(n) {
  const words = [];
  for (let i = 0; i < 1000; i++) {
    words.push("w" + ((i * 7919) % 1000));
  }
  let less = 0;
  for (let k = 0; k < n; k++) {
    for (let i = 1; i < 1000; i++) {
      if (words[i - 1] < words[i]) {
        less++;
      }
    }
  }
  return less;
}

const t0 = performance.now();
console.log("" + build(1000000));
console.log("" + compare(2000));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
