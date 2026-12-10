function* a(): Generator<number> {
  const x = yield 1;
  yield "s";
}
function* b(): Generator<number> {
  try {
    yield 1;
  } finally {
  }
}
function* c(n: number): Generator<number> {
  let n = 2;
  yield n;
}
function* d(): Generator<string> {
  function inner(): void {}
  yield "x";
}
function* f(): Generator<number> {
  yield* ["a"];
}
