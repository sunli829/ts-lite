declare function split<T extends object, K extends readonly (keyof T)[]>(props: T, keys: K): [Pick<T, K[number]>, Omit<T, K[number]>];
function splitImpl<T extends object, K extends readonly (keyof T)[]>(props: T, keys: K): [Pick<T, K[number]>, Omit<T, K[number]>] {
  const source: any = props;
  const picked: any = {};
  const rest: any = {};
  const names: string[] = [];
  for (const k of keys) names.push(String(k));
  for (const name of Object.keys(source)) {
    const target: any = names.includes(name) ? picked : rest;
    Object.defineProperty(target, name, { get: (): any => source[name], enumerable: true });
  }
  return [picked as Pick<T, K[number]>, rest as Omit<T, K[number]>];
}
interface P { a: number; b: string; c?: boolean }
function f(props: P): void {
  const [own, others] = splitImpl(props, ["a", "c"]);
  console.log(own.a, own.c, others.b, Object.keys(own).join(","), Object.keys(others).join(","));
  const [o2, r2] = splitImpl(props, ["a", "c"] as const);
  console.log(o2.a, r2.b);
}
f({ a: 1, b: "x", c: true });
