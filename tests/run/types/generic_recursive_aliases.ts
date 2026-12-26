// Generic union aliases that refer to themselves with the same arguments.
type StyleProp<S> = S | StyleProp<S>[] | null | false;
interface Style { color?: string; size?: number }

function flatten(s: StyleProp<Style>, out: Style[]): void {
  if (s === null || s === false) return;
  if (Array.isArray(s)) {
    for (const x of s) flatten(x, out);
    return;
  }
  out.push(s);
}

interface Props { style?: StyleProp<Style>; id?: string }
const p: Props = { style: [{ color: "red" }, null, [{ size: 2 }, false]] };
const out: Style[] = [];
flatten(p.style ?? null, out);
console.log(out.length, out[0]!.color, out[1]!.size);

const q: Props = { id: "q" };
console.log(q.style === undefined, q.id);

type Tree<T> = T | Tree<T>[];
function sum(t: Tree<number>): number {
  if (!Array.isArray(t)) return t;
  let n = 0;
  for (const x of t) n += sum(x);
  return n;
}
console.log(sum([1, [2, [3, 4]], 5]));
const words: Tree<string> = ["a", ["b"]];
console.log(JSON.stringify(words));

// An alias that is an array of a union with itself.
type RecursiveArray<T> = readonly (T | RecursiveArray<T>)[];
type Styles<T> = T | RecursiveArray<T | false | null | undefined> | false | null | undefined;
function count(s: Styles<Style>): number {
  if (!s) return 0;
  if (Array.isArray(s)) {
    let n = 0;
    for (const x of s) n += count(x);
    return n;
  }
  return 1;
}
const styles: Styles<Style> = [{ color: "red" }, [null, { color: "b" }, [false]]];
console.log(count(styles), count(null), count({ size: 1 }));
const nested: RecursiveArray<number> = [1, [2, [3]]];
console.log(JSON.stringify(nested));
