async function f(): Promise<number> {
  return 1;
}
async function g(flag: boolean): Promise<number> {
  const a = flag && (await f()) > 0;
  try {
    await f();
  } finally {
    print("x");
  }
  do {
    print("y");
  } while (await f());
  return "s";
}
async function k(): Promise<string> {
  await f();
}
