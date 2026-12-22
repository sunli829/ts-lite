// Async/await Promise microtask scheduling pipeline.
async function step1(x: number): Promise<number> {
  return (x * 3 + 1) & 0x3fffffff;
}

async function step2(x: number): Promise<number> {
  const a = await step1(x);
  return (a ^ (a >> 3)) & 0x3fffffff;
}

async function step3(x: number): Promise<number> {
  const b = await step2(x);
  return (b + (x & 15)) & 0x3fffffff;
}

async function main(): Promise<void> {
  let acc: number = 0;
  for (let i: number = 0; i < 20000; i++) {
    acc = (acc + (await step3(i))) & 0x3fffffff;
  }
  print("" + acc);
}

main();
