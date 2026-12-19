// An interface may extend one that has only a call signature (a function
// type): it is callable, with the members it adds.
interface Accessor<T> {
  (): T;
}
interface Signal<T> extends Accessor<T> {
  set(value: T): void;
}
declare function signal<T>(value: T): Signal<T>;
function use(): number {
  const s = signal(1);
  s.set(2);
  const read: () => number = s;
  s.set("x");
  return s() + read();
}
