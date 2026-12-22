// A function with properties (a call signature with members) used where a
// function returning `unknown` is expected, and inferring `T` of `() => T`.
interface Accessor<T> {
  (): T;
  set(value: T): void;
}
declare const word: Accessor<string>;
declare const flag: Accessor<boolean>;
declare function untracked<T>(fn: () => T): T;
function settle(key: () => unknown): string {
  return String(key());
}
function use(): void {
  const s: string = settle(word);
  const b: boolean = untracked(flag);
  const items: { onSelect: () => unknown }[] = [{ onSelect: () => flag.set(!untracked(flag)) }];
  const bad: number = untracked(word);
}
console.log(typeof use);
