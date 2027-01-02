// Generators and async functions whose code goes from state to state.
function* ladder(n: number): Generator<number, string, number | undefined> {
  let sent = 0;
  for (let i = 0; i < n; i++) {
    if (i % 3 === 0) continue;
    sent += (yield i) ?? 0;
    while (i % 4 === 2) {
      yield -i;
      i++;
    }
    if (i > 10) break;
  }
  return "sent " + sent;
}
{
  const g = ladder(20);
  const out: string[] = [];
  let r = g.next();
  for (let k = 1; !r.done; k++) {
    out.push(String(r.value));
    r = g.next(k);
  }
  console.log(out.join(), r.value, g.next());
  console.log([...ladder(6)].join());
}

const log: string[] = [];
function* guarded(): Generator<number> {
  try {
    yield 1;
    try {
      yield 2;
      throw new Error("inside");
    } catch (e) {
      log.push((e as Error).message);
      yield 3;
    } finally {
      log.push("inner");
      yield 4;
    }
    yield 5;
  } finally {
    log.push("outer");
  }
  yield 6;
}
console.log([...guarded()].join(), log.splice(0).join());
for (const x of guarded()) if (x === 2) break;
console.log(log.splice(0).join());
{
  const g = guarded();
  g.next();
  console.log(g.return(undefined as any), g.next(), log.splice(0).join());
  const h = guarded();
  h.next();
  h.next();
  console.log(h.throw(new Error("thrown")), log.splice(0).join(), h.next().value, h.next().value, h.next().value);
  const t = guarded();
  t.next();
  try {
    t.throw(new Error("out"));
  } catch (e) {
    console.log((e as Error).message, log.splice(0).join(), t.next());
  }
}

function* fails(): Generator<number> {
  yield 1;
  throw new Error("failed");
}
{
  const g = fails();
  g.next();
  try {
    g.next();
  } catch (e) {
    console.log((e as Error).message, g.next());
  }
}

function* tree(depth: number): Generator<string> {
  if (depth === 0) return;
  yield* tree(depth - 1);
  yield "d" + depth;
  yield* tree(depth - 1);
}
console.log([...tree(4)].join(""));

const later = (x: number): Promise<number> => new Promise((ok) => setTimeout(() => ok(x), 0));
async function steps(n: number): Promise<string> {
  const seen: string[] = [];
  for (let i = 0; i < n; i++) {
    try {
      if (i % 3 === 1) throw new Error("e" + i);
      if (i % 3 === 2) continue;
      seen.push(String(await later(i)));
      if (i === 6) await Promise.reject(new Error("r" + i));
    } catch (e) {
      seen.push((e as Error).message);
      await null;
    } finally {
      seen.push("f" + (await later(i)));
    }
    let left = i % 3;
    do {
      await undefined;
    } while (left-- > 0);
    if (i > 7) return seen.join() + " early";
  }
  return seen.join();
}
async function* ticks(n: number): AsyncGenerator<number> {
  try {
    for (let i = 0; i < n; i++) {
      if (i === 2) await later(0);
      yield i;
    }
  } finally {
    log.push("closed");
  }
}
async function main(): Promise<void> {
  console.log(await steps(4));
  console.log(await steps(12));
  let sum = 0;
  for await (const x of ticks(5)) sum += x;
  for await (const x of ticks(5)) if (x === 3) break;
  console.log(sum, log.splice(0).join());
  const all = await Promise.all([1, 2, 3].map(async (x) => (await later(x)) * 2));
  console.log(all.join());
}
main();
