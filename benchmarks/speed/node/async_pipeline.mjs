import { performance } from "node:perf_hooks";

async function step1(x) {
  return (x * 3 + 1) & 0x3fffffff;
}

async function step2(x) {
  const a = await step1(x);
  return (a ^ (a >> 3)) & 0x3fffffff;
}

async function step3(x) {
  const b = await step2(x);
  return (b + (x & 15)) & 0x3fffffff;
}

async function main() {
  const t0 = performance.now();
  let acc = 0;
  for (let i = 0; i < 20000; i++) {
    acc = (acc + (await step3(i))) & 0x3fffffff;
  }
  console.log("" + acc);
  process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
}

main();
