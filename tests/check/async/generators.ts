function* a(): Generator<number> {
  const x: number = yield 1;
  yield "s";
}
function* f(): Generator<number> {
  yield* ["a"];
}
const g1 = function* () {
  yield 1;
};
const g2 = async function* () {
  yield 1;
};
function* badRet(): Generator<number> {
  yield 1;
  return 42;
}
function* missingRet(): Generator<number, string> {
  yield 1;
}
function* wantNext(): Generator<number, void, number> {
  const n: number = yield 1;
  yield n;
}
function* badDelegate(): Generator<number> {
  yield* wantNext();
}
async function badForAwaitIter(): Promise<void> {
  for await (const x of 42) {
    console.log(x);
  }
}
