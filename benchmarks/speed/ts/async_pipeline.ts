// Async/await Promise microtask scheduling pipeline.
async function step1(x: i32): Promise<i32> {
  return (x * 3 + 1) & 0x3fffffff;
}

async function step2(x: i32): Promise<i32> {
  const a = await step1(x);
  return (a ^ (a >> 3)) & 0x3fffffff;
}

async function step3(x: i32): Promise<i32> {
  const b = await step2(x);
  return (b + (x & 15)) & 0x3fffffff;
}

async function main(): Promise<void> {
  let acc: i32 = 0;
  for (let i: i32 = 0; i < 20000; i++) {
    acc = (acc + (await step3(i))) & 0x3fffffff;
  }
  print("" + acc);
}

main();
