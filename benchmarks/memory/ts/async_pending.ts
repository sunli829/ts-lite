// 50,000 concurrently suspended async tasks / Promises (measures per-task memory footprint).
const N: number = 50000;
const resolvers: ((v: number) => void)[] = [];
const tasks: Promise<number>[] = [];

async function waiter(p: Promise<number>, add: number): Promise<number> {
  const v = await p;
  return v + add;
}

for (let i: number = 0; i < N; i++) {
  const p = new Promise<number>((resolve) => {
    resolvers.push(resolve);
  });
  tasks.push(waiter(p, i & 7));
}

async function run(): Promise<void> {
  for (let i: number = 0; i < N; i++) {
    resolvers[i](i);
  }
  let sum: number = 0;
  for (let i: number = 0; i < N; i++) {
    sum += (await tasks[i]);
  }
  print(`${N} ${sum}`);
}

run();
