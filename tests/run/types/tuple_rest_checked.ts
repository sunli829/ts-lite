// A fixed element of `[string, ...number[]]` is checked when it is read: another
// reference to the array may have put something else there (ts-differences.md).
const attempt = (name: string, f: () => unknown) => {
  try {
    console.log(name, f());
  } catch (e) {
    console.log(name, (e as Error).name, (e as Error).message);
  }
};
type Row = [string, ...number[]];
const row: Row = ["a", 1, 2];
row.reverse();
attempt("read", () => row[0].toUpperCase());
attempt("destructured", () => {
  const [name] = row;
  return name.length;
});
attempt("parameter", () => (([name]: Row) => name.length)(row));
attempt("rest", () => row[2].toString());
row[0] = "b";
attempt("written", () => row[0].toUpperCase());

const wide: unknown[] = row;
attempt("alias", () => (wide[0] = { a: 1 }));
attempt("after alias", () => row[0].length);

const objects: [{ id: number }, ...unknown[]] = [{ id: 1 }, "x"];
objects.reverse();
attempt("object", () => objects[0].id);
