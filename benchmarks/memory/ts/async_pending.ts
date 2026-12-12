// 50,000 concurrently suspended async tasks / Promises (measures per-task memory footprint).
const N: i32 = 50000;
const resolvers: ((v: i32) => void)[] = [];
const tasks: Promise<i32>[] = [];

async function waiter(p: Promise<i32>, add: i32): Promise<i32> {
  const v = await p;
  return v + add;
}

for (let i: i32 = 0; i < N; i++) {
  const p = new Promise<i32>((resolve) => {
    resolvers.push(resolve);
  });
  tasks.push(waiter(p, i & 7));
}

async function run(): Promise<void> {
  for (let i: i32 = 0; i < N; i++) {
    resolvers[i](i);
  }
  let sum: i64 = 0;
  for (let i: i32 = 0; i < N; i++) {
    sum += i64(await tasks[i]);
  }
  print(`${N} ${sum}`);
}

run();
