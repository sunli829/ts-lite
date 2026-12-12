interface Wrapper<T> {
  inner: T;
}

function makeWrapper<T>(v: T): Wrapper<T> {
  return { inner: v };
}

export function wrapAndGet<T>(v: T): T {
  return makeWrapper(v).inner;
}

export function pairOf<A, B>(a: A, b: B): [A, B] {
  return [a, b];
}
