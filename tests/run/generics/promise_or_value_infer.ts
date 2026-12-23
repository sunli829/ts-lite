function res<T>(f: (n: number) => T | Promise<T>): () => T | undefined {
  let v: T | undefined = undefined;
  Promise.resolve(f(1)).then((x) => { v = x; });
  return () => v;
}
const r = res(async (n) => ({ posts: [n], ok: true }));
const s = res((n) => n + 1);
setTimeout(() => console.log(r()?.posts.length, r()?.ok, s()), 0);
