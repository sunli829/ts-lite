// C7c: omitting the argument to next() when TNext is non-nullable throws TypeError.

function* needNum(): Generator<number, void, number> {
  const x: number = yield 1;
  yield x * 2;
}

const g = needNum();
print("" + g.next().value);
try {
  g.next();
  print("unexpected");
} catch (e) {
  print(e.name + ": " + e.message);
}
