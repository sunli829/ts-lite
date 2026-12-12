const N = 50000;
const resolvers = [];
const tasks = [];

async function waiter(p, add) {
  const v = await p;
  return v + add;
}

for (let i = 0; i < N; i++) {
  const p = new Promise((resolve) => {
    resolvers.push(resolve);
  });
  tasks.push(waiter(p, i & 7));
}

async function run() {
  for (let i = 0; i < N; i++) {
    resolvers[i](i);
  }
  let sum = 0n;
  for (let i = 0; i < N; i++) {
    sum += BigInt(await tasks[i]);
  }
  console.log(`${N} ${sum}`);
}

run();
