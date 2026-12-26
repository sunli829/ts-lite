// An empty array argument takes its element type from the type arguments
// the expected type gives (as in TypeScript).
function none(): Promise<number[]> {
  return Promise.resolve([]);
}
function first<T>(xs: T[], fallback: T): T {
  return xs.length > 0 ? xs[0] : fallback;
}
async function main(): Promise<void> {
  const v = await none();
  v.push(2);
  console.log(v.length, first([], "x"));
}
main();
