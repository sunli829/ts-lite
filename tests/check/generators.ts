function* a(): Generator<number> {
  const x: number = yield 1;
  yield "s";
}
function* f(): Generator<number> {
  yield* ["a"];
}
