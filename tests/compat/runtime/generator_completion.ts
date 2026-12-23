// Results of a generator after it completes, and resuming without a value.
function* g(): Generator<number, string> {
  yield 1;
  return "done";
}
const it = g();
console.log(it.next(), it.next(), it.next(), it.next());
function* h(): Generator<number, void, number> {
  const x = yield 1;
  console.log("got", x);
}
const j = h();
j.next();
j.next();
function* k(): Generator<number, string> {
  try {
    yield 1;
  } finally {
    console.log("cleanup");
  }
  return "end";
}
const g1 = k();
console.log(g1.return("early"), g1.next(), g1.return("late"));
const g2 = k();
g2.next();
console.log(g2.return("mid"), g2.return("again"), g2.next());
const g3 = k();
console.log([...g3], g3.next());
async function* ag(): AsyncGenerator<number, string> {
  yield 1;
  return "fin";
}
(async () => {
  const a = ag();
  console.log(await a.next(), await a.next(), await a.next());
})();
