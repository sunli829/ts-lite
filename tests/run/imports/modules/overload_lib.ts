interface Options<T> {
  initial?: T;
}
interface Label {
  text: string;
}
export function describe<T>(value: T, options?: Options<T>): Label;
export function describe<T = undefined>(): Label;
export function describe(...args: unknown[]): Label {
  return { text: `${args.length} args` };
}
export class Store<T> {
  constructor(private value: T) {}
  label<U>(tag: U, options?: Options<U>): Label;
  label(): Label;
  label(...args: unknown[]): Label {
    return { text: `${String(this.value)} with ${args.length}` };
  }
}
