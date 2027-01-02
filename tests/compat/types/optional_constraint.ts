// nsh-core/nshs#60
interface Entry {
  path: string;
  dir: boolean;
  children?: Entry[];
}
function rows<E extends { path: string; dir?: boolean; children?: E[] }>(tree: E[]): { entry: E }[] {
  return tree.flatMap((entry) => [{ entry }, ...(entry.dir ? rows(entry.children ?? []) : [])]);
}
const tree: Entry[] = [{ path: "a", dir: true, children: [{ path: "b", dir: false }] }];
console.log(rows(tree).map((r) => r.entry.path).join());

function first<T extends { id?: string; n?: number | string }>(x: T): T { return x; }
console.log(first({ id: "a", n: 1 }).n + 1);
class P { id = "p"; }
console.log(first(new P()).id.length);
export {};
