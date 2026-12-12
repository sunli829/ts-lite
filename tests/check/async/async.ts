async function f(): Promise<number> {
  return 1;
}
async function g(flag: boolean): Promise<number> {
  const a = flag && (await f()) > 0;
  return "s";
}
async function k(): Promise<string> {
  await f();
}
async function fact(n: number) {
  if (n <= 1) return 1;
  return n * (await fact(n - 1));
}
const fact2 = async function f2(n: number) {
  return n <= 1 ? 1 : n * (await f2(n - 1));
};
