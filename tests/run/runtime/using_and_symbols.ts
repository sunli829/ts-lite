// Well-known symbols & TS 5.2 explicit resource management (`using` / `await using`).

const log: string[] = [];

class Resource implements Disposable {
  constructor(readonly name: string) {
    log.push("open:" + name);
  }
  [Symbol.dispose](): void {
    log.push("close:" + this.name);
  }
}

class AsyncResource implements AsyncDisposable {
  constructor(readonly name: string) {
    log.push("aopen:" + name);
  }
  async [Symbol.asyncDispose](): Promise<void> {
    log.push("aclose:" + this.name);
  }
}

class Tagged {
  get [Symbol.toStringTag](): string {
    return "MyTag";
  }
}

// 1. Well-known symbols as values & Symbol.toStringTag
print(typeof Symbol.dispose + ":" + Symbol.dispose.description);
print(typeof Symbol.asyncDispose + ":" + Symbol.asyncDispose.description);
print(typeof Symbol.toStringTag + ":" + Symbol.toStringTag.description);
print(String(new Tagged()));

// 2. LIFO order in block
{
  using a = new Resource("A");
  using b = new Resource("B");
  log.push("body:" + a.name + b.name);
}

// 3. Early return + nullable resource
function earlyReturn(flag: boolean): string {
  using r = new Resource("R");
  const maybe: Resource | null = flag ? new Resource("M") : null;
  using opt = maybe;
  if (!flag) {
    log.push("early");
    return r.name;
  }
  return opt !== null ? opt.name : "";
}
print("ret:" + earlyReturn(false));

// 4. Exception safety
try {
  using e1 = new Resource("E1");
  using e2 = new Resource("E2");
  log.push("before-throw:" + e1.name + e2.name);
  throw new Error("boom");
} catch (err) {
  log.push("caught:" + (err as Error).message);
}

// 5. for (using x of xs)
const items = [new Resource("L1"), new Resource("L2")];
for (using item of items) {
  log.push("loop:" + item.name);
}

// 6. await using (asyncDispose + sync dispose fallback)
async function runAsync(): Promise<void> {
  await using ar = new AsyncResource("AR");
  await using sr = new Resource("SR");
  log.push("async-body:" + ar.name + sr.name);
}
await runAsync();

print(log.join(" | "));
